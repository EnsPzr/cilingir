//! ntfsbridge - bir NTFS birimini Unix soketi üzerinden NFSv3 olarak sunar.
//!
//!   ntfsbridge serve --dev /dev/fd/3 --socket YOL --mnt YOL --uid N --gid N
//!                    [--ro] [--force] [--drop UID] [--no-stdin]
//!   ntfsbridge daemon
//!   ntfsbridge mkfs <mkntfs seçenekleri>
//!
//! stdout'a satır başına bir JSON olay yazar. stdin kapanınca ya da SIGTERM
//! gelince birimi temiz kapatıp çıkar. Çıkış kodu: 0 temiz, 1 hata.
mod da;
mod daemon;
mod ffi;
mod fs;
mod macio;
mod names;
mod nfs3;

use std::ffi::CString;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const MAXREC: usize = 4 << 20;
const MAXOUT: usize = 8 << 20;
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn on_term(_: i32) { STOP.store(true, Relaxed) }

struct Conn { s: UnixStream, inb: Vec<u8>, out: Vec<u8>, sent: usize }

/// Tamponun başındaki tam RPC kaydını (gerekirse parçaları birleştirerek) ayırır.
/// Ok(None): eksik. Ok(Some((ileti, tüketilen))).
fn record(b: &[u8]) -> Result<Option<(std::borrow::Cow<'_, [u8]>, usize)>, ()> {
    let (mut at, mut frags, mut total) = (0, Vec::new(), 0);
    loop {
        let Some(h) = b.get(at..at + 4) else { return Ok(None) };
        let h = u32::from_be_bytes(h.try_into().unwrap());
        let n = (h & 0x7fff_ffff) as usize;
        total += n;
        if total > MAXREC || frags.len() > 1024 { return Err(()) }
        let Some(f) = b.get(at + 4..at + 4 + n) else { return Ok(None) };
        frags.push(f);
        at += 4 + n;
        if h >> 31 == 1 { break }
    }
    Ok(Some((if frags.len() == 1 { frags[0].into() } else { frags.concat().into() }, at)))
}

impl Conn {
    fn flush(&mut self) -> Result<(), ()> {
        while self.sent < self.out.len() {
            match self.s.write(&self.out[self.sent..]) {
                Ok(0) => return Err(()),
                Ok(n) => self.sent += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.raw_os_error() == Some(libc::ENOBUFS) => return Ok(()),
                Err(_) => return Err(()),
            }
        }
        self.out.clear();
        self.sent = 0;
        Ok(())
    }
    fn backlog(&self) -> usize { self.out.len() - self.sent }

    fn event(&mut self, ev: i16, srv: &mut nfs3::Server, fs: &mut fs::Fs) -> Result<(), ()> {
        self.flush()?;
        if ev & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            while self.inb.len() < MAXREC * 2 {
                let at = self.inb.len();
                self.inb.resize(at + (1 << 20), 0);
                let r = self.s.read(&mut self.inb[at..]);
                self.inb.truncate(at + *r.as_ref().unwrap_or(&0));
                match r {
                    Ok(0) => return Err(()),
                    Ok(_) => {}
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => return Err(()),
                }
            }
        }
        let mut pos = 0;
        // Yanıtlar birikirse istemci okuyana dek yeni istek işleme.
        while self.backlog() < MAXOUT && let Some((msg, n)) = record(&self.inb[pos..])? {
            srv.handle(fs, &msg, &mut self.out).ok_or(())?;
            pos += n;
            self.flush()?;
        }
        self.inb.drain(..pos);
        Ok(())
    }
}

fn json(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c { '"' | '\\' => { o.push('\\'); o.push(c) } c if c < ' ' => o += &format!("\\u{:04x}", c as u32), c => o.push(c) }
    }
    o + "\""
}
fn say(s: String) { let mut o = std::io::stdout(); let _ = writeln!(o, "{s}"); let _ = o.flush(); }

#[derive(Default)]
struct Opts { dev: String, socket: String, mnt: String, uid: u32, gid: u32, ro: bool, force: bool, drop: u32, no_stdin: bool }

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts { mnt: "/".into(), uid: unsafe { libc::getuid() }, gid: unsafe { libc::getgid() }, ..Default::default() };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or(format!("{a} değer ister"));
        let num = |s: String| s.parse::<u32>().map_err(|e| format!("{a}: {e}"));
        match a.as_str() {
            "--dev" => o.dev = val()?, "--socket" => o.socket = val()?, "--mnt" => o.mnt = val()?,
            "--uid" => o.uid = num(val()?)?, "--gid" => o.gid = num(val()?)?, "--drop" => o.drop = num(val()?)?,
            "--ro" => o.ro = true, "--force" => o.force = true, "--no-stdin" => o.no_stdin = true,
            _ => return Err(format!("bilinmeyen seçenek {a}")),
        }
    }
    if o.dev.is_empty() || o.socket.is_empty() { return Err("--dev ve --socket gerekli".into()) }
    Ok(o)
}

fn serve(o: Opts) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    unsafe {
        libc::umask(0o077);
        let h = on_term as extern "C" fn(i32) as libc::sighandler_t;
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut()); // servisin maskesi miras kalmasın
        libc::signal(libc::SIGTERM, h);
        libc::signal(libc::SIGINT, h);
    }
    let _ = std::fs::remove_file(&o.socket);
    let ls = UnixListener::bind(&o.socket).map_err(io)?;
    ls.set_nonblocking(true).map_err(io)?;
    // NTFS ayrıştırıcısı root olarak çalışmaz: aygıt ve soket açıldıktan sonra
    // bozuk bir disk en fazla bu yetkisiz süreci etkileyebilir.
    if o.drop != 0 {
        // Servis üst dizini kullanıcıya özel yaptı; soketi de o kullanıcı açabilmeli.
        std::os::unix::fs::lchown(&o.socket, Some(o.uid), Some(o.gid)).map_err(io)?;
        let ok = unsafe { libc::setgroups(0, std::ptr::null()) == 0 && libc::setgid(o.drop) == 0 && libc::setuid(o.drop) == 0 && libc::setuid(0) != 0 };
        if !ok { return Err("yetki bırakılamadı".into()) }
    }
    let (mut fs, mi) = match fs::Fs::mount(&o.dev, &o.mnt, o.ro, o.force) {
        Ok(x) => x,
        Err(e) => {
            let m = std::io::Error::from_raw_os_error(e).to_string();
            say(format!("{{\"event\":\"error\",\"errno\":{e},\"message\":{}}}", json(&m)));
            return Err(m);
        }
    };
    say(format!("{{\"event\":\"ready\",\"ro\":{},\"reason\":\"{}\",\"dirty\":{},\"label\":{}}}", mi.ro, mi.reason, mi.was_dirty, json(&mi.label)));

    let mut srv = nfs3::Server::new(o.uid, o.gid);
    let mut conns: Vec<Conn> = Vec::new();
    let (mut last, mut told) = (Instant::now(), false);
    let ppid = unsafe { libc::getppid() };
    while !STOP.load(Relaxed) {
        let pfd = |fd, events| libc::pollfd { fd, events, revents: 0 };
        let mut p = vec![pfd(ls.as_raw_fd(), libc::POLLIN), pfd(if o.no_stdin { -1 } else { 0 }, libc::POLLIN)];
        p.extend(conns.iter().map(|c| pfd(c.s.as_raw_fd(),
            if c.out.is_empty() { 0 } else { libc::POLLOUT } | if c.backlog() < MAXOUT { libc::POLLIN } else { 0 })));
        let r = unsafe { libc::poll(p.as_mut_ptr(), p.len() as u32, 1000) };
        if r < 0 && ffi::errno() != libc::EINTR { break }
        if r > 0 {
            if p[1].revents != 0 && !matches!(std::io::stdin().read(&mut [0; 64]), Ok(1..)) { break }
            let mut i = 2;
            conns.retain_mut(|c| { let ev = p[i].revents; i += 1; ev == 0 || c.event(ev, &mut srv, &mut fs).is_ok() });
            if p[0].revents != 0 && let Ok((s, _)) = ls.accept() && conns.len() < 8 && s.set_nonblocking(true).is_ok() {
                let sz = 2i32 << 20;
                for opt in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
                    unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, opt, (&raw const sz).cast(), 4) };
                }
                conns.push(Conn { s, inb: vec![], out: vec![], sent: 0 });
            }
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            fs.tick();
            if fs.error() != 0 && !told { told = true; say(format!("{{\"event\":\"ioerror\",\"errno\":{}}}", fs.error())) }
            if unsafe { libc::getppid() } != ppid { break }
        }
    }
    let r = fs.umount();
    say(format!("{{\"event\":\"closed\",\"errno\":{}}}", r.err().unwrap_or(0)));
    let _ = std::fs::remove_file(&o.socket);
    r.map_err(|e| std::io::Error::from_raw_os_error(e).to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = match args.get(1).map(String::as_str) {
        Some("serve") => match parse(&args[2..]).and_then(serve) { Ok(()) => 0, Err(e) => { eprintln!("ntfsbridge: {e}"); 1 } },
        Some("daemon") => daemon::main(),
        Some("mkfs") => {
            let c: Vec<CString> = std::iter::once("mkntfs").chain(args[2..].iter().map(String::as_str)).map(|s| CString::new(s).unwrap()).collect();
            let mut p: Vec<_> = c.iter().map(|s| s.as_ptr()).collect();
            p.push(std::ptr::null());
            unsafe { ffi::mkntfs_main(c.len() as i32, p.as_ptr()) }
        }
        _ => { eprintln!("kullanım: ntfsbridge serve|daemon|mkfs ..."); 2 }
    };
    std::process::exit(code);
}
