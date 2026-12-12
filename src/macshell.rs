//! macOS: Finder and the default app through `NSWorkspace`.
//!
//! No `open` child process: a sandboxed app may not start it. Both calls are documented as callable from
//! any thread (they hand the request to Launch Services / Finder and return).

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSNumber, NSString, NSURLIsExcludedFromBackupKey, NSURL};
use std::path::Path;

/// The URL for `target`: an `http(s)` address is read as one, anything else as a file path.
fn url_of(target: &str) -> Option<objc2::rc::Retained<NSURL>> {
    if target.is_empty() || target.contains('\0') {
        return None;
    }
    let low = target.get(..8).unwrap_or(target).to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        NSURL::URLWithString(&NSString::from_str(target))
    } else {
        Some(NSURL::fileURLWithPath(&NSString::from_str(target)))
    }
}

/// Open a file or web address with the default app (`NSWorkspace.open(_:)`). `false`: not a usable target,
/// or Launch Services refused it.
pub fn open(target: &str) -> bool {
    let Some(url) = url_of(target) else { return false };
    NSWorkspace::sharedWorkspace().openURL(&url)
}

/// Finder window with `path` selected (`activateFileViewerSelectingURLs`). A path that does not exist
/// opens its nearest existing parent instead, as Finder cannot select it.
pub fn reveal(path: &Path) -> bool {
    let mut p = path.to_path_buf();
    while !p.exists() {
        match p.parent() {
            Some(q) if !q.as_os_str().is_empty() => p = q.to_path_buf(),
            _ => return false,
        }
    }
    let Some(url) = url_of(&p.to_string_lossy()) else { return false };
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    true
}

/// Leave `path` (a folder: everything below goes with it) out of Time Machine backups and its local snapshots:
/// `NSURLIsExcludedFromBackupKey`, which sets the sticky `com.apple.metadata:com_apple_backup_excludeItem` attribute. It
/// follows the file, needs no entitlement and works in the sandbox. `false`: the file system refused (no extended attributes).
pub fn exclude_from_backup(path: &Path) -> bool {
    let Some(url) = url_of(&path.to_string_lossy()) else { return false };
    let yes = NSNumber::numberWithBool(true);
    // SAFETY: the key's value is an NSNumber (a boolean), as the key documents.
    unsafe { url.setResourceValue_forKey_error(Some(yes.as_ref()), NSURLIsExcludedFromBackupKey) }.is_ok()
}

/// The `UF_HIDDEN` bit of `st_flags` (`chflags hidden`, set by Finder for hidden items).
pub fn is_uf_hidden(st_flags: u32) -> bool {
    st_flags & libc::UF_HIDDEN != 0
}

/// Mark `path` as downloaded from the internet: the `com.apple.quarantine` extended attribute
/// (`flags;seconds-hex;application;`), Gatekeeper's counterpart of the Windows Mark of the Web. A file system
/// without extended attributes (FAT, some shares) cannot hold it: `Err`, and the file stays.
pub fn quarantine(path: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let value = format!("0081;{secs:08x};Gleanash;");
    // SAFETY: NUL-terminated path and name, and a value of the given length.
    let r = unsafe { libc::setxattr(c.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, libc::XATTR_NOFOLLOW) };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gl-macshell-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn xattr(path: &Path, name: &str) -> Option<String> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let n = std::ffi::CString::new(name).unwrap();
        let mut buf = [0u8; 256];
        let len = unsafe { libc::getxattr(c.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0) };
        (len >= 0).then(|| String::from_utf8_lossy(&buf[..len as usize]).into_owned())
    }

    #[test]
    fn urls_are_told_from_paths() {
        assert!(url_of("").is_none());
        assert!(url_of("a\0b").is_none());
        assert_eq!(url_of("https://example.com/a b").map(|u| u.scheme().map(|s| s.to_string())), Some(Some("https".into())));
        assert!(!url_of("HTTP://example.com/").unwrap().isFileURL());
        let f = url_of("/tmp/some file.png").unwrap();
        assert!(f.isFileURL());
        // A path that only looks like an address of another scheme is a path.
        assert!(url_of("ftp://x/y").unwrap().isFileURL());
    }

    #[test]
    fn hidden_flag_is_read_from_st_flags() {
        use std::os::macos::fs::MetadataExt;
        let d = tmp("hidden");
        let f = d.join("a.txt");
        std::fs::write(&f, b"x").unwrap();
        assert!(!is_uf_hidden(std::fs::metadata(&f).unwrap().st_flags()));
        let c = std::ffi::CString::new(f.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::chflags(c.as_ptr(), libc::UF_HIDDEN) }, 0);
        assert!(is_uf_hidden(std::fs::metadata(&f).unwrap().st_flags()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn quarantine_is_set_and_survives_a_rename() {
        let d = tmp("quarantine");
        let f = d.join("a.part");
        std::fs::write(&f, b"x").unwrap();
        quarantine(&f).unwrap();
        let g = d.join("a.png");
        std::fs::rename(&f, &g).unwrap();
        let v = xattr(&g, "com.apple.quarantine").expect("attribute");
        assert!(v.starts_with("0081;") && v.ends_with(";Gleanash;"), "{v}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
