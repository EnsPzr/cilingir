//! DiskArbitration bağlayıcısı: disk takma/çıkarma olayları ve bağlama onayı.
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::runloop::{CFRunLoop, CFRunLoopRef, kCFRunLoopDefaultMode};
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use std::ffi::c_void;
use std::ptr::null;

type DiskRef = *const c_void;
type SessionRef = *const c_void;
type DiskCb = extern "C" fn(DiskRef, *mut c_void);
type ChangeCb = extern "C" fn(DiskRef, CFTypeRef, *mut c_void);
type ApprovalCb = extern "C" fn(DiskRef, *mut c_void) -> *const c_void;

#[link(name = "DiskArbitration", kind = "framework")]
unsafe extern "C" {
    fn DASessionCreate(a: CFTypeRef) -> SessionRef;
    fn DASessionScheduleWithRunLoop(s: SessionRef, l: CFRunLoopRef, mode: CFStringRef);
    fn DARegisterDiskAppearedCallback(s: SessionRef, m: CFTypeRef, cb: DiskCb, c: *mut c_void);
    fn DARegisterDiskDisappearedCallback(s: SessionRef, m: CFTypeRef, cb: DiskCb, c: *mut c_void);
    fn DARegisterDiskDescriptionChangedCallback(s: SessionRef, m: CFTypeRef, w: CFTypeRef, cb: ChangeCb, c: *mut c_void);
    fn DARegisterDiskMountApprovalCallback(s: SessionRef, m: CFTypeRef, cb: ApprovalCb, c: *mut c_void);
    fn DADiskCopyDescription(d: DiskRef) -> CFDictionaryRef;
    fn DADissenterCreate(a: CFTypeRef, status: i32, s: CFStringRef) -> *const c_void;
}

#[derive(Clone, Debug, Default)]
pub struct Media {
    pub bsd: String, pub kind: String, pub name: String, pub model: String, pub protocol: String,
    pub size: u64, pub whole: bool, pub internal: bool, pub writable: bool, pub path: Option<String>,
}

fn describe(d: DiskRef) -> Option<Media> {
    let r = unsafe { DADiskCopyDescription(d) };
    if r.is_null() { return None }
    let d: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_create_rule(r) };
    let get = |k: &'static str| d.find(CFString::from_static_string(k)).map(|v| v.clone());
    let s = |k| get(k).and_then(|v| v.downcast::<CFString>()).map(|v| v.to_string()).unwrap_or_default();
    let b = |k| get(k).and_then(|v| v.downcast::<CFBoolean>()).is_some_and(bool::from);
    Some(Media {
        bsd: s("DAMediaBSDName"), kind: s("DAVolumeKind"), name: s("DAVolumeName"),
        model: s("DADeviceModel").trim().into(), protocol: s("DADeviceProtocol"),
        size: get("DAMediaSize").and_then(|v| v.downcast::<CFNumber>()).and_then(|n| n.to_i64()).unwrap_or(0) as u64,
        whole: b("DAMediaWhole"), internal: b("DADeviceInternal"), writable: b("DAMediaWritable"),
        path: get("DAVolumePath").and_then(|v| v.downcast::<CFURL>()).and_then(|u| u.to_path()).map(|p| p.to_string_lossy().into_owned()),
    }).filter(|m| !m.bsd.is_empty())
}
pub trait Handler: Sync {
    fn seen(&self, m: Media);
    fn gone(&self, bsd: &str);
    /// macOS'in kendi sürücüsü bu diski bağlayabilir mi?
    fn allow_native(&self, m: &Media) -> bool;
}
static HANDLER: std::sync::OnceLock<&'static dyn Handler> = std::sync::OnceLock::new();
fn h() -> &'static dyn Handler { *HANDLER.get().unwrap() }

extern "C" fn appeared(d: DiskRef, _: *mut c_void) { if let Some(m) = describe(d) { h().seen(m) } }
extern "C" fn changed(d: DiskRef, _: CFTypeRef, _: *mut c_void) { if let Some(m) = describe(d) { h().seen(m) } }
extern "C" fn disappeared(d: DiskRef, _: *mut c_void) { if let Some(m) = describe(d) { h().gone(&m.bsd) } }
extern "C" fn approve(d: DiskRef, _: *mut c_void) -> *const c_void {
    match describe(d) {
        Some(m) if !h().allow_native(&m) => {
            const NOT_PERMITTED: i32 = 0xF8DA_0008u32 as i32;
            let why = CFString::new("Çilingir bu diski yönetiyor");
            unsafe { DADissenterCreate(null(), NOT_PERMITTED, why.as_concrete_TypeRef()) }
        }
        _ => null(),
    }
}

/// Olayları dinler; dönmez.
pub fn run(handler: &'static dyn Handler) -> ! {
    let _ = HANDLER.set(handler);
    unsafe {
        let s = DASessionCreate(null());
        assert!(!s.is_null(), "DiskArbitration oturumu açılamadı");
        let n = std::ptr::null_mut();
        DARegisterDiskMountApprovalCallback(s, null(), approve, n);
        DARegisterDiskAppearedCallback(s, null(), appeared, n);
        DARegisterDiskDisappearedCallback(s, null(), disappeared, n);
        DARegisterDiskDescriptionChangedCallback(s, null(), null(), changed, n);
        DASessionScheduleWithRunLoop(s, CFRunLoop::get_current().as_concrete_TypeRef(), kCFRunLoopDefaultMode);
    }
    loop { CFRunLoop::run_current() }
}
