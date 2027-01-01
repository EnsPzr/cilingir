//! ntfs-3g'nin unix_io.c'sinin yerine geçen macOS aygıt katmanı.
//!
//! /dev/rdiskN yalnızca sektör hizalı erişim kabul eder ama /dev/diskN'den kat kat
//! hızlıdır. Bu katman hizalamayı üstlenir, küçük (metadata) erişimleri geri-yazmalı
//! önbellekte birleştirir; büyük veri doğrudan aygıta gider. Tek iş parçacığı.
use crate::ffi::*;
use libc::{c_int, c_ulong, c_void};
use std::collections::HashMap;
use std::ffi::CStr;

const LINE: i64 = 32 * 1024;
const NLINES: usize = 2048; // 64 MB
const BULK: i64 = 64 * 1024;
const MAX_DIRTY: usize = 512; // 16 MB
const MAXIO: usize = 1024 * 1024;
const NIL: usize = usize::MAX;

const ND_OPEN: c_ulong = 1 << 0;
const ND_RDONLY: c_ulong = 1 << 1;
const ND_DIRTY: c_ulong = 1 << 2;
const ND_BLOCK: c_ulong = 1 << 3;

const DKIOCGETBLOCKSIZE: c_ulong = 0x4004_6418;
const DKIOCGETBLOCKCOUNT: c_ulong = 0x4008_6419;
const DKIOCSYNCHRONIZECACHE: c_ulong = 0x2000_6416;

type R<T> = Result<T, i32>;

/// Sayfa hizalı ham bellek; karakter aygıtları hizalı tamponla daha hızlıdır.
struct Aligned { p: *mut u8, n: usize }
impl Aligned {
    fn new(n: usize) -> Self {
        let l = std::alloc::Layout::from_size_align(n, 16384).unwrap();
        let p = unsafe { std::alloc::alloc_zeroed(l) };
        if p.is_null() { std::alloc::handle_alloc_error(l) }
        Aligned { p, n }
    }
    fn s(&mut self) -> &mut [u8] { unsafe { std::slice::from_raw_parts_mut(self.p, self.n) } }
}
impl Drop for Aligned {
    fn drop(&mut self) { unsafe { std::alloc::dealloc(self.p, std::alloc::Layout::from_size_align(self.n, 16384).unwrap()) } }
}

#[derive(Clone, Copy)]
struct Line { no: i64, valid: u64, dirty: u64, prev: usize, next: usize }

pub struct Mio {
    fd: c_int,
    err: i32,
    unit: i64,
    size: i64,
    pos: i64,
    lines: Vec<Line>,
    map: HashMap<i64, usize>,
    head: usize,
    tail: usize,
    mem: Aligned,
    bounce: Aligned,
    tmp: Aligned,
    ndirty: usize,
}

/// [a,b) bitleri
fn bits(a: i64, b: i64) -> u64 {
    let hi = if b >= 64 { !0 } else { (1u64 << b) - 1 };
    hi & !((1u64 << a) - 1)
}

impl Mio {
    fn new(fd: c_int, unit: i64, size: i64) -> Self {
        let lines = (0..NLINES).map(|i| Line {
            no: -1, valid: 0, dirty: 0,
            prev: if i == 0 { NIL } else { i - 1 },
            next: if i + 1 == NLINES { NIL } else { i + 1 },
        }).collect();
        Mio { fd, err: 0, unit, size, pos: 0, lines, map: HashMap::new(), head: 0, tail: NLINES - 1,
              mem: Aligned::new(NLINES * LINE as usize), bounce: Aligned::new(MAXIO), tmp: Aligned::new(LINE as usize), ndirty: 0 }
    }

    fn raw_read(&self, mut buf: &mut [u8], mut off: i64) -> R<()> {
        while !buf.is_empty() {
            let r = unsafe { libc::pread(self.fd, buf.as_mut_ptr().cast(), buf.len().min(MAXIO), off) };
            if r < 0 && errno() == libc::EINTR { continue }
            if r <= 0 { return Err(if r == 0 { libc::EIO } else { errno() }) }
            buf = &mut buf[r as usize..];
            off += r as i64;
        }
        Ok(())
    }

    fn raw_write(&mut self, mut buf: &[u8], mut off: i64) -> R<()> {
        while !buf.is_empty() {
            let r = unsafe { libc::pwrite(self.fd, buf.as_ptr().cast(), buf.len().min(MAXIO), off) };
            if r < 0 && errno() == libc::EINTR { continue }
            if r <= 0 {
                let e = if r == 0 { libc::EIO } else { errno() };
                // Yazma hatası kalıcıdır: kısmen yazılmış birimin üstüne devam edilmez.
                if self.err == 0 { self.err = e }
                return Err(e);
            }
            buf = &buf[r as usize..];
            off += r as i64;
        }
        Ok(())
    }

    fn write_bounce(&mut self, len: usize, off: i64) -> R<()> {
        let b = unsafe { std::slice::from_raw_parts(self.bounce.p, len) };
        self.raw_write(b, off)
    }

    fn data(&mut self, i: usize) -> &mut [u8] {
        let o = i * LINE as usize;
        &mut self.mem.s()[o..o + LINE as usize]
    }

    fn to_front(&mut self, i: usize) {
        if self.head == i { return }
        let Line { prev, next, .. } = self.lines[i];
        self.lines[prev].next = next;
        if next == NIL { self.tail = prev } else { self.lines[next].prev = prev }
        self.lines[i].prev = NIL;
        self.lines[i].next = self.head;
        let h = self.head;
        self.lines[h].prev = i;
        self.head = i;
    }

    /// lo..=hi satırlarındaki kirli birimleri bitişikleri birleştirerek yazar.
    fn flush_range(&mut self, lo: i64, hi: i64) -> R<()> {
        if self.ndirty == 0 { return Ok(()) }
        let mut v: Vec<usize> = if hi - lo < 64 {
            (lo..=hi).filter_map(|n| self.map.get(&n).copied()).collect()
        } else {
            (0..NLINES).filter(|&i| (lo..=hi).contains(&self.lines[i].no)).collect()
        };
        v.retain(|&i| self.lines[i].dirty != 0);
        v.sort_by_key(|&i| self.lines[i].no);
        let (unit, upl) = (self.unit, LINE / self.unit);
        let (mut start, mut len) = (0i64, 0usize);
        let mut res = Ok(());
        for &i in &v {
            let Line { no, dirty, .. } = self.lines[i];
            let mut u = 0;
            while u < upl {
                if dirty >> u & 1 == 0 { u += 1; continue }
                let mut e = u;
                while e < upl && dirty >> e & 1 == 1 { e += 1 }
                let (off, n) = (no * LINE + u * unit, ((e - u) * unit) as usize);
                if len > 0 && (start + len as i64 != off || len + n > MAXIO) {
                    if let Err(x) = self.write_bounce(len, start) { res = Err(x) }
                    len = 0;
                }
                if len == 0 { start = off }
                let src = i * LINE as usize + (u * unit) as usize;
                unsafe { std::ptr::copy_nonoverlapping(self.mem.p.add(src), self.bounce.s()[len..len + n].as_mut_ptr(), n) };
                len += n;
                u = e;
            }
        }
        if len > 0 && let Err(x) = self.write_bounce(len, start) { res = Err(x) }
        if res.is_ok() {
            for i in v { self.lines[i].dirty = 0; self.ndirty -= 1 }
        }
        res
    }

    pub fn flush(&mut self) -> R<()> {
        self.flush_range(0, i64::MAX)?;
        if self.err != 0 { Err(self.err) } else { Ok(()) }
    }

    fn line(&mut self, no: i64) -> R<usize> {
        if let Some(&i) = self.map.get(&no) { self.to_front(i); return Ok(i) }
        let i = self.tail;
        if self.lines[i].dirty != 0 { self.flush_range(0, i64::MAX)? }
        if self.lines[i].no >= 0 { self.map.remove(&self.lines[i].no); }
        self.lines[i].no = no;
        self.lines[i].valid = 0;
        self.map.insert(no, i);
        self.to_front(i);
        Ok(i)
    }

    /// [a,b) birimlerini geçerli kılar; zaten geçerli (belki kirli) olanlara dokunmaz.
    fn fill(&mut self, i: usize, a: i64, b: i64, whole: bool) -> R<()> {
        let need = bits(a, b) & !self.lines[i].valid;
        if need == 0 { return Ok(()) }
        let base = self.lines[i].no * LINE;
        let upl = (LINE / self.unit).min((self.size - base) / self.unit);
        if b > upl { return Err(libc::EIO) }
        if whole && self.fill_exact(i, base, 0, upl).is_ok() { return Ok(()) }
        // Bozuk sektör komşuları etkilemesin: yalnızca istenen kısmı dene.
        self.fill_exact(i, base, need.trailing_zeros() as i64, 64 - need.leading_zeros() as i64)
    }

    fn fill_exact(&mut self, i: usize, base: i64, a: i64, b: i64) -> R<()> {
        let (unit, n) = (self.unit, ((b - a) * self.unit) as usize);
        let t = unsafe { std::slice::from_raw_parts_mut(self.tmp.p, n) };
        self.raw_read(t, base + a * unit)?;
        let valid = self.lines[i].valid;
        for u in (a..b).filter(|u| valid >> u & 1 == 0) {
            let (d, s) = ((u * unit) as usize, ((u - a) * unit) as usize);
            self.data(i)[d..d + unit as usize].copy_from_slice(&t[s..s + unit as usize]);
        }
        self.lines[i].valid |= bits(a, b);
        Ok(())
    }

    fn cached_read(&mut self, buf: &mut [u8], off: i64) -> R<()> {
        let mut done = 0;
        while done < buf.len() {
            let o = off + done as i64;
            let at = o % LINE;
            let c = (LINE - at).min((buf.len() - done) as i64);
            let i = self.line(o / LINE)?;
            self.fill(i, at / self.unit, (at + c + self.unit - 1) / self.unit, true)?;
            buf[done..done + c as usize].copy_from_slice(&self.data(i)[at as usize..(at + c) as usize]);
            done += c as usize;
        }
        Ok(())
    }

    fn cached_write(&mut self, buf: &[u8], off: i64) -> R<()> {
        let (mut done, unit) = (0, self.unit);
        while done < buf.len() {
            let o = off + done as i64;
            let at = o % LINE;
            let c = (LINE - at).min((buf.len() - done) as i64);
            let i = self.line(o / LINE)?;
            let (a, b) = (at / unit, (at + c + unit - 1) / unit);
            if at % unit != 0 { self.fill(i, a, a + 1, false)? }
            if (at + c) % unit != 0 { self.fill(i, b - 1, b, false)? }
            self.data(i)[at as usize..(at + c) as usize].copy_from_slice(&buf[done..done + c as usize]);
            let l = &mut self.lines[i];
            if l.dirty == 0 { self.ndirty += 1 }
            l.valid |= bits(a, b);
            l.dirty |= bits(a, b);
            done += c as usize;
        }
        if self.ndirty > MAX_DIRTY { self.flush_range(0, i64::MAX)? }
        Ok(())
    }

    /// Doğrudan yazılan aralığın önbellekteki kopyalarını günceller.
    fn refresh(&mut self, buf: &[u8], off: i64) {
        let mut done = 0;
        while done < buf.len() {
            let o = off + done as i64;
            let at = o % LINE;
            let c = (LINE - at).min((buf.len() - done) as i64);
            if let Some(&i) = self.map.get(&(o / LINE)) {
                let m = bits(at / self.unit, (at + c) / self.unit);
                self.data(i)[at as usize..(at + c) as usize].copy_from_slice(&buf[done..done + c as usize]);
                let l = &mut self.lines[i];
                l.valid |= m;
                if l.dirty != 0 {
                    l.dirty &= !m;
                    if l.dirty == 0 { self.ndirty -= 1 }
                }
            }
            done += c as usize;
        }
    }

    /// Hizasız baş, hizalı orta ve hizasız son olarak böler.
    fn split(&self, n: i64, off: i64) -> (usize, usize) {
        let head = (self.unit - off % self.unit) % self.unit;
        (head as usize, (head + (n - head) / self.unit * self.unit) as usize)
    }

    fn pread(&mut self, buf: &mut [u8], off: i64) -> R<usize> {
        if off < 0 { return Err(libc::EINVAL) }
        if off >= self.size { return Ok(0) }
        let n = (buf.len() as i64).min(self.size - off);
        let buf = &mut buf[..n as usize];
        if n < BULK { self.cached_read(buf, off)?; return Ok(n as usize) }
        let (h, t) = self.split(n, off);
        self.cached_read(&mut buf[..h], off)?;
        self.flush_range((off + h as i64) / LINE, (off + t as i64 - 1) / LINE)?;
        self.raw_read(&mut buf[h..t], off + h as i64)?;
        self.cached_read(&mut buf[t..], off + t as i64)?;
        Ok(n as usize)
    }

    fn pwrite(&mut self, buf: &[u8], off: i64) -> R<usize> {
        if self.err != 0 { return Err(self.err) }
        if off < 0 { return Err(libc::EINVAL) }
        if off >= self.size { return Err(libc::ENOSPC) }
        let n = (buf.len() as i64).min(self.size - off);
        let buf = &buf[..n as usize];
        if n < BULK { self.cached_write(buf, off)?; return Ok(n as usize) }
        let (h, t) = self.split(n, off);
        self.cached_write(&buf[..h], off)?;
        self.raw_write(&buf[h..t], off + h as i64)?;
        self.refresh(&buf[h..t], off + h as i64);
        self.cached_write(&buf[t..], off + t as i64)?;
        Ok(n as usize)
    }

    /// Sürücünün kendi yazma önbelleğini boşaltır.
    pub fn hwsync(&self) -> R<()> {
        unsafe {
            if libc::ioctl(self.fd, DKIOCSYNCHRONIZECACHE) == 0 || libc::fcntl(self.fd, libc::F_FULLFSYNC) == 0 || libc::fsync(self.fd) == 0 {
                return Ok(());
            }
        }
        // Bazı USB köprüleri bu komutu tanımaz; bu bir veri hatası değildir.
        match errno() { libc::ENOTTY | libc::ENOTSUP | libc::EINVAL => Ok(()), e => Err(e) }
    }
    pub fn is_dirty(&self) -> bool { self.ndirty != 0 }
    pub fn error(&self) -> i32 { self.err }
}
impl Drop for Mio { fn drop(&mut self) { unsafe { libc::close(self.fd); } } }

/// Aygıt açıkken geçerlidir; köprü tek iş parçacıklı olduğundan takma ad oluşmaz.
pub fn of<'a>(d: Dev) -> &'a mut Mio { unsafe { &mut *(*d).private.cast::<Mio>() } }

fn state(d: Dev) -> &'static mut c_ulong { unsafe { &mut (*d).state } }
fn ret(r: R<()>) -> c_int { match r { Ok(()) => 0, Err(e) => { set_errno(e); -1 } } }
fn ret64(r: R<usize>) -> i64 { match r { Ok(n) => n as i64, Err(e) => { set_errno(e); -1 } } }

fn open_dev(d: Dev, flags: c_int) -> R<()> {
    if *state(d) & ND_OPEN != 0 { return Err(libc::EBUSY) }
    let name = unsafe { CStr::from_ptr((*d).name) };
    let rw = flags & libc::O_ACCMODE != libc::O_RDONLY;
    // Yetkili servis aygıtı açıp tanıtıcıyı /dev/fd/N olarak verir.
    let fd = match name.to_str().ok().and_then(|s| s.strip_prefix("/dev/fd/")).and_then(|s| s.parse().ok()) {
        Some(n) => unsafe { libc::dup(n) },
        None => unsafe { libc::open(name.as_ptr(), flags & !libc::O_EXCL) },
    };
    if fd < 0 { return Err(match errno() { libc::EACCES if rw => libc::EROFS, e => e }) }
    let (mut unit, size);
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        let close = |e: i32| { libc::close(fd); Err(e) };
        if libc::fstat(fd, &mut st) != 0 { return close(errno()) }
        unit = 512i64;
        let t = st.st_mode & libc::S_IFMT;
        if t == libc::S_IFBLK || t == libc::S_IFCHR {
            let (mut bs, mut bc) = (0u32, 0u64);
            if libc::ioctl(fd, DKIOCGETBLOCKSIZE, &mut bs) != 0 || libc::ioctl(fd, DKIOCGETBLOCKCOUNT, &mut bc) != 0 { return close(errno()) }
            if !(512..=LINE as u32).contains(&bs) || !bs.is_power_of_two() { return close(libc::EINVAL) }
            unit = bs as i64;
            size = bs as i64 * bc as i64;
            *state(d) |= ND_BLOCK;
        } else { size = st.st_size / 512 * 512 }
    }
    if !rw { *state(d) |= ND_RDONLY }
    unsafe { (*d).private = Box::into_raw(Box::new(Mio::new(fd, unit, size))).cast() };
    *state(d) |= ND_OPEN;
    Ok(())
}
extern "C" fn open(d: Dev, flags: c_int) -> c_int { ret(open_dev(d, flags)) }

fn sync_dev(d: Dev) -> R<()> {
    if *state(d) & ND_RDONLY != 0 { return Ok(()) }
    of(d).flush()?;
    of(d).hwsync()?;
    *state(d) &= !ND_DIRTY;
    Ok(())
}
extern "C" fn sync(d: Dev) -> c_int { ret(sync_dev(d)) }
extern "C" fn close(d: Dev) -> c_int {
    if *state(d) & ND_OPEN == 0 { return ret(Err(libc::EBADF)) }
    let r = if *state(d) & ND_DIRTY != 0 { sync_dev(d) } else { Ok(()) };
    unsafe { drop(Box::from_raw((*d).private.cast::<Mio>())); (*d).private = std::ptr::null_mut() };
    *state(d) &= !ND_OPEN;
    ret(r)
}
extern "C" fn pread(d: Dev, b: *mut c_void, n: i64, off: i64) -> i64 {
    if n <= 0 { return if n == 0 { 0 } else { ret64(Err(libc::EINVAL)) } }
    ret64(of(d).pread(unsafe { std::slice::from_raw_parts_mut(b.cast(), n as usize) }, off))
}
extern "C" fn pwrite(d: Dev, b: *const c_void, n: i64, off: i64) -> i64 {
    if *state(d) & ND_RDONLY != 0 { return ret64(Err(libc::EROFS)) }
    if n <= 0 { return if n == 0 { 0 } else { ret64(Err(libc::EINVAL)) } }
    *state(d) |= ND_DIRTY;
    ret64(of(d).pwrite(unsafe { std::slice::from_raw_parts(b.cast(), n as usize) }, off))
}
extern "C" fn seek(d: Dev, off: i64, whence: c_int) -> i64 {
    let m = of(d);
    let p = off + match whence { libc::SEEK_SET => 0, libc::SEEK_CUR => m.pos, _ => m.size };
    if p < 0 { return ret64(Err(libc::EINVAL)) }
    m.pos = p;
    p
}
extern "C" fn read(d: Dev, b: *mut c_void, n: i64) -> i64 {
    let r = pread(d, b, n, of(d).pos);
    if r > 0 { of(d).pos += r }
    r
}
extern "C" fn write(d: Dev, b: *const c_void, n: i64) -> i64 {
    let r = pwrite(d, b, n, of(d).pos);
    if r > 0 { of(d).pos += r }
    r
}
extern "C" fn stat(d: Dev, st: *mut libc::stat) -> c_int {
    unsafe {
        let r = libc::fstat(of(d).fd, st);
        // ntfs-3g araçları Linux'taki gibi blok aygıtı bekler.
        if r == 0 && (*st).st_mode & libc::S_IFMT == libc::S_IFCHR { (*st).st_mode = (*st).st_mode & !libc::S_IFMT | libc::S_IFBLK }
        r
    }
}
extern "C" fn ioctl(d: Dev, rq: c_ulong, arg: *mut c_void) -> c_int { unsafe { libc::ioctl(of(d).fd, rq, arg) } }

#[unsafe(no_mangle)]
pub static ntfs_device_unix_io_ops: DeviceOps = DeviceOps { open, close, seek, read, write, pread, pwrite, sync, stat, ioctl };
