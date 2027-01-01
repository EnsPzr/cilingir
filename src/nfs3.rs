//! ONC RPC + MOUNT v3 + NFS v3 (RFC 5531, RFC 1813)
use crate::ffi::Time;
use crate::fs::{Fh, Fs, Kind, R, Stat};
use libc::{EACCES, EEXIST, EINVAL, EIO, ENOTSUP, EPERM, ESTALE};
use std::collections::VecDeque;

pub const MAXIO: usize = 1024 * 1024;
const FH_MAGIC: u32 = 0x4e59_317a;
const FSID: u64 = 0x4e54_5946;

pub struct Server { uid: u32, gid: u32, verf: u64, trace: bool, excl: VecDeque<(u64, u64)> }

/// XDR okuyucu; taşmada hata verir.
struct In<'a>(&'a [u8]);
impl<'a> In<'a> {
    fn u32(&mut self) -> R<u32> {
        let (h, t) = self.0.split_first_chunk::<4>().ok_or(EINVAL)?;
        self.0 = t;
        Ok(u32::from_be_bytes(*h))
    }
    fn u64(&mut self) -> R<u64> { Ok((self.u32()? as u64) << 32 | self.u32()? as u64) }
    fn opaque(&mut self, max: usize) -> R<&'a [u8]> {
        let n = self.u32()? as usize;
        let pad = n.checked_next_multiple_of(4).ok_or(EINVAL)?;
        if n > max || pad > self.0.len() { return Err(EINVAL) }
        let (h, t) = self.0.split_at(pad);
        self.0 = t;
        Ok(&h[..n])
    }
    fn name(&mut self) -> R<&'a [u8]> { self.opaque(4096) }
    fn fh(&mut self) -> R<Fh> {
        let b = self.opaque(64)?;
        let mut i = In(b);
        if b.len() != 20 || i.u32()? != FH_MAGIC { return Err(ESTALE) }
        Ok(Fh { seq: i.u32()?, ino: i.u64()?, strm: i.u32()? != 0 })
    }
}

type Out = Vec<u8>;
trait Xdr {
    fn u32(&mut self, v: u32);
    fn u64(&mut self, v: u64);
    fn opaque(&mut self, d: &[u8]);
    fn fh(&mut self, f: Fh);
    fn time(&mut self, t: Time);
}
impl Xdr for Out {
    fn u32(&mut self, v: u32) { self.extend(v.to_be_bytes()) }
    fn u64(&mut self, v: u64) { self.extend(v.to_be_bytes()) }
    fn opaque(&mut self, d: &[u8]) {
        self.u32(d.len() as u32);
        self.extend_from_slice(d);
        self.extend(&[0u8; 3][..d.len().wrapping_neg() & 3]);
    }
    fn fh(&mut self, f: Fh) { for v in [20, FH_MAGIC, f.seq, (f.ino >> 32) as u32, f.ino as u32, f.strm as u32] { self.u32(v) } }
    fn time(&mut self, t: Time) {
        // NFSv3 saniyesi işaretsiz 32 bit; 1970 öncesi 0'a kırpılır.
        self.u32(t.sec.clamp(0, u32::MAX as i64) as u32);
        self.u32(if t.sec < 0 { 0 } else { t.nsec as u32 });
    }
}

fn status(e: i32) -> u32 {
    match e {
        libc::EPERM => 1, libc::ENOENT => 2, libc::ENXIO => 6, libc::EACCES => 13, libc::EEXIST => 17, libc::EXDEV => 18,
        libc::ENODEV => 19, libc::ENOTDIR => 20, libc::EISDIR => 21, libc::EINVAL | libc::EILSEQ => 22, libc::EFBIG => 27,
        libc::ENOSPC => 28, libc::EROFS => 30, libc::EMLINK => 31, libc::ENAMETOOLONG => 63, libc::ENOTEMPTY => 66,
        libc::EDQUOT => 69, libc::ESTALE => 70, libc::ENOTSUP | libc::EOPNOTSUPP => 10004, _ => 5,
    }
}
fn code<T>(r: &R<T>) -> u32 { match r { Ok(_) => 0, Err(e) => status(*e) } }

#[derive(Default)]
struct Sattr { size: Option<u64>, at: Option<Time>, mt: Option<Time> }
fn now() -> Time {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Time { sec: d.as_secs() as i64, nsec: d.subsec_nanos() as i64 }
}
fn sattr(i: &mut In) -> R<Sattr> {
    for _ in 0..3 { if i.u32()? != 0 { i.u32()?; } } // mod/uid/gid NTFS'te tutulmaz
    let size = if i.u32()? != 0 { Some(i.u64()?) } else { None };
    let mut t = || -> R<Option<Time>> { Ok(match i.u32()? { 0 => None, 1 => Some(now()), _ => Some(Time { sec: i.u32()? as i64, nsec: (i.u32()? % 1_000_000_000) as i64 }) }) };
    Ok(Sattr { size, at: t()?, mt: t()? })
}

const PROCS: [&str; 22] = ["null", "getattr", "setattr", "lookup", "access", "readlink", "read", "write", "create", "mkdir", "symlink",
    "mknod", "remove", "rmdir", "rename", "link", "readdir", "readdirplus", "fsstat", "fsinfo", "pathconf", "commit"];

impl Server {
    pub fn new(uid: u32, gid: u32) -> Self {
        let mut v = [0u8; 8];
        unsafe { libc::arc4random_buf(v.as_mut_ptr().cast(), 8) };
        Server { uid, gid, verf: u64::from_ne_bytes(v), trace: std::env::var_os("CILINGIR_TRACE").is_some(), excl: VecDeque::new() }
    }

    fn attr(&self, b: &mut Out, a: &Stat) {
        for v in [a.kind as u32, if a.kind == Kind::Lnk { 0o777 } else { 0o755 }, a.nlink, self.uid, self.gid] { b.u32(v) }
        for v in [a.size, a.used, 0, FSID, a.fh.ino | (a.fh.strm as u64) << 62] { b.u64(v) }
        for t in [a.at, a.mt, a.ct] { b.time(t) }
    }
    fn post(&self, b: &mut Out, a: R<Stat>) {
        match a { Ok(a) => { b.u32(1); self.attr(b, &a) } Err(_) => b.u32(0) }
    }
    fn wcc(&self, b: &mut Out, pre: &R<Stat>, post: R<Stat>) {
        match pre { Ok(p) => { b.u32(1); b.u64(p.size); b.time(p.mt); b.time(p.ct) } Err(_) => b.u32(0) }
        self.post(b, post)
    }

    fn create(&mut self, fs: &mut Fs, i: &mut In, b: &mut Out, proc: u32, w: bool) {
        let Ok(d) = i.fh() else { b.u32(status(ESTALE)); b.u32(0); b.u32(0); return };
        let pre = fs.getattr(d);
        let r = (|| -> R<Fh> {
            let name = i.name()?;
            let (mut s, mut how, mut verf, mut target) = (Sattr::default(), 0, 0, &[][..]);
            let kind = match proc { 9 => Kind::Dir, 10 => Kind::Lnk, _ => Kind::Reg };
            match proc {
                8 => { how = i.u32()?; if how == 2 { verf = i.u64()? } else { s = sattr(i)? } }
                11 => { if i.u32()? != 1 { return Err(ENOTSUP) } s = sattr(i)? }
                _ => { s = sattr(i)?; if proc == 10 { target = i.opaque(8192)? } }
            }
            if !w { return Err(EACCES) }
            let f = match fs.create(d, name, kind, target) {
                Ok(f) => {
                    // Yanıtı kaybolup yinelenen EXCLUSIVE isteği tanıyabilmek için
                    if how == 2 { self.excl.push_back((f.ino, verf)); if self.excl.len() > 64 { self.excl.pop_front(); } }
                    f
                }
                Err(EEXIST) if proc == 8 && how != 1 => {
                    let f = fs.lookup(d, name)?;
                    if how == 2 { if !self.excl.contains(&(f.ino, verf)) { return Err(EEXIST) } }
                    else if fs.getattr(f)?.kind != Kind::Reg { return Err(EEXIST) }
                    f
                }
                Err(e) => return Err(e),
            };
            if kind != Kind::Lnk && (s.size.is_some() || s.at.is_some() || s.mt.is_some()) {
                fs.setattr(f, s.size.filter(|_| kind == Kind::Reg), s.at, s.mt)?;
            }
            Ok(f)
        })();
        b.u32(code(&r));
        if let Ok(f) = r { b.u32(1); b.fh(f); self.post(b, fs.getattr(f)) }
        self.wcc(b, &pre, fs.getattr(d));
    }

    fn readdir(&self, fs: &mut Fs, i: &mut In, b: &mut Out, plus: bool) -> R<()> {
        let (d, cookie) = (i.fh()?, i.u64()?);
        i.u64()?; // cookieverf: çerezler kalıcı olduğundan gerekmez
        let mut max = i.u32()? as usize;
        if plus { max = i.u32()? as usize }
        let limit = max.min(MAXIO).saturating_sub(256).max(256);
        // Listeyi ödünç tutarken öznitelik okunamaz; bu sayfaya sığabilecek kadarını kopyala.
        let l = match fs.list(d) { Ok(l) => l, Err(e) => { b.u32(status(e)); let a = fs.getattr(d); self.post(b, a); return Ok(()) } };
        let k = if cookie > 2 { l.partition_point(|e| e.cookie <= cookie) } else { 0 };
        let mut page: Vec<(u64, Fh, Vec<u8>)> = Vec::new();
        let (mut room, mut more) = (limit, false);
        for e in l[k..].iter().filter(|e| !e.dead) {
            let c = 28 + e.name.len();
            if c > room && !page.is_empty() { more = true; break }
            room = room.saturating_sub(c);
            page.push((e.cookie, e.fh, e.name.clone()));
        }
        if cookie < 2 { let up = fs.parent(d).unwrap_or(d); page.insert(0, (2, up, b"..".to_vec())) }
        if cookie < 1 { page.insert(0, (1, d, b".".to_vec())) }
        b.u32(0);
        self.post(b, fs.getattr(d));
        b.u64(0);
        let start = b.len();
        let mut eof = !more;
        for (n, (ck, f, name)) in page.iter().enumerate() {
            let need = 24 + name.len() + 4 + if plus { 120 } else { 0 };
            if n > 0 && b.len() - start + need > limit { eof = false; break }
            b.u32(1); b.u64(f.ino); b.opaque(name); b.u64(*ck);
            if plus {
                match fs.getattr(*f) {
                    Ok(a) => { b.u32(1); self.attr(b, &a); b.u32(1); b.fh(a.fh) }
                    Err(_) => { b.u32(0); b.u32(0) }
                }
            }
        }
        b.u32(0);
        b.u32(eof as u32);
        Ok(())
    }

    /// Hata dönerse çağıran, o işlemin boş hata gövdesini yazar.
    fn nfs(&mut self, fs: &mut Fs, proc: u32, i: &mut In, b: &mut Out, uid: u32) -> R<()> {
        let w = uid == self.uid || uid == 0;
        let may = |e: i32| if w { Ok(()) } else { Err(e) };
        match proc {
            0 => {}
            1 => { let a = fs.getattr(i.fh()?)?; b.u32(0); self.attr(b, &a) }
            2 => {
                let (f, s) = (i.fh()?, sattr(i)?);
                let pre = fs.getattr(f);
                let guard = if i.u32()? != 0 { Some((i.u32()?, i.u32()?)) } else { None };
                if let (Some(g), Ok(p)) = (guard, &pre) && g != (p.ct.sec as u32, p.ct.nsec as u32) { b.u32(10002) }
                else { let r = may(EPERM).and_then(|_| fs.setattr(f, s.size, s.at, s.mt)); b.u32(code(&r)) }
                self.wcc(b, &pre, fs.getattr(f));
            }
            3 => {
                let (d, n) = (i.fh()?, i.name()?);
                let r = match n { b"." => Ok(d), b".." => fs.parent(d), _ => fs.lookup(d, n) }.and_then(|f| fs.getattr(f));
                b.u32(code(&r));
                if let Ok(a) = r { b.fh(a.fh); b.u32(1); self.attr(b, &a) }
                self.post(b, fs.getattr(d));
            }
            4 => {
                let (a, want) = (fs.getattr(i.fh()?)?, i.u32()?);
                b.u32(0);
                self.post(b, Ok(a));
                let can = 0x01 | 0x02 | 0x20 | if w && !fs.ro { 0x04 | 0x08 | 0x10 } else { 0 };
                b.u32(want & can);
            }
            5 => {
                let f = i.fh()?;
                let r = fs.readlink(f).and_then(|t| if t.len() > 16384 { Err(EIO) } else { Ok(t) });
                b.u32(code(&r));
                self.post(b, fs.getattr(f));
                if let Ok(t) = r { b.opaque(&t) }
            }
            6 => {
                let (f, off, n) = (i.fh()?, i.u64()?, (i.u32()? as usize).min(MAXIO));
                // Veri kopyalanmasın diye doğrudan yanıttaki yerine okunur:
                // durum(4) + öznitelik(4+84) + sayı, eof, uzunluk(12)
                let (at, data) = (b.len(), b.len() + 104);
                b.resize(data + n + 3, 0);
                let r = fs.read(f, &mut b[data..data + n], off).and_then(|g| Ok((g, fs.getattr(f)?)));
                b.truncate(at);
                b.u32(code(&r));
                match r {
                    Ok(((got, eof), a)) => {
                        b.u32(1); self.attr(b, &a);
                        b.u32(got as u32); b.u32(eof as u32); b.u32(got as u32);
                        debug_assert_eq!(b.len(), data);
                        // truncate belleği korur; [data, data+n+3) az önce yazıldı.
                        unsafe { b.set_len(data + got.next_multiple_of(4)) };
                        b[data + got..].fill(0);
                    }
                    Err(_) => self.post(b, fs.getattr(f)),
                }
            }
            7 => {
                let (f, off) = (i.fh()?, i.u64()?);
                i.u32()?;
                let (stable, d) = (i.u32()? != 0, i.opaque(MAXIO)?);
                let pre = fs.getattr(f);
                let r = may(EACCES).and_then(|_| fs.write(f, d, off)).and_then(|_| if stable { fs.commit(f) } else { Ok(()) });
                b.u32(code(&r));
                self.wcc(b, &pre, fs.getattr(f));
                if r.is_ok() { b.u32(d.len() as u32); b.u32(if stable { 2 } else { 0 }); b.u64(self.verf) }
            }
            8..=11 => self.create(fs, i, b, proc, w),
            12 | 13 => {
                let (d, n) = (i.fh()?, i.name()?);
                let pre = fs.getattr(d);
                let r = may(EACCES).and_then(|_| fs.remove(d, n, proc == 13));
                b.u32(code(&r));
                self.wcc(b, &pre, fs.getattr(d));
            }
            14 => {
                let (d, n, d2, n2) = (i.fh()?, i.name()?, i.fh()?, i.name()?);
                let (p, p2) = (fs.getattr(d), fs.getattr(d2));
                let r = may(EACCES).and_then(|_| fs.rename(d, n, d2, n2));
                b.u32(code(&r));
                self.wcc(b, &p, fs.getattr(d));
                self.wcc(b, &p2, fs.getattr(d2));
            }
            15 => {
                let (f, d, n) = (i.fh()?, i.fh()?, i.name()?);
                let pre = fs.getattr(d);
                let r = may(EACCES).and_then(|_| fs.link(f, d, n));
                b.u32(code(&r));
                self.post(b, fs.getattr(f));
                self.wcc(b, &pre, fs.getattr(d));
            }
            16 | 17 => self.readdir(fs, i, b, proc == 17)?,
            18 => {
                let a = fs.getattr(i.fh()?)?;
                let s = fs.statfs();
                b.u32(0);
                self.post(b, Ok(a));
                for v in [s.total, s.free, s.free, s.files, s.ffree, s.ffree] { b.u64(v) }
                b.u32(0);
            }
            19 => {
                let a = fs.getattr(i.fh()?)?;
                b.u32(0);
                self.post(b, Ok(a));
                for _ in 0..2 { b.u32(MAXIO as u32); b.u32(MAXIO as u32); b.u32(4096) }
                b.u32(65536);
                b.u64(i64::MAX as u64);
                b.u32(0); b.u32(100); // zaman çözünürlüğü 100 ns
                b.u32(0x1 | 0x2 | 0x8 | 0x10); // LINK SYMLINK HOMOGENEOUS CANSETTIME
            }
            20 => {
                let a = fs.getattr(i.fh()?)?;
                b.u32(0);
                self.post(b, Ok(a));
                // linkmax, namemax, no_trunc, chown_restricted, case_insensitive, case_preserving
                for v in [1024, 255, 1, 1, 1, 1] { b.u32(v) }
            }
            21 => {
                let f = i.fh()?;
                let pre = fs.getattr(f);
                let r = if pre.is_ok() { fs.commit(f) } else { Err(ESTALE) };
                b.u32(code(&r));
                self.wcc(b, &pre, fs.getattr(f));
                if r.is_ok() { b.u64(self.verf) }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Bir RPC çağrısını işler, yanıtı kayıt işaretiyle `b`ye ekler. None: bağlantıyı kapat.
    pub fn handle(&mut self, fs: &mut Fs, msg: &[u8], b: &mut Out) -> Option<()> {
        let mut i = In(msg);
        let xid = i.u32().ok()?;
        if i.u32().ok()? != 0 { return None }
        let (rpcv, prog, vers, proc) = (i.u32().ok()?, i.u32().ok()?, i.u32().ok()?, i.u32().ok()?);
        let (flavor, cred) = (i.u32().ok()?, i.opaque(400).ok()?);
        i.u32().ok()?;
        i.opaque(400).ok()?;
        let auth = |c| -> R<u32> { let mut c = In(c); c.u32()?; c.opaque(255)?; c.u32() };
        let uid = if flavor == 1 { auth(cred).unwrap_or(u32::MAX - 1) } else { u32::MAX - 1 };
        let rec = b.len();
        for v in [0, xid, 1] { b.u32(v) }
        let (nfs, mnt) = (prog == 100003, prog == 100005);
        if rpcv != 2 { for v in [1, 0, 2, 2] { b.u32(v) } } else {
            for _ in 0..3 { b.u32(0) }
            if !nfs && !mnt { b.u32(1) }
            else if vers != 3 { for v in [2, 3, 3] { b.u32(v) } }
            else if proc > if nfs { 21 } else { 5 } { b.u32(3) }
            else {
                b.u32(0);
                let at = b.len();
                if nfs {
                    let args = i.0;
                    // Beklenmeyen bir durum tüm birimi düşürmesin; isteğe hata dön.
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.nfs(fs, proc, &mut i, b, uid))).unwrap_or(Err(EIO));
                    if let Err(e) = r {
                        b.truncate(at);
                        b.u32(status(e));
                        // Başarısız yanıtın isteğe bağlı öznitelik alanları (hepsi "yok")
                        for _ in 0..[0, 0, 2, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 4, 3, 1, 1, 1, 1, 1, 2][proc as usize] { b.u32(0) }
                    }
                    if self.trace && proc != 0 { Self::log(proc, args, &b[at..]) }
                } else if proc == 1 {
                    let r = fs.root();
                    b.u32(code(&r));
                    if let Ok(f) = r { b.fh(f); b.u32(1); b.u32(1) } // tek yöntem: AUTH_SYS
                } else if proc == 2 || proc == 5 { b.u32(0) }
            }
        }
        let n = (b.len() - rec - 4) as u32 | 0x8000_0000;
        b[rec..rec + 4].copy_from_slice(&n.to_be_bytes());
        Some(())
    }

    fn log(proc: u32, args: &[u8], rep: &[u8]) {
        let mut i = In(args);
        let (Ok(f), Ok(st)) = (i.fh(), In(rep).u32()) else { return };
        let mut s = format!("{:<11} {}{}", PROCS[proc as usize], f.ino, if f.strm { "#" } else { "" });
        let named = proc == 3 || (8..=14).contains(&proc);
        if named && let Ok(n) = i.name() { s += &format!(" {:?}", String::from_utf8_lossy(n)) }
        if proc == 14 && let (Ok(d), Ok(n)) = (i.fh(), i.name()) { s += &format!(" => {} {:?}", d.ino, String::from_utf8_lossy(n)) }
        if (proc == 6 || proc == 7) && let (Ok(o), Ok(n)) = (i.u64(), i.u32()) { s += &format!(" @{o} +{n}") }
        eprintln!("{s} -> {st}");
    }
}
