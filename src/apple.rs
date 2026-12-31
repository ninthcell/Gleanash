//! What the Mac and the iPhone app both ask of Foundation.

use objc2_foundation::{NSNumber, NSString, NSURLIsExcludedFromBackupKey, NSURL};
use std::path::Path;

/// Leave `path` (a folder: everything below goes with it) out of the system's backups. macOS: Time Machine and its
/// local snapshots; iOS: iCloud and computer backups. `NSURLIsExcludedFromBackupKey` sets the sticky
/// `com.apple.metadata:com_apple_backup_excludeItem` attribute: it follows the file, needs no entitlement and works in the
/// sandbox. `false`: the file system refused (no extended attributes).
pub fn exclude_from_backup(path: &Path) -> bool {
    let Some(p) = path.to_str().filter(|p| !p.is_empty() && !p.contains('\0')) else { return false };
    let url = NSURL::fileURLWithPath(&NSString::from_str(p));
    let yes = NSNumber::numberWithBool(true);
    // SAFETY: the key's value is an NSNumber (a boolean), as the key documents.
    unsafe { url.setResourceValue_forKey_error(Some(yes.as_ref()), NSURLIsExcludedFromBackupKey) }.is_ok()
}
