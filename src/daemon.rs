//! Root servisi: NTFS diskleri algılar, macOS'in salt okunur sürücüsünden önce
//! davranıp her biri için yetkisiz bir köprü süreci başlatır ve bağlar.
//!
//! Arayüzle /var/run/cilingir.sock üzerinden satır başına bir JSON istek/yanıt.
//! Hatalar: locales/ altındaki bir anahtar (ör. errInUse) ya da ham sistem ayrıntısı.
//! CILINGIR_DEV=<klasör> ile root olmadan, disk imajlarıyla denenebilir.
use crate::da::{self, Media};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, chown};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
enum St { Idle, Busy, Mounted, Native, Error }

struct Vol {
    m: Media,
    st: St,
    /// Kullanıcı ayırdı: disk çıkarılana dek kendiliğinden bağlanmaz.
    parked: bool,
    allow_native: bool,
    ro: bool,
    dirty: bool,
    reason: String,
    msg: String,
    label: String,
    mnt: Option<PathBuf>,
    child: Option<Child>,
}

#[derive(Default)]
struct State { vols: BTreeMap<String, Vol>, disks: BTreeMap<String, Media>,
    /// Görülen dış bölümler ve bu oturumda bizim NTFS yaptıklarımız (ad ile).
    /// DiskArbitration, yerinde biçimlendirilen bölümü disk çıkarılana dek eski türüyle bildirir.
    parts: BTreeMap<String, Media>, formatted: BTreeMap<String, String>,
    auto: bool, erasing: Option<String>, need_fda: bool }

pub struct Daemon { s: Mutex<State>, dev: Option<PathBuf> }
type Res<T> = Result<T, String>;

fn log(s: impl AsRef<str>) { eprintln!("{}", s.as_ref()) }
fn whole(bsd: &str) -> &str { let b = &bsd[4.min(bsd.len())..]; &bsd[..4.min(bsd.len()) + b.find('s').unwrap_or(b.len())] }
fn valid_bsd(b: &str) -> bool {
    b.strip_prefix("disk").is_some_and(|r| { let mut p = r.split('s'); p.clone().count() <= 2 && p.all(|x| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit())) })
}

fn run(cmd: &mut Command) -> Res<String> {
    let o = cmd.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let t = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if o.status.success() { Ok(t(&o.stdout)) } else { Err(match t(&o.stderr) { e if e.is_empty() => t(&o.stdout), e => e }) }
}
fn diskutil(a: &[&str]) -> Res<String> { run(Command::new("/usr/sbin/diskutil").args(a)) }

/// Bağlama tablosu (beklemeden; yanıt vermeyen sunucuda takılmaz).
fn mounts() -> Vec<PathBuf> {
    unsafe {
        let n = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT);
        let mut v: Vec<libc::statfs> = Vec::with_capacity(n.max(0) as usize + 16);
        let n = libc::getfsstat(v.as_mut_ptr(), (v.capacity() * size_of::<libc::statfs>()) as i32, libc::MNT_NOWAIT);
        v.set_len(n.max(0) as usize);
        v.iter().map(|s| PathBuf::from(std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()).to_string_lossy().into_owned())).collect()
    }
}
fn is_mounted(p: &Path) -> bool { let c = fs_real(p); mounts().iter().any(|m| m == p || *m == c) }
/// /tmp -> /private/tmp gibi bağları, bağlama noktasına dokunmadan çözer.
fn fs_real(p: &Path) -> PathBuf {
    match (p.parent().and_then(|d| d.canonicalize().ok()), p.file_name()) { (Some(d), Some(n)) => d.join(n), _ => p.into() }
}

impl Daemon {
    fn st(&self) -> MutexGuard<'_, State> { self.s.lock().unwrap_or_else(|e| e.into_inner()) }
    fn run_dir(&self) -> PathBuf { self.dev.clone().unwrap_or("/var/run/cilingir".into()) }
    fn volumes(&self) -> PathBuf { self.dev.as_ref().map_or("/Volumes".into(), |d| d.join("Volumes")) }
    fn config(&self) -> PathBuf { self.dev.as_ref().map_or("/Library/Application Support/Cilingir/config.json".into(), |d| d.join("config.json")) }
    fn console_user() -> (u32, u32) {
        let uid = fs::metadata("/dev/console").map(|m| m.uid()).unwrap_or(0);
        let gid = unsafe { let p = libc::getpwuid(uid); if p.is_null() { 20 } else { (*p).pw_gid } };
        (uid, gid)
    }

    fn patch(g: &State, m: &mut Media) {
        if let Some(l) = g.formatted.get(&m.bsd) { m.kind = "ntfs".into(); m.name = l.clone(); m.path = None }
    }
    fn ours(m: &Media) -> bool { m.kind.eq_ignore_ascii_case("ntfs") && !m.internal }

    fn spawn_mount(&'static self, bsd: String) {
        thread::spawn(move || { let _ = self.mount(&bsd); });
    }

    /// Yazılabilir bağlar; olmazsa nedeni kaydedip macOS'in salt okunur sürücüsüne bırakır.
    fn mount(&self, bsd: &str) -> Res<()> {
        {
            let mut s = self.st();
            if s.erasing.as_deref() == Some(whole(bsd)) { return Err("errBusy".into()) }
            let v = s.vols.get_mut(bsd).ok_or("disk not found")?;
            if matches!(v.st, St::Busy | St::Mounted) { return Err("already mounted".into()) }
            v.st = St::Busy; v.parked = false; v.allow_native = false; v.msg.clear(); v.reason.clear();
        }
        let r = self.try_mount(bsd);
        if let Err(e) = &r {
            log(format!("{bsd}: {e}"));
            {
                let mut s = self.st();
                let Some(v) = s.vols.get_mut(bsd) else { return r };
                v.st = St::Error; v.msg = e.clone(); v.allow_native = true;
            }
            if diskutil(&["mount", bsd]).is_ok() && let Some(v) = self.st().vols.get_mut(bsd) { v.st = St::Native }
        }
        r
    }

    fn open_device(&self, bsd: &str, write: bool) -> Res<OwnedFd> {
        let path = format!("/dev/r{bsd}");
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            // Özel kilit: aynı diske ikinci bir program (ya da servis kopyası) yazamaz.
            match OpenOptions::new().read(true).write(write).custom_flags(libc::O_EXLOCK | libc::O_NONBLOCK).open(&path) {
                Ok(f) => { self.st().need_fda = false; return Ok(f.into()) }
                // Apple'ın sürücüsü aygıtı bırakana kadar kısa süre bekle.
                Err(e) if matches!(e.raw_os_error(), Some(libc::EBUSY | libc::EAGAIN)) && Instant::now() < end => thread::sleep(Duration::from_millis(200)),
                Err(e) if matches!(e.raw_os_error(), Some(libc::EPERM | libc::EACCES)) => {
                    self.st().need_fda = true;
                    return Err("fdaTitle".into());
                }
                Err(e) => return Err(format!("open: {e}")),
            }
        }
    }

    fn mount_point(&self, label: &str, uid: u32, gid: u32) -> Res<PathBuf> {
        let mut name: String = label.trim().chars().map(|c| if c == '/' || c == ':' || c.is_control() { '-' } else { c }).collect();
        if name.is_empty() || name.starts_with('.') { name = "NTFS Disk".into() }
        let root = self.volumes();
        for i in 0..50 {
            let p = root.join(if i == 0 { name.clone() } else { format!("{name} {i}") });
            // create_dir var olanı asla kullanmaz: başkasının klasörüne bağlanılmaz.
            match fs::create_dir(&p) {
                Ok(()) => {
                    if self.dev.is_none() { chown(&p, Some(uid), Some(gid)).map_err(|e| e.to_string())? }
                    return Ok(p);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{}: {e}", p.display())),
            }
        }
        Err("could not create the mount point".into())
    }

    fn try_mount(&self, bsd: &str) -> Res<()> {
        let m = self.st().vols.get(bsd).ok_or("disk not found")?.m.clone();
        let (uid, gid) = if self.dev.is_some() { unsafe { (libc::getuid(), libc::getgid()) } } else { Self::console_user() };
        if uid == 0 && self.dev.is_none() { return Err("no user is logged in".into()) }
        if let Some(p) = m.path.as_ref().filter(|p| is_mounted(Path::new(p))) {
            diskutil(&["unmount", bsd]).map_err(|e| format!("unmount {p}: {e}"))?;
        }
        let fd = self.open_device(bsd, m.writable)?;
        let dir = self.run_dir().join(bsd);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        if self.dev.is_none() { chown(&dir, Some(uid), Some(gid)).map_err(|e| e.to_string())? }
        let sock = dir.join("s");
        let mnt = self.mount_point(&m.name, uid, gid)?;
        let r = self.start(bsd, fd, &sock, &mnt, uid, gid, !m.writable);
        if r.is_err() { let _ = fs::remove_dir(&mnt); let _ = fs::remove_dir_all(&dir); }
        r
    }

    #[allow(clippy::too_many_arguments)]
    fn start(&self, bsd: &str, fd: OwnedFd, sock: &Path, mnt: &Path, uid: u32, gid: u32, ro: bool) -> Res<()> {
        let mut c = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        c.arg("serve").args(["--dev", "/dev/fd/3", "--uid", &uid.to_string(), "--gid", &gid.to_string()])
            .arg("--socket").arg(sock).arg("--mnt").arg(mnt)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).process_group(0);
        if ro { c.arg("--ro"); }
        if self.dev.is_none() { c.args(["--drop", "4294967294"]); } // nobody
        let raw = fd.as_raw_fd();
        unsafe {
            c.pre_exec(move || {
                let r = if raw == 3 { libc::fcntl(3, libc::F_SETFD, 0) } else { libc::dup2(raw, 3) };
                if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            })
        };
        let mut child = c.spawn().map_err(|e| e.to_string())?;
        drop(fd);
        let (tx, rx) = mpsc::channel::<Value>();
        let out = child.stdout.take().unwrap();
        let tag = bsd.to_string();
        thread::spawn(move || for l in BufReader::new(out).lines().map_while(Result::ok) {
            log(format!("{tag}: {l}"));
            if let Ok(v) = serde_json::from_str(&l) { let _ = tx.send(v); }
        });
        let fail = |mut child: Child, e: String| { Self::stop(&mut child); Err(e) };
        let ev = match rx.recv_timeout(Duration::from_secs(60)) { Ok(v) => v, Err(_) => return fail(child, "errLost".into()) };
        if ev["event"] != "ready" { return fail(child, format!("NTFS: {}", ev["message"].as_str().unwrap_or("?"))) }

        let s = sock.display();
        let opts = format!("vers=3,proto=ticotsord,port={s},mountport={s},locallocks,intr,rsize=1048576,wsize=1048576,readahead=16,nordirplus,timeo=600,deadtimeout=120,nosuid,nodev{}",
            if ev["ro"] == true { ",rdonly" } else { "" });
        let mut mc = Command::new("/sbin/mount_nfs");
        mc.args(["-o", &opts]).arg(format!("<{s}>:/")).arg(mnt);
        // Kullanıcı adına bağlanır ki Finder'dan çıkarabilsin.
        if self.dev.is_none() { mc.uid(uid).gid(gid); }
        if let Err(e) = run(&mut mc) { return fail(child, format!("mount_nfs: {e}")) }

        let mut g = self.st();
        let Some(v) = g.vols.get_mut(bsd) else {
            drop(g);
            let _ = Self::umount(mnt, true);
            return fail(child, "errLost".into());
        };
        v.st = St::Mounted;
        v.ro = ev["ro"] == true;
        v.dirty = ev["dirty"] == true;
        v.reason = match ev["reason"].as_str().unwrap_or("") { "requested" => "device", r => r }.into(); // --ro yalnızca korumalı aygıta verilir
        v.label = ev["label"].as_str().unwrap_or("").into();
        v.mnt = Some(mnt.into());
        v.child = Some(child);
        log(format!("{bsd}: {} bağlandı (ro={})", mnt.display(), v.ro));
        Ok(())
    }

    /// stdin'i kapatmak köprüye "diski temiz kapat" demektir.
    fn stop(c: &mut Child) -> bool {
        drop(c.stdin.take());
        let end = Instant::now() + Duration::from_secs(60);
        while Instant::now() < end {
            if let Ok(Some(s)) = c.try_wait() { return s.success() }
            thread::sleep(Duration::from_millis(30));
        }
        let _ = c.kill();
        let _ = c.wait();
        false
    }

    fn umount(p: &Path, force: bool) -> Res<()> {
        if !is_mounted(p) { return Ok(()) }
        let mut c = Command::new("/sbin/umount");
        if force { c.arg("-f"); }
        let Err(e) = run(c.arg(p)) else { return Ok(()) };
        if !e.contains("not permitted") { return Err(e) }
        // Tam Disk Erişimi yokken macOS servise umount yaptırmaz; sistemin disk servisi yapabilir.
        let path = p.to_string_lossy();
        let a: &[&str] = if force { &["unmount", "force", &path] } else { &["unmount", &path] };
        match diskutil(a) {
            Err(_) if is_mounted(p) && !force => Err("busy".into()),
            Err(e) if is_mounted(p) => Err(e),
            _ => Ok(()),
        }
    }

    /// Bağlantısı kalkmış birimin köprüsünü kapatıp izlerini siler. true: temiz kapandı.
    fn cleanup(&self, bsd: &str, child: Option<Child>, mnt: Option<PathBuf>) -> bool {
        let ok = child.map(|mut c| Self::stop(&mut c)).unwrap_or(true);
        if let Some(p) = mnt { let _ = fs::remove_dir(p); }
        let _ = fs::remove_dir_all(self.run_dir().join(bsd));
        ok
    }

    fn unmount(&self, bsd: &str) -> Res<()> {
        let (mnt, native) = {
            let mut g = self.st();
            let v = g.vols.get_mut(bsd).ok_or("disk not found")?;
            if v.st == St::Busy { return Err("errBusy".into()) }
            let n = v.st == St::Native || (v.mnt.is_none() && v.m.path.is_some());
            v.parked = true; v.allow_native = false;
            if v.mnt.is_some() { v.st = St::Busy }
            (v.mnt.clone(), n)
        };
        if native { diskutil(&["unmount", bsd])?; if let Some(v) = self.st().vols.get_mut(bsd) { v.st = St::Idle } return Ok(()) }
        let Some(p) = mnt else { return Ok(()) };
        if let Err(e) = Self::umount(&p, false) {
            if let Some(v) = self.st().vols.get_mut(bsd) { v.st = St::Mounted; v.parked = false }
            return Err(if e.contains("busy") { "errInUse".into() } else { e });
        }
        self.finish(bsd)
    }

    fn finish(&self, bsd: &str) -> Res<()> {
        let (c, m) = match self.st().vols.get_mut(bsd) { Some(v) => { v.st = St::Busy; (v.child.take(), v.mnt.take()) } None => return Ok(()) };
        let ok = self.cleanup(bsd, c, m);
        let mut g = self.st();
        let Some(v) = g.vols.get_mut(bsd) else { return Ok(()) };
        if ok { v.st = St::Idle; return Ok(()) }
        v.st = St::Error;
        v.msg = "errWrite".into();
        Err(v.msg.clone())
    }

    fn eject(&self, bsd: &str) -> Res<()> {
        let d = whole(bsd).to_string();
        let parts: Vec<String> = self.st().vols.keys().filter(|k| whole(k) == d).cloned().collect();
        for p in parts { self.unmount(&p)? }
        diskutil(&["eject", &d]).map(drop)
    }

    /// Diskin tamamını siler ve tek NTFS bölümü oluşturur.
    fn erase(&'static self, disk: &str, label: &str) -> Res<()> {
        let label = label.trim();
        if label.is_empty() || label.encode_utf16().count() > 32 || label.chars().any(|c| c.is_control() || "\"*/:<>?\\|".contains(c)) { return Err("errName".into()) }
        let size = {
            let mut g = self.st();
            let m = g.disks.get(disk).ok_or("disk not found")?;
            if m.internal || !m.whole || !m.writable { return Err("this disk cannot be erased".into()) }
            let size = m.size;
            if g.erasing.is_some() { return Err("errBusy".into()) }
            g.erasing = Some(disk.into());
            g.formatted.retain(|k, _| whole(k) != disk);
            size
        };
        let r = self.erase_inner(disk, label, size);
        self.st().erasing = None;
        if let Err(e) = &r { log(format!("{disk}: silme başarısız: {e}")) }
        let part = r?;
        for _ in 0..50 {
            let m = { let mut g = self.st(); g.formatted.insert(part.clone(), label.into()); g.parts.get(&part).cloned() };
            if let Some(m) = m {
                da::Handler::seen(self, m);
                // Otomatik bağlama kapalıysa bile yeni silinen diski kullanıma aç.
                if !self.st().auto { self.spawn_mount(part) }
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err("errReplug".into())
    }
    fn erase_inner(&self, disk: &str, label: &str, size: u64) -> Res<String> {
        let parts: Vec<String> = self.st().vols.keys().filter(|k| whole(k) == disk).cloned().collect();
        for p in parts { self.unmount(&p)? }
        // ExFAT'e silmek, bölüm türünü Windows'un beklediği değere ayarlar.
        let (scheme, n) = if size < 2_000_000_000_000 { ("MBR", 1) } else { ("GPT", 2) };
        diskutil(&["eraseDisk", "ExFAT", "CILINGIR", scheme, disk])?;
        let part = format!("{disk}s{n}");
        let _ = diskutil(&["unmount", "force", &part]);
        let fd = self.open_device(&part, true)?;
        let raw = fd.as_raw_fd();
        let mut c = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        c.args(["mkfs", "-F", "-Q", "-q", "-L", label, "/dev/fd/3"]);
        unsafe { c.pre_exec(move || if libc::dup2(raw, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
        run(&mut c).map_err(|e| format!("mkntfs: {e}"))?;
        Ok(part)
    }

    /// Tam Disk Erişimi sonradan verildiyse bekleyen diskleri kendiliğinden bağlar.
    fn retry_permission(&'static self) {
        let wait: Vec<String> = {
            let g = self.st();
            if !g.need_fda { return }
            g.vols.iter().filter(|(_, v)| v.msg == "fdaTitle" && v.st != St::Busy && !v.parked).map(|(b, _)| b.clone()).collect()
        };
        // Bekleyen disk kalmadıysa uyarı da kalkar.
        if wait.is_empty() { self.st().need_fda = false; return }
        // Yalnızca okumak için açıp kapatır; macOS'in salt okunur bağlaması bozulmaz.
        if std::fs::File::open(format!("/dev/r{}", wait[0])).is_err() { return }
        self.st().need_fda = false;
        for b in wait { self.spawn_mount(b) }
    }

    /// Finder'dan çıkarmaları ve çöken köprüleri fark eder.
    fn watch(&'static self) -> ! {
        for tick in 0u64.. {
            thread::sleep(Duration::from_secs(1));
            if tick % 3 == 0 { self.retry_permission() }
            let now = mounts();
            let mut ejected = vec![];
            let mut crashed = vec![];
            for (b, v) in self.st().vols.iter_mut().filter(|(_, v)| v.st == St::Mounted) {
                let Some(p) = &v.mnt else { continue };
                if !now.contains(&fs_real(p)) { v.st = St::Busy; v.parked = true; ejected.push(b.clone()) }
                else if let Some(Ok(Some(_))) = v.child.as_mut().map(|c| c.try_wait()) { v.st = St::Busy; crashed.push((b.clone(), p.clone())) }
            }
            for b in ejected {
                let ok = self.finish(&b).is_ok();
                let d = whole(&b).to_string();
                let others = self.st().vols.iter().any(|(k, v)| whole(k) == d && v.st != St::Idle);
                // Finder'da "Çıkar" denince diskin gerçekten çekilebilir olması beklenir.
                if ok && !others { let _ = diskutil(&["eject", &d]); }
            }
            for (b, p) in crashed {
                log(format!("{b}: köprü beklenmedik şekilde kapandı"));
                let _ = Self::umount(&p, true);
                let _ = self.finish(&b);
                if let Some(v) = self.st().vols.get_mut(&b) { v.st = St::Error; v.parked = true; v.msg = "errLost".into() }
            }
        }
        unreachable!()
    }

    fn status(&self) -> Value {
        let g = self.st();
        let vols: Vec<Value> = g.vols.iter().map(|(b, v)| {
            let mnt = v.mnt.as_ref().map(|p| p.to_string_lossy().into_owned()).or(v.m.path.clone());
            let (mut total, mut free) = (v.m.size, None);
            if let Some(p) = mnt.as_ref().filter(|_| matches!(v.st, St::Mounted | St::Native)).and_then(|p| CString::new(p.as_str()).ok()) {
                // Kendi bağlamalarımızda bile takılmamak için önbellekteki değer okunur.
                unsafe {
                    let n = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT).max(0) as usize + 8;
                    let mut a: Vec<libc::statfs> = Vec::with_capacity(n);
                    let n = libc::getfsstat(a.as_mut_ptr(), (n * size_of::<libc::statfs>()) as i32, libc::MNT_NOWAIT);
                    a.set_len(n.max(0) as usize);
                    let want = fs_real(Path::new(p.to_str().unwrap_or("")));
                    if let Some(s) = a.iter().find(|s| std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()).to_bytes() == want.as_os_str().as_encoded_bytes()) {
                        total = s.f_blocks * s.f_bsize as u64;
                        free = Some(s.f_bavail as u64 * s.f_bsize as u64);
                    }
                }
            }
            json!({ "bsd": b, "label": if v.label.is_empty() { &v.m.name } else { &v.label }, "model": v.m.model, "protocol": v.m.protocol,
                "state": format!("{:?}", v.st).to_lowercase(), "readonly": v.ro || v.st == St::Native, "reason": v.reason, "message": v.msg,
                "dirty": v.dirty, "mount": mnt, "total": total, "free": free })
        }).collect();
        let disks: Vec<Value> = g.disks.values().map(|m| json!({ "bsd": m.bsd, "model": m.model, "protocol": m.protocol, "size": m.size })).collect();
        json!({ "ok": true, "version": env!("CARGO_PKG_VERSION"), "auto": g.auto, "needFDA": g.need_fda, "erasing": g.erasing, "volumes": vols, "disks": disks })
    }

    fn request(&'static self, q: &Value) -> Value {
        let bsd = q["bsd"].as_str().unwrap_or("").to_string();
        if !bsd.is_empty() && !valid_bsd(&bsd) { return json!({ "ok": false, "error": "invalid disk" }) }
        let r = match q["cmd"].as_str().unwrap_or("") {
            "status" => return self.status(),
            "mount" => self.mount(&bsd),
            "unmount" => self.unmount(&bsd),
            "eject" => self.eject(&bsd),
            "erase" => self.erase(&bsd, q["label"].as_str().unwrap_or("")),
            "auto" => { let on = q["on"] == true; self.st().auto = on; fs::write(self.config(), json!({ "auto": on }).to_string()).map_err(|e| e.to_string()) }
            _ => Err("unknown command".into()),
        };
        match r { Ok(()) => json!({ "ok": true }), Err(e) => json!({ "ok": false, "error": e }) }
    }

    fn client(&'static self, s: UnixStream) {
        let (mut uid, mut gid) = (u32::MAX, 0);
        let bad = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } != 0;
        // Yalnızca ekran başındaki kullanıcı ve root.
        if bad || (uid != 0 && uid != Self::console_user().0 && self.dev.is_none()) { return }
        let Ok(mut w) = s.try_clone() else { return };
        let mut r = BufReader::new(std::io::Read::take(s, 1 << 20));
        let mut l = String::new();
        while matches!(r.read_line(&mut l), Ok(1..)) {
            let a = serde_json::from_str(&l).map(|q| self.request(&q)).unwrap_or(json!({ "ok": false, "error": "JSON" }));
            if writeln!(w, "{a}").is_err() { break }
            l.clear();
            r.get_mut().set_limit(1 << 20);
        }
    }

    /// launchd kapatırken: her şeyi diske yaz, birimleri temiz kapat.
    fn shutdown(&self) -> ! {
        let v: Vec<_> = self.st().vols.iter_mut().filter_map(|(b, v)| { v.parked = true; v.st = St::Busy; Some((b.clone(), v.child.take()?, v.mnt.take()?)) }).collect();
        for (b, c, m) in v {
            if Self::umount(&m, false).is_err() { let _ = Self::umount(&m, true); }
            self.cleanup(&b, Some(c), Some(m));
        }
        std::process::exit(0)
    }
}

impl da::Handler for Daemon {
    fn seen(&self, mut m: Media) {
        let me: &'static Daemon = DAEMON.get().unwrap();
        let mut g = self.st();
        if !m.internal && !m.whole { g.parts.insert(m.bsd.clone(), m.clone()); }
        Self::patch(&g, &mut m);
        // Disk imajları silme listesinde yalnızca geliştirme kipinde görünür.
        if m.whole && !m.internal && m.size > 0 && (self.dev.is_some() || !matches!(m.protocol.as_str(), "Disk Image" | "Virtual Interface")) {
            g.disks.insert(m.bsd.clone(), m.clone());
        }
        if !Self::ours(&m) {
            // Biçimlendirme sonrası tür değişmiş olabilir; bağlı olana dokunma.
            if g.vols.get(&m.bsd).is_some_and(|v| matches!(v.st, St::Idle | St::Error)) { g.vols.remove(&m.bsd); }
            return;
        }
        let bsd = m.bsd.clone();
        let (auto, erasing) = (g.auto, g.erasing.as_deref() == Some(whole(&bsd)));
        let isnew = !g.vols.contains_key(&bsd);
        let v = g.vols.entry(bsd.clone()).or_insert_with(|| Vol { m: m.clone(), st: St::Idle, parked: false, allow_native: !auto, ro: false, dirty: false,
            reason: String::new(), msg: String::new(), label: String::new(), mnt: None, child: None });
        if v.st == St::Idle && m.path.is_some() && !isnew { v.st = St::Native }
        if v.st == St::Native && m.path.is_none() { v.st = St::Idle }
        v.m = m;
        if isnew && v.m.path.is_some() && !auto { v.st = St::Native }
        if isnew && auto && !erasing { drop(g); me.spawn_mount(bsd) }
    }

    fn gone(&self, bsd: &str) {
        let me: &'static Daemon = DAEMON.get().unwrap();
        let mut g = self.st();
        g.disks.remove(bsd);
        g.parts.remove(bsd);
        g.formatted.remove(bsd);
        let Some(v) = g.vols.remove(bsd) else { return };
        drop(g);
        let bsd = bsd.to_string();
        thread::spawn(move || {
            // Köprü hâlâ yanıt verirken zorla ayır; sonra kapat.
            if let Some(p) = &v.mnt { let _ = Self::umount(p, true); }
            me.cleanup(&bsd, v.child, v.mnt);
        });
    }

    fn allow_native(&self, m: &Media) -> bool {
        let g = self.st();
        if g.erasing.as_deref() == Some(whole(&m.bsd)) { return false }
        let mut m = m.clone();
        Self::patch(&g, &mut m);
        if !Self::ours(&m) { return true }
        match g.vols.get(&m.bsd) { Some(v) => v.allow_native, None => !g.auto }
    }
}

static DAEMON: std::sync::OnceLock<Daemon> = std::sync::OnceLock::new();

pub fn main() -> ! {
    let dev = std::env::var_os("CILINGIR_DEV").map(PathBuf::from);
    if dev.is_none() && unsafe { libc::getuid() } != 0 { log("servis root olarak çalışmalı"); std::process::exit(1) }
    let d = DAEMON.get_or_init(|| Daemon { s: Mutex::default(), dev });
    d.st().auto = fs::read_to_string(d.config()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).is_none_or(|v| v["auto"] != false);
    let dir = d.run_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::create_dir_all(d.volumes());
    // Dizin aranabilir, alt dizinler kullanıcıya özel (0700).
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755));
    let path = d.dev.as_ref().map_or("/var/run/cilingir.sock".into(), |p| p.join("ctl.sock"));
    let _ = fs::remove_file(&path);
    let ls = UnixListener::bind(&path).expect("denetim soketi");
    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o666));
    // SIGTERM ayrı iş parçacığında beklenir; süreçteki tüm iş parçacıklarında engellidir.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        thread::spawn(move || { let mut n = 0; libc::sigwait(&set, &mut n); d.shutdown() });
    }
    thread::spawn(move || for s in ls.incoming().flatten() { thread::spawn(move || d.client(s)); });
    thread::spawn(move || d.watch());
    log(format!("servis {} başladı", env!("CARGO_PKG_VERSION")));
    da::run(d)
}
