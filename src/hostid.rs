//! The value of this computer for the device marker.
//!
//! A marker (`gleanash_store::Marker`) says "the store at this path ran as this device id". A user
//! folder moved to a new Mac by Migration Assistant carries the marker, the library and the id with
//! it, so two Macs could both write under one id (invariant 1, ARCHITECTURE §4.7). On the Mac the
//! marker also holds a hash of this machine's `IOPlatformUUID` and the library id; the store replaces
//! its id when the value read now differs, or cannot be read. Windows keeps no such value
//! (`store_options().host` is `None` there: nothing written, nothing checked).
//!
//! Not covered, as on Windows: a Time Machine restore of the whole user folder onto the same Mac
//! (same UUID, marker and store both old; the hello check, §4.7 rule 2, catches it later).

use sha2::{Digest, Sha256};

/// The value kept in the marker: SHA-256 of a fixed label, the machine's UUID and the library id
/// (so the raw UUID is not written, and two libraries differ), 128 bits in hex.
pub fn host_value(machine_uuid: &str, lib_id: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"gleanash device marker host v1\n");
    h.update(machine_uuid.as_bytes());
    h.update(b"\n");
    h.update(lib_id.as_bytes());
    h.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// The options every store of the app is opened with: the defaults, plus this platform's computer value.
pub fn store_options() -> gleanash_store::Options {
    gleanash_store::Options { host: platform_host(), ..Default::default() }
}

#[cfg(target_os = "macos")]
fn platform_host() -> Option<gleanash_store::HostValue> {
    Some(std::sync::Arc::new(|lib: &str| platform_uuid().map(|u| host_value(&u, lib))))
}

#[cfg(not(target_os = "macos"))]
fn platform_host() -> Option<gleanash_store::HostValue> {
    None
}

/// `IOPlatformUUID` of `IOPlatformExpertDevice` (the hardware UUID System Information shows). Read
/// through IOKit, which a sandboxed app may do (`gethostuuid` it may not). `None`: not readable.
#[cfg(target_os = "macos")]
pub fn platform_uuid() -> Option<String> {
    use core_foundation::base::{kCFAllocatorDefault, CFTypeRef, TCFType};
    use core_foundation::string::{CFString, CFStringRef};
    use std::ffi::{c_char, c_void};

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
        fn IORegistryEntryCreateCFProperty(entry: u32, key: CFStringRef, allocator: *const c_void, options: u32) -> CFTypeRef;
        fn IOObjectRelease(object: u32) -> i32;
    }

    static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(u) = CACHE.get() {
        return Some(u.clone());
    }
    // SAFETY: plain IOKit calls. `IOServiceGetMatchingService` consumes the matching dictionary; the
    // service is released after the property is read; the property follows the create rule.
    let uuid = unsafe {
        let matching = IOServiceMatching(c"IOPlatformExpertDevice".as_ptr());
        if matching.is_null() {
            return None;
        }
        let service = IOServiceGetMatchingService(0, matching); // 0: the default main port
        if service == 0 {
            return None;
        }
        let key = CFString::new("IOPlatformUUID");
        let v = IORegistryEntryCreateCFProperty(service, key.as_concrete_TypeRef(), kCFAllocatorDefault as *const c_void, 0);
        IOObjectRelease(service);
        if v.is_null() {
            return None;
        }
        let any = core_foundation::base::CFType::wrap_under_create_rule(v);
        any.downcast_into::<CFString>()?.to_string()
    };
    let uuid = uuid.trim().to_string();
    if uuid.is_empty() {
        return None;
    }
    Some(CACHE.get_or_init(|| uuid).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_depends_on_machine_and_library() {
        let a = host_value("UUID-A", "lib1");
        assert_eq!(a.len(), 32);
        assert_eq!(a, host_value("UUID-A", "lib1"));
        assert_ne!(a, host_value("UUID-B", "lib1"));
        assert_ne!(a, host_value("UUID-A", "lib2"));
        assert!(!a.contains("UUID"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_has_a_hardware_uuid() {
        let u = platform_uuid().expect("IOPlatformUUID");
        assert_eq!(u.len(), 36, "{u}");
        assert_eq!(platform_uuid().as_deref(), Some(u.as_str()));
    }
}
