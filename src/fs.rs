//! libntfs-3g üzerinde inode tabanlı dosya sistemi işlemleri.
//!
//! Değişmez kural: libntfs, aynı inode'un iki kopyası açıkken tutarsızlaşır. Bu
//! yüzden yalnızca normal dosyalar açık tutulur (`open`), dizinler her işlemde
//! açılıp kapatılır; bir dosyaya ad ekleyen/silen işlemlerden önce o dosya
//! `evict` edilir. Her şey tek iş parçacığında çalışır.
use crate::ffi::*;
use crate::macio;
use crate::names::{self, Name};
use libc::{c_int, c_void, EEXIST, EFBIG, EINVAL, EIO, EISDIR, ENOENT, ENOTDIR, ENOTSUP, EPERM, EROFS, ESTALE};
use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::ptr::null;
use std::time::{Duration, Instant};

pub type R<T> = Result<T, i32>;

const ROOT: u64 = 5;
const FIRST_USER: u64 = 24;
const MREF_MASK: u64 = 0xFFFF_FFFF_FFFF;
const F_HIDDEN: u32 = 0x2;
const F_SYSTEM: u32 = 0x4;
const F_ARCHIVE: u32 = 0x20;
const F_REPARSE: u32 = 0x400;
const INTX_LNK: &[u8; 8] = b"IntxLNK\x01";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Reg = 1, Dir = 2, Lnk = 5 } // NFSv3 ftype3 değerleri

/// `strm`: dosyanın kendisi değil, macOS meta verisini (AppleDouble, "._ad") tutan
/// NTFS akışı. macOS bunu ayrı dosya sanır; diskte ayrı dosya oluşmaz.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Fh { pub ino: u64, pub seq: u32, pub strm: bool }

#[derive(Clone, Copy)]
pub struct Stat { pub fh: Fh, pub kind: Kind, pub nlink: u32, pub size: u64, pub used: u64, pub at: Time, pub mt: Time, pub ct: Time }

pub struct Entry { pub cookie: u64, pub fh: Fh, pub name: Vec<u8>, pub dead: bool }

#[derive(Default)]
pub struct MountInfo { pub ro: bool, pub reason: &'static str, pub was_dirty: bool, pub label: String }

/// libntfs inode'u. Hatayı görmek için `close` çağrılır; erken dönüşlerde Drop kapatır.
struct Ni(*mut Inode);
impl Ni {
    fn stat(&self) -> InoStat { let mut s = InoStat::default(); unsafe { ny_istat(self.0, &mut s) }; s }
    fn close(self) -> R<()> {
        let p = self.0;
        std::mem::forget(self);
        set_errno(0);
        if unsafe { ntfs_inode_close(p) } == 0 { return Ok(()) }
        let e = last();
        unsafe { ntfs_inode_real_close(p) };
        Err(e)
    }
    fn into_raw(self) -> *mut Inode { let p = self.0; std::mem::forget(self); p }
    fn touch(&self, data: bool) { unsafe { ny_touch(self.0, data as c_int) } }
}
impl Drop for Ni { fn drop(&mut self) { unsafe { ntfs_inode_close(self.0) }; } }

struct Na(*mut Attr);
impl Na {
    fn open(ni: &Ni, name: &[u16]) -> R<Na> {
        set_errno(0);
        let p = unsafe { ny_data(ni.0, name.as_ptr(), name.len() as u32) };
        if p.is_null() { Err(last()) } else { Ok(Na(p)) }
    }
    fn stat(&self) -> AttrStat { let mut s = AttrStat::default(); unsafe { ny_astat(self.0, &mut s) }; s }
    fn read(&self, buf: &mut [u8], off: u64) -> R<()> {
        let mut done = 0;
        while done < buf.len() {
            set_errno(0);
            let b = &mut buf[done..];
            let r = unsafe { ntfs_attr_pread(self.0, off as i64 + done as i64, b.len() as i64, b.as_mut_ptr().cast()) };
            if r <= 0 { return Err(last()) }
            done += r as usize;
        }
        Ok(())
    }
    fn write(&self, buf: &[u8], off: u64) -> R<()> {
        if off > i64::MAX as u64 - buf.len() as u64 { return Err(EFBIG) }
        let mut done = 0;
        while done < buf.len() {
            set_errno(0);
            let b = &buf[done..];
            let r = unsafe { ntfs_attr_pwrite(self.0, off as i64 + done as i64, b.len() as i64, b.as_ptr().cast()) };
            if r <= 0 { return Err(last()) }
            done += r as usize;
        }
        Ok(())
    }
    fn truncate(&self, n: u64) -> R<()> {
        set_errno(0);
        if unsafe { ntfs_attr_truncate(self.0, n as i64) } == 0 { Ok(()) } else { Err(last()) }
    }
}
impl Drop for Na { fn drop(&mut self) { unsafe { ntfs_attr_close(self.0) } } }

// Alan sırası önemli: na, ni'den önce bırakılmalı.
struct Open { ino: u64, na: Na, ni: Ni, dirty: bool, comp: bool, used: u64 }
impl Open {
    fn close(self) -> R<()> {
        let Open { na, ni, comp, .. } = self;
        set_errno(0);
        let r = if comp && unsafe { ntfs_attr_pclose(na.0) } != 0 { Err(last()) } else { Ok(()) };
        drop(na);
        r.and(ni.close())
    }
}

struct List { ino: u64, used: u64, v: Vec<Entry> }
struct Ghost { dir: u64, ino: u64, t: Instant, name: Name }

pub struct Fs {
    vol: *mut Vol,
    mnt: CString,
    pub ro: bool,
    orig_dirty: bool,
    dirty_mark: bool,
    last_mut: Instant,
    open: Vec<Open>,
    lists: Vec<List>,
    /// Yeniden adlandırmada çekirdek önce X'i taşır, sonra "._X"i arar; bulamazsa
    /// hedefteki "._Y"yi artık sanıp siler. Son taşımalar bu yüzden hatırlanır.
    ghosts: VecDeque<Ghost>,
    clock: u64,
    vs: Name,
}

fn forbidden(ino: u64) -> bool { ino < FIRST_USER && ino != ROOT }
fn split_ref(m: u64) -> Fh { Fh { ino: m & MREF_MASK, seq: (m >> 48) as u32, strm: false } }
fn vs_base(name: &[u8]) -> Option<&[u8]> { name.strip_prefix(b"._").filter(|b| !b.is_empty()) }

/// Aynı dizindeki sabit bağları da ayıran, silme/eklemeden etkilenmeyen çerez.
fn cookie(ino: u64, name: &[u8]) -> u64 {
    let h = name.iter().fold(2166136261u32, |h, &b| (h ^ b as u32).wrapping_mul(16777619));
    ino << 15 | ((h ^ h >> 15) & 0x7FFF) as u64
}

extern "C" fn filler(arg: *mut c_void, name: *const u16, n: c_int, kind: c_int, _pos: i64, mref: u64, _dt: u32) -> c_int {
    const DOS: c_int = 2;
    let (dir, v) = unsafe { &mut *arg.cast::<(u64, Vec<Entry>)>() };
    let fh = split_ref(mref);
    if kind == DOS || fh.ino < FIRST_USER { return 0 }
    let raw = unsafe { std::slice::from_raw_parts(name, n as usize) };
    if raw.iter().any(|&c| c == 0 || c == b'/' as u16) { return 0 }
    let u: Name = raw.iter().map(|&c| names::from_sfm(c)).collect();
    let name = names::to8(&u);
    if *dir == ROOT && (name.eq_ignore_ascii_case(b"$RECYCLE.BIN") || name.eq_ignore_ascii_case(b"System Volume Information")) { return 0 }
    v.push(Entry { cookie: cookie(fh.ino, &name), fh, name, dead: false });
    0
}

impl Fs {
    // ---------- birim ----------

    pub fn mount(dev: &str, mnt: &str, want_ro: bool, force: bool) -> R<(Fs, MountInfo)> {
        let cdev = CString::new(dev).map_err(|_| EINVAL)?;
        let mut mi = MountInfo::default();
        let mut vol = std::ptr::null_mut();
        if want_ro { mi.reason = "requested" } else {
            vol = unsafe { ny_mount(cdev.as_ptr(), 0, force as c_int) };
            if vol.is_null() {
                mi.reason = match last() { EPERM => "hibernated", libc::EOPNOTSUPP => "unclean", EROFS => "device", e => return Err(e) };
            }
        }
        if vol.is_null() {
            vol = unsafe { ny_mount(cdev.as_ptr(), 1, 0) };
            if vol.is_null() { return Err(last()) }
        }
        unsafe {
            mi.ro = !mi.reason.is_empty() || ny_ro(vol) != 0;
            if ny_prepare(vol) != 0 { return Err(last()) }
            mi.was_dirty = ny_dirty(vol) != 0;
            let l = ny_label(vol);
            if !l.is_null() { mi.label = CStr::from_ptr(l).to_string_lossy().into_owned() }
        }
        let fs = Fs {
            vol, mnt: CString::new(mnt).map_err(|_| EINVAL)?, ro: mi.ro, orig_dirty: mi.was_dirty, dirty_mark: false,
            last_mut: Instant::now(), open: vec![], lists: vec![], ghosts: VecDeque::new(), clock: 0,
            vs: "AppleDouble".encode_utf16().collect(),
        };
        Ok((fs, mi))
    }

    fn dev(&self) -> &mut macio::Mio { macio::of(unsafe { ny_dev(self.vol) }) }
    pub fn error(&self) -> i32 { self.dev().error() }
    pub fn busy(&self) -> bool { self.open.iter().any(|o| o.dirty) || self.dev().is_dirty() }

    fn set_dirty(&mut self, on: bool) -> R<()> {
        set_errno(0);
        if unsafe { ny_set_dirty(self.vol, on as c_int) } != 0 { return Err(last()) }
        // İşaret, koruduğu değişikliklerden önce diske ulaşmalı.
        self.dev().flush()?;
        self.dirty_mark = on;
        Ok(())
    }

    /// Her değiştiren işlemin başında: ani çıkarmada Windows chkdsk önerebilsin.
    fn mutate(&mut self) -> R<()> {
        if self.ro { return Err(EROFS) }
        if self.error() != 0 { return Err(EIO) }
        self.last_mut = Instant::now();
        if !self.dirty_mark && !self.orig_dirty { self.set_dirty(true)? }
        Ok(())
    }

    fn close_all(&mut self) -> R<()> { self.open.drain(..).fold(Ok(()), |r, o| o.close().and(r)) }

    fn sync_all(&mut self) -> R<()> {
        let mut r = Ok(());
        for i in (0..self.open.len()).rev() { r = self.sync_open(i).and(r) }
        set_errno(0);
        if unsafe { ny_sync_meta(self.vol) } != 0 { r = Err(last()) }
        self.dev().flush().and(r)
    }

    /// Yaklaşık saniyede bir. Boşta kalınca birimi "temiz" işaretler; böylece
    /// kopyalama bittikten sonra çıkarmadan çekilen disk bile kirli görünmez.
    pub fn tick(&mut self) {
        if self.ro || self.error() != 0 { return }
        if self.busy() { let _ = self.sync_all(); return }
        if self.dirty_mark && self.last_mut.elapsed() >= Duration::from_secs(3) {
            if self.close_all().is_err() || self.sync_all().is_err() || self.dev().hwsync().is_err() { return }
            if self.set_dirty(false).is_ok() { let _ = self.dev().hwsync(); }
        }
    }

    pub fn umount(mut self) -> R<()> {
        let mut r = self.close_all();
        if !self.ro {
            r = self.sync_all().and(r);
            // Hata olduysa kirli işareti bilerek kalır.
            if r.is_ok() && self.dirty_mark { r = self.set_dirty(false) }
        }
        set_errno(0);
        if unsafe { ntfs_umount(self.vol, 0) } != 0 { r = r.and(Err(last())) }
        r
    }

    pub fn statfs(&self) -> Statfs { let mut s = Statfs::default(); unsafe { ny_statfs(self.vol, &mut s) }; s }

    // ---------- inode açma ----------

    fn raw_open(&self, ino: u64) -> R<Ni> {
        set_errno(0);
        let p = unsafe { ntfs_inode_open(self.vol, ino) };
        if p.is_null() { Err(last()) } else { Ok(Ni(p)) }
    }
    fn iopen(&self, fh: Fh) -> R<Ni> {
        if forbidden(fh.ino) { return Err(ESTALE) }
        let ni = self.raw_open(fh.ino).map_err(|e| if e == ENOENT || e == EINVAL { ESTALE } else { e })?;
        let s = ni.stat();
        if (fh.seq != 0 && s.seq != fh.seq) || s.extent != 0 { return Err(ESTALE) }
        Ok(ni)
    }
    fn dopen(&self, fh: Fh) -> R<Ni> {
        let ni = self.iopen(fh)?;
        let s = ni.stat();
        if fh.strm || s.dir == 0 || s.flags & F_REPARSE != 0 { return Err(ENOTDIR) }
        Ok(ni)
    }
    fn evict(&mut self, ino: u64) -> R<()> {
        match self.open.iter().position(|o| o.ino == ino) { Some(i) => self.open.swap_remove(i).close(), None => Ok(()) }
    }
    fn sync_open(&mut self, i: usize) -> R<()> {
        if !self.open[i].dirty { return Ok(()) }
        if self.open[i].comp { return self.open.swap_remove(i).close() } // sıkıştırma bloğunu tamamlar
        set_errno(0);
        if unsafe { ntfs_inode_sync(self.open[i].ni.0) } != 0 { return Err(last()) }
        self.open[i].dirty = false;
        Ok(())
    }
    fn fopen(&mut self, fh: Fh) -> R<&mut Open> {
        self.clock += 1;
        let used = self.clock;
        if let Some(i) = self.open.iter().position(|o| o.ino == fh.ino) {
            let o = &mut self.open[i];
            if fh.seq != 0 && o.ni.stat().seq != fh.seq { return Err(ESTALE) }
            o.used = used;
            return Ok(o);
        }
        if self.open.len() >= 24 {
            let old = (0..self.open.len()).min_by_key(|&i| self.open[i].used).unwrap();
            self.open.swap_remove(old).close()?;
        }
        let ni = self.iopen(fh)?;
        let s = ni.stat();
        if s.dir != 0 { return Err(EISDIR) }
        // WOF/OneDrive/dedup içeriği: ham okuma yanlış (sıfır) veri verirdi.
        if s.flags & F_REPARSE != 0 { return Err(ENOTSUP) }
        let na = Na::open(&ni, &[])?;
        self.open.push(Open { ino: fh.ino, na, ni, dirty: false, comp: false, used });
        Ok(self.open.last_mut().unwrap())
    }

    /// Dizinde adı arar; diskteki biçimiyle birlikte döndürür.
    fn find(&self, d: &Ni, name: &[u8]) -> R<Option<(Name, Fh)>> {
        for n in names::candidates(name)? {
            set_errno(0);
            let m = unsafe { ntfs_inode_lookup_by_name(d.0, n.as_ptr(), n.len() as c_int) };
            if m != u64::MAX { return Ok(Some((n, split_ref(m)))) }
            if errno() != 0 && errno() != ENOENT { return Err(errno()) }
        }
        Ok(None)
    }
    fn find_in(&self, dir: Fh, name: &[u8]) -> R<Option<(Name, Fh)>> { let d = self.dopen(dir)?; self.find(&d, name) }

    // ---------- öznitelikler ----------

    fn link_target(&self, ni: &Ni, s: &InoStat) -> Option<Vec<u8>> {
        if s.flags & F_REPARSE != 0 {
            let p = unsafe { ntfs_make_symlink(ni.0, self.mnt.as_ptr()) };
            if p.is_null() { return None }
            let v = unsafe { CStr::from_ptr(p).to_bytes().to_vec() };
            unsafe { libc::free(p.cast()) };
            return Some(v);
        }
        // ntfs-3g'nin yazdığı simgesel bağlar: SYSTEM bayraklı, "IntxLNK\1" başlıklı
        if s.flags & F_SYSTEM == 0 || s.dir != 0 || s.size <= 8 || s.size > 8 + 2 * 4096 { return None }
        let na = Na::open(ni, &[]).ok()?;
        let mut b = vec![0; na.stat().size as usize];
        na.read(&mut b, 0).ok()?;
        let t = b.strip_prefix(INTX_LNK)?;
        Some(names::to8(&t.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Name>()))
    }

    fn stat_of(&self, ni: &Ni) -> Stat {
        let s = ni.stat();
        let (kind, nlink, size, used) = match self.link_target(ni, &s) {
            Some(t) => (Kind::Lnk, 1, t.len() as u64, 0),
            None if s.dir != 0 => (Kind::Dir, 1, 4096, 4096),
            None => (Kind::Reg, s.links.max(1), s.size, s.alloc),
        };
        Stat { fh: Fh { ino: s.ino, seq: s.seq, strm: false }, kind, nlink, size, used, at: s.at, mt: s.mt, ct: s.ct }
    }

    pub fn getattr(&mut self, fh: Fh) -> R<Stat> {
        if fh.strm {
            let (ni, na) = self.vs_open(fh)?;
            let (s, a) = (ni.stat(), na.stat());
            drop(na);
            ni.close()?;
            return Ok(Stat { fh: Fh { ino: s.ino, seq: s.seq, strm: true }, kind: Kind::Reg, nlink: 1, size: a.size as u64, used: a.alloc as u64, at: s.ct, mt: s.ct, ct: s.ct });
        }
        if let Some(o) = self.open.iter().find(|o| o.ino == fh.ino) {
            if fh.seq != 0 && o.ni.stat().seq != fh.seq { return Err(ESTALE) }
            return Ok(self.stat_of(&o.ni));
        }
        let ni = self.iopen(fh)?;
        Ok(self.stat_of(&ni))
    }
    pub fn root(&mut self) -> R<Fh> { Ok(self.getattr(Fh { ino: ROOT, ..Fh::default() })?.fh) }

    pub fn setattr(&mut self, fh: Fh, size: Option<u64>, at: Option<Time>, mt: Option<Time>) -> R<()> {
        if size.is_none() && at.is_none() && mt.is_none() { return if self.ro { Err(EROFS) } else { self.getattr(fh).map(drop) } }
        self.mutate()?;
        if fh.strm {
            let Some(n) = size else { return Ok(()) };
            let (ni, na) = self.vs_open(fh)?;
            let r = if na.stat().size as u64 != n { na.truncate(n) } else { Ok(()) };
            return Self::vs_done(ni, na, true, r);
        }
        let times = |ni: &Ni| unsafe { ny_set_times(ni.0, at.as_ref().map_or(null(), |t| t), mt.as_ref().map_or(null(), |t| t)) };
        if let Some(want) = size {
            if want > i64::MAX as u64 { return Err(EFBIG) }
            let o = self.fopen(fh)?;
            let s = o.na.stat();
            o.dirty = true;
            if s.size as u64 != want {
                if s.compressed != 0 && want > s.size as u64 {
                    o.comp = true;
                    o.na.write(&[0], want - 1)?; // sıkıştırılmış dosya ancak yazılarak uzar
                } else { o.na.truncate(want)? }
                unsafe { ny_set_flags(o.ni.0, F_ARCHIVE, 0) };
            }
            o.ni.touch(true);
            times(&o.ni);
            return Ok(());
        }
        if let Some(o) = self.open.iter_mut().find(|o| o.ino == fh.ino) {
            if fh.seq != 0 && o.ni.stat().seq != fh.seq { return Err(ESTALE) }
            times(&o.ni);
            o.dirty = true;
            return Ok(());
        }
        let ni = self.iopen(fh)?;
        times(&ni);
        ni.close()
    }

    pub fn readlink(&mut self, fh: Fh) -> R<Vec<u8>> {
        if fh.strm { return Err(EINVAL) }
        self.evict(fh.ino)?;
        let ni = self.iopen(fh)?;
        self.link_target(&ni, &ni.stat()).ok_or(EINVAL)
    }

    // ---------- veri ----------

    /// `buf`'ın başına okur; (okunan bayt, dosya sonu) döndürür.
    pub fn read(&mut self, fh: Fh, buf: &mut [u8], off: u64) -> R<(usize, bool)> {
        fn rd(na: &Na, buf: &mut [u8], off: u64) -> R<(usize, bool)> {
            let left = (na.stat().size as u64).saturating_sub(off);
            let n = left.min(buf.len() as u64) as usize;
            na.read(&mut buf[..n], off)?;
            Ok((n, n as u64 == left))
        }
        if fh.strm {
            let (ni, na) = self.vs_open(fh)?;
            let r = rd(&na, buf, off);
            drop(na);
            return ni.close().and(r);
        }
        rd(&self.fopen(fh)?.na, buf, off)
    }

    pub fn write(&mut self, fh: Fh, buf: &[u8], off: u64) -> R<()> {
        self.mutate()?;
        if fh.strm {
            let (ni, na) = self.vs_open(fh)?;
            let r = na.write(buf, off);
            return Self::vs_done(ni, na, true, r);
        }
        let o = self.fopen(fh)?;
        o.dirty = true;
        o.comp |= o.na.stat().compressed != 0;
        o.na.write(buf, off)?;
        unsafe { ny_set_flags(o.ni.0, F_ARCHIVE, 0) };
        o.ni.touch(true);
        Ok(())
    }

    /// Sektörler en geç bir saniye içinde `tick` ile diske iner; her dosya
    /// kapanışında sürücüyü beklemek küçük dosya kopyalamayı çok yavaşlatırdı.
    pub fn commit(&mut self, fh: Fh) -> R<()> {
        if self.ro { return Ok(()) }
        if let Some(i) = self.open.iter().position(|o| o.ino == fh.ino) { self.sync_open(i)? }
        if self.error() != 0 { Err(EIO) } else { Ok(()) }
    }

    // ---------- macOS meta verisi (AppleDouble) akışı ----------

    fn vs_open(&mut self, fh: Fh) -> R<(Ni, Na)> {
        self.evict(fh.ino)?;
        let ni = self.iopen(fh)?;
        let na = Na::open(&ni, &self.vs).map_err(|e| if e == ENOENT { ESTALE } else { e })?;
        Ok((ni, na))
    }
    fn vs_done(ni: Ni, na: Na, wrote: bool, r: R<()>) -> R<()> {
        if wrote { ni.touch(false) }
        drop(na);
        ni.close().and(r)
    }
    /// "._X" adının ait olduğu X'i bulur; (tanıtıcı, akış var mı).
    fn vs_find(&mut self, dir: Fh, name: &[u8]) -> R<Option<(Fh, bool)>> {
        let Some(base) = vs_base(name) else { return Ok(None) };
        let hit = match self.find_in(dir, base)? {
            Some((_, f)) => Some(f.ino),
            None => {
                let n = names::escape(&names::nfc(&names::to16(base)?));
                self.ghosts.iter().rev().find(|g| g.dir == dir.ino && g.t.elapsed().as_secs() < 10 && g.name == n).map(|g| g.ino)
            }
        };
        let Some(ino) = hit.filter(|&i| !forbidden(i)) else { return Ok(None) };
        self.evict(ino)?;
        let ni = match self.iopen(Fh { ino, ..Fh::default() }) { Err(ESTALE) => return Ok(None), r => r? };
        let has = unsafe { ny_data_has(ni.0, self.vs.as_ptr(), self.vs.len() as u32) } != 0;
        let s = ni.stat();
        // Simgesel bağ ve özel içerikli dosyalara akış eklenmez.
        if !has && (s.flags & F_REPARSE != 0 || self.link_target(&ni, &s).is_some()) { return Err(ENOTSUP) }
        Ok(Some((Fh { ino, seq: s.seq, strm: true }, has)))
    }

    // ---------- dizin listeleri ----------

    fn list_drop(&mut self, ino: u64) { self.lists.retain(|l| l.ino != ino) }
    /// Silmede listeyi baştan okumamak için girdiyi işaretler.
    fn list_kill(&mut self, dir: u64, ino: u64) {
        let Some(l) = self.lists.iter_mut().find(|l| l.ino == dir) else { return };
        let a = l.v.partition_point(|e| e.fh.ino < ino);
        let n = l.v[a..].iter().take_while(|e| e.fh.ino == ino).count();
        if n == 1 { l.v[a].dead = true } else { self.list_drop(dir) }
    }
    /// Çereze göre sıralı dizin içeriği.
    pub fn list(&mut self, dir: Fh) -> R<&[Entry]> {
        self.clock += 1;
        let used = self.clock;
        if let Some(i) = self.lists.iter().position(|l| l.ino == dir.ino) {
            self.lists[i].used = used;
            return Ok(&self.lists[i].v);
        }
        let d = self.dopen(dir)?;
        let mut arg = (dir.ino, Vec::<Entry>::new());
        let mut pos = 0i64;
        // ntfs_readdir harf duyarsız kipte adları küçültür; geçici olarak kapat.
        unsafe { ny_case(self.vol, 1) };
        set_errno(0);
        let r = unsafe { ntfs_readdir(d.0, &mut pos, (&raw mut arg).cast(), filler) };
        let e = last();
        unsafe { ny_case(self.vol, 0) };
        if r != 0 { return Err(e) }
        drop(d);
        arg.1.sort_by_key(|e| e.cookie);
        if self.lists.len() >= 6 {
            let old = (0..self.lists.len()).min_by_key(|&i| self.lists[i].used).unwrap();
            self.lists.swap_remove(old);
        }
        self.lists.push(List { ino: dir.ino, used, v: arg.1 });
        Ok(&self.lists.last().unwrap().v)
    }

    // ---------- ad alanı ----------

    pub fn lookup(&mut self, dir: Fh, name: &[u8]) -> R<Fh> {
        match self.find_in(dir, name)? {
            Some((_, f)) if !forbidden(f.ino) => Ok(f),
            Some(_) => Err(ENOENT),
            None => match self.vs_find(dir, name) { Ok(Some((f, true))) => Ok(f), Ok(_) | Err(ENOTSUP) => Err(ENOENT), Err(e) => Err(e) },
        }
    }

    pub fn parent(&mut self, dir: Fh) -> R<Fh> {
        if dir.ino == ROOT { return Ok(dir) }
        let d = self.iopen(dir)?;
        set_errno(0);
        let p = unsafe { ntfs_dir_parent_inode(d.0) };
        if p.is_null() { return Err(last()) }
        let s = Ni(p).stat();
        Ok(Fh { ino: s.ino, seq: s.seq, strm: false })
    }

    pub fn create(&mut self, dir: Fh, name: &[u8], kind: Kind, target: &[u8]) -> R<Fh> {
        self.mutate()?;
        if self.find_in(dir, name)?.is_some() { return Err(EEXIST) }
        if kind == Kind::Reg && let Some((fh, has)) = self.vs_find(dir, name)? {
            if has { return Err(EEXIST) }
            let ni = self.iopen(fh)?;
            set_errno(0);
            if unsafe { ny_data_add(ni.0, self.vs.as_ptr(), self.vs.len() as u8) } != 0 { return Err(last()) }
            unsafe { ny_mark(ni.0) };
            ni.close()?;
            return Ok(fh);
        }
        let n = names::for_create(self.vol, name)?;
        let t = names::to16(target)?;
        let d = self.dopen(dir)?;
        set_errno(0);
        let p = unsafe {
            match kind {
                Kind::Lnk => ny_symlink(d.0, n.as_ptr(), n.len() as u8, t.as_ptr(), t.len() as c_int),
                _ => ny_create(d.0, n.as_ptr(), n.len() as u8, (kind == Kind::Dir) as c_int),
            }
        };
        if p.is_null() { return Err(last()) }
        let ni = Ni(p);
        let mut f = if kind == Kind::Reg { F_ARCHIVE } else { 0 };
        if n[0] == b'.' as u16 { f |= F_HIDDEN } // .DS_Store vb. Windows'ta gizli görünür
        unsafe { ny_set_flags(ni.0, f, 0) };
        let s = ni.stat();
        set_errno(0);
        let r = if unsafe { ntfs_inode_close_in_dir(ni.into_raw(), d.0) } != 0 { Err(last()) } else { Ok(()) };
        d.touch(true);
        self.list_drop(dir.ino);
        d.close().and(r)?;
        Ok(Fh { ino: s.ino, seq: s.seq, strm: false })
    }

    fn unlink_raw(&mut self, dir: u64, name: &[u16], ino: u64) -> R<()> {
        let d = self.raw_open(dir)?;
        let ni = self.raw_open(ino)?;
        d.touch(true);
        set_errno(0);
        // ntfs_delete her iki inode'u da her durumda kapatır.
        let r = unsafe { ntfs_delete(self.vol, null(), ni.into_raw(), d.into_raw(), name.as_ptr(), name.len() as u8) };
        if r == 0 { Ok(()) } else { Err(last()) }
    }
    fn link_raw(&mut self, ino: u64, dir: u64, name: &[u16]) -> R<()> {
        let ni = self.raw_open(ino)?;
        let d = match self.raw_open(dir) { Ok(d) => d, Err(e) => return ni.close().and(Err(e)) };
        set_errno(0);
        let r = if unsafe { ntfs_link(ni.0, d.0, name.as_ptr(), name.len() as u8) } != 0 { Err(last()) } else {
            ni.touch(false);
            d.touch(true);
            Ok(())
        };
        // Önce dizin kapanmalı: ni kapanırken üst dizinin indeksini kendisi açar.
        let a = d.close();
        let b = ni.close();
        r.and(a).and(b)
    }

    fn is_dir(&self, ino: u64) -> R<bool> { let s = self.raw_open(ino)?.stat(); Ok(s.dir != 0 && s.flags & F_REPARSE == 0) }
    fn check_empty(&self, ino: u64) -> R<()> {
        let ni = self.raw_open(ino)?;
        set_errno(0);
        if unsafe { ntfs_check_empty_dir(ni.0) } < 0 { Err(last()) } else { Ok(()) }
    }

    pub fn remove(&mut self, dir: Fh, name: &[u8], isdir: bool) -> R<()> {
        self.mutate()?;
        let Some((n, f)) = self.find_in(dir, name)? else {
            let Some((v, true)) = (if isdir { None } else { self.vs_find(dir, name)? }) else { return Err(ENOENT) };
            let ni = self.iopen(v)?;
            set_errno(0);
            let r = if unsafe { ny_data_del(ni.0, self.vs.as_ptr(), self.vs.len() as u32) } != 0 { Err(last()) } else { Ok(()) };
            ni.touch(false);
            return ni.close().and(r);
        };
        if forbidden(f.ino) || f.ino == ROOT { return Err(EPERM) }
        self.evict(f.ino)?;
        // Bağlantı noktaları (junction) Mac tarafında simgesel bağdır, dizin sayılmaz.
        match (isdir, self.is_dir(f.ino)?) {
            (true, false) => return Err(ENOTDIR),
            (false, true) => return Err(EISDIR),
            (true, true) => self.check_empty(f.ino)?,
            _ => {}
        }
        let r = self.unlink_raw(dir.ino, &n, f.ino);
        if r.is_ok() { self.list_kill(dir.ino, f.ino) } else { self.list_drop(dir.ino) }
        self.list_drop(f.ino);
        r
    }

    pub fn rename(&mut self, fdir: Fh, from: &[u8], tdir: Fh, to: &[u8]) -> R<()> {
        self.mutate()?;
        let Some((fu, f)) = self.find_in(fdir, from)? else {
            // Akış, dosyasıyla birlikte zaten taşındı.
            return if vs_base(from).is_some() && vs_base(to).is_some() { Ok(()) } else { Err(ENOENT) };
        };
        if forbidden(f.ino) || f.ino == ROOT { return Err(EPERM) }
        let new = names::for_create(self.vol, to)?;
        let old = self.find_in(tdir, to)?;
        self.evict(f.ino)?;
        if let Some((_, x)) = &old {
            if forbidden(x.ino) { return Err(EPERM) }
            self.evict(x.ino)?;
        }
        let fisdir = self.is_dir(f.ino)?;
        if fisdir && fdir.ino != tdir.ino {
            let mut p = tdir;
            for _ in 0..4096 { // kendi altına taşınamaz
                if p.ino == ROOT { break }
                if p.ino == f.ino { return Err(EINVAL) }
                p = self.parent(p)?;
            }
        }
        let r = self.rename_raw(f.ino, fisdir, fdir.ino, &fu, tdir.ino, &new, old.as_ref());
        self.list_drop(fdir.ino);
        self.list_drop(tdir.ino);
        if let Some((_, x)) = old { self.list_drop(x.ino) }
        r?;
        if self.ghosts.len() >= 32 { self.ghosts.pop_front(); }
        let dot = |n: &[u16]| n[0] == b'.' as u16;
        let change = dot(&fu) != dot(&new);
        self.ghosts.push_back(Ghost { dir: fdir.ino, ino: f.ino, t: Instant::now(), name: fu });
        if change {
            // ".x.tmp" -> "x" ile güvenli kaydeden uygulamaların dosyası gizli kalmasın.
            let ni = self.raw_open(f.ino)?;
            unsafe { if dot(&new) { ny_set_flags(ni.0, F_HIDDEN, 0) } else { ny_set_flags(ni.0, 0, F_HIDDEN) } }
            ni.close()?;
        }
        Ok(())
    }

    fn rename_raw(&mut self, ino: u64, isdir: bool, fd: u64, from: &[u16], td: u64, new: &[u16], old: Option<&(Name, Fh)>) -> R<()> {
        let tmp: Name = format!(".cilingir-{:08x}{:08x}", unsafe { libc::arc4random() }, unsafe { libc::arc4random() }).encode_utf16().collect();
        match old {
            None => {
                self.link_raw(ino, td, new)?;
                self.unlink_raw(fd, from, ino).inspect_err(|_| { let _ = self.unlink_raw(td, new, ino); })
            }
            Some((on, x)) if x.ino == ino => {
                let same = fd == td && unsafe { ny_same_name(self.vol, from.as_ptr(), from.len() as c_int, on.as_ptr(), on.len() as c_int) } != 0;
                // POSIX: aynı dosyanın iki bağı arasında rename hiçbir şey yapmaz.
                if !same || from == new { return Ok(()) }
                // Yalnızca harf büyüklüğü/birleşimi değişiyor: ara ad üzerinden.
                self.link_raw(ino, fd, &tmp)?;
                if let Err(e) = self.unlink_raw(fd, from, ino) { let _ = self.unlink_raw(fd, &tmp, ino); return Err(e) }
                if let Err(e) = self.link_raw(ino, fd, new) {
                    if self.link_raw(ino, fd, from).is_ok() { let _ = self.unlink_raw(fd, &tmp, ino); }
                    return Err(e);
                }
                self.unlink_raw(fd, &tmp, ino)
            }
            Some((on, x)) => {
                match (isdir, self.is_dir(x.ino)?) {
                    (false, true) => return Err(EISDIR),
                    (true, false) => return Err(ENOTDIR),
                    (true, true) => self.check_empty(x.ino)?,
                    _ => {}
                }
                // Hedef önce geçici ada alınır; her adımdan geri dönülebilir.
                self.link_raw(x.ino, td, &tmp)?;
                if let Err(e) = self.unlink_raw(td, on, x.ino) { let _ = self.unlink_raw(td, &tmp, x.ino); return Err(e) }
                let r = self.link_raw(ino, td, new).and_then(|_| {
                    self.unlink_raw(fd, from, ino).inspect_err(|_| { let _ = self.unlink_raw(td, new, ino); })
                });
                if let Err(e) = r {
                    if self.link_raw(x.ino, td, on).is_ok() { let _ = self.unlink_raw(td, &tmp, x.ino); }
                    return Err(e);
                }
                self.unlink_raw(td, &tmp, x.ino)
            }
        }
    }

    pub fn link(&mut self, fh: Fh, dir: Fh, name: &[u8]) -> R<()> {
        self.mutate()?;
        if fh.strm { return Err(EPERM) }
        self.evict(fh.ino)?;
        if self.find_in(dir, name)?.is_some() { return Err(EEXIST) }
        drop(self.iopen(fh)?);
        if self.is_dir(fh.ino)? { return Err(EPERM) }
        let n = names::for_create(self.vol, name)?;
        self.list_drop(dir.ino);
        self.link_raw(fh.ino, dir.ino, &n)
    }
}
