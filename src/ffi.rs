//! libntfs-3g ve csrc/shim.c bildirimleri.
#![allow(non_camel_case_types)]
use libc::{c_char, c_int, c_ulong, c_void};

#[repr(C)] pub struct Vol { _p: [u8; 0] }
#[repr(C)] pub struct Inode { _p: [u8; 0] }
#[repr(C)] pub struct Attr { _p: [u8; 0] }

#[repr(C)]
pub struct Device {
    pub ops: *const DeviceOps,
    pub state: c_ulong,
    pub name: *mut c_char,
    pub private: *mut c_void,
    pub heads: c_int,
    pub spt: c_int,
}
pub type Dev = *mut Device;
#[repr(C)]
pub struct DeviceOps {
    pub open: extern "C" fn(Dev, c_int) -> c_int,
    pub close: extern "C" fn(Dev) -> c_int,
    pub seek: extern "C" fn(Dev, i64, c_int) -> i64,
    pub read: extern "C" fn(Dev, *mut c_void, i64) -> i64,
    pub write: extern "C" fn(Dev, *const c_void, i64) -> i64,
    pub pread: extern "C" fn(Dev, *mut c_void, i64, i64) -> i64,
    pub pwrite: extern "C" fn(Dev, *const c_void, i64, i64) -> i64,
    pub sync: extern "C" fn(Dev) -> c_int,
    pub stat: extern "C" fn(Dev, *mut libc::stat) -> c_int,
    pub ioctl: extern "C" fn(Dev, c_ulong, *mut c_void) -> c_int,
}

#[repr(C)] #[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Time { pub sec: i64, pub nsec: i64 }
#[repr(C)] #[derive(Default)]
pub struct Statfs { pub total: u64, pub free: u64, pub files: u64, pub ffree: u64 }
#[repr(C)] #[derive(Default, Clone, Copy)]
pub struct InoStat {
    pub ino: u64, pub size: u64, pub alloc: u64,
    pub at: Time, pub mt: Time, pub ct: Time,
    pub seq: u32, pub links: u32, pub flags: u32,
    pub dir: c_int, pub extent: c_int,
}
#[repr(C)] #[derive(Default, Clone, Copy)]
pub struct AttrStat { pub size: i64, pub init: i64, pub alloc: i64, pub compressed: c_int }

pub type Filldir = extern "C" fn(*mut c_void, *const u16, c_int, c_int, i64, u64, u32) -> c_int;

unsafe extern "C" {
    pub fn ny_mount(dev: *const c_char, ro: c_int, recover: c_int) -> *mut Vol;
    pub fn ny_prepare(v: *mut Vol) -> c_int;
    pub fn ny_case(v: *mut Vol, sensitive: c_int);
    pub fn ny_ro(v: *mut Vol) -> c_int;
    pub fn ny_label(v: *mut Vol) -> *const c_char;
    pub fn ny_dev(v: *mut Vol) -> Dev;
    pub fn ny_dirty(v: *mut Vol) -> c_int;
    pub fn ny_set_dirty(v: *mut Vol, on: c_int) -> c_int;
    pub fn ny_sync_meta(v: *mut Vol) -> c_int;
    pub fn ny_statfs(v: *mut Vol, s: *mut Statfs);
    pub fn ny_same_name(v: *mut Vol, a: *const u16, al: c_int, b: *const u16, bl: c_int) -> c_int;
    pub fn ny_forbidden(v: *mut Vol, a: *const u16, n: c_int) -> c_int;
    pub fn ny_istat(i: *mut Inode, o: *mut InoStat);
    pub fn ny_set_flags(i: *mut Inode, set: u32, clear: u32);
    pub fn ny_set_times(i: *mut Inode, a: *const Time, m: *const Time);
    pub fn ny_touch(i: *mut Inode, data: c_int);
    pub fn ny_mark(i: *mut Inode);
    pub fn ny_data(i: *mut Inode, name: *const u16, n: u32) -> *mut Attr;
    pub fn ny_data_add(i: *mut Inode, name: *const u16, n: u8) -> c_int;
    pub fn ny_data_del(i: *mut Inode, name: *const u16, n: u32) -> c_int;
    pub fn ny_data_has(i: *mut Inode, name: *const u16, n: u32) -> c_int;
    pub fn ny_astat(a: *mut Attr, o: *mut AttrStat);
    pub fn ny_create(d: *mut Inode, n: *const u16, l: u8, dir: c_int) -> *mut Inode;
    pub fn ny_symlink(d: *mut Inode, n: *const u16, l: u8, t: *const u16, tl: c_int) -> *mut Inode;

    pub fn ntfs_umount(v: *mut Vol, force: c_int) -> c_int;
    pub fn ntfs_inode_open(v: *mut Vol, mref: u64) -> *mut Inode;
    pub fn ntfs_inode_close(i: *mut Inode) -> c_int;
    pub fn ntfs_inode_real_close(i: *mut Inode) -> c_int;
    pub fn ntfs_inode_close_in_dir(i: *mut Inode, d: *mut Inode) -> c_int;
    pub fn ntfs_inode_sync(i: *mut Inode) -> c_int;
    pub fn ntfs_inode_lookup_by_name(d: *mut Inode, n: *const u16, l: c_int) -> u64;
    pub fn ntfs_dir_parent_inode(i: *mut Inode) -> *mut Inode;
    pub fn ntfs_check_empty_dir(i: *mut Inode) -> c_int;
    pub fn ntfs_delete(v: *mut Vol, path: *const c_char, i: *mut Inode, d: *mut Inode, n: *const u16, l: u8) -> c_int;
    pub fn ntfs_link(i: *mut Inode, d: *mut Inode, n: *const u16, l: u8) -> c_int;
    pub fn ntfs_readdir(d: *mut Inode, pos: *mut i64, arg: *mut c_void, f: Filldir) -> c_int;
    pub fn ntfs_make_symlink(i: *mut Inode, mnt: *const c_char) -> *mut c_char;
    pub fn ntfs_attr_close(a: *mut Attr);
    pub fn ntfs_attr_pclose(a: *mut Attr) -> c_int;
    pub fn ntfs_attr_pread(a: *mut Attr, pos: i64, n: i64, b: *mut c_void) -> i64;
    pub fn ntfs_attr_pwrite(a: *mut Attr, pos: i64, n: i64, b: *const c_void) -> i64;
    pub fn ntfs_attr_truncate(a: *mut Attr, size: i64) -> c_int;
    pub fn mkntfs_main(argc: c_int, argv: *const *const c_char) -> c_int;
}

pub fn errno() -> i32 { unsafe { *libc::__error() } }
pub fn set_errno(e: i32) { unsafe { *libc::__error() = e } }
/// Son C çağrısının hatası; kütüphane errno bırakmadıysa EIO.
pub fn last() -> i32 { match errno() { 0 => libc::EIO, e => e } }
