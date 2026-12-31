//! Where the app keeps its own files, and the "open automatically on this
//! computer user" option: the library key ring sealed to this device and
//! user, so a start with the system (`--background`) can open the library
//! without asking. Windows: DPAPI for the current user, a file under
//! `keys/`. macOS and iOS: a Keychain item (`src/keychain.rs`). Trade-off (stated
//! in the UI): any program running as this user can then open the library
//! without the password. Off = the password is asked at every start, and a
//! background start waits in the tray, locked, until it is entered.
//!
//! The platform part is the [`KeyVault`] trait; [`remember`], [`recall`] and
//! [`forget`] are the same on every platform (the name of this module is the
//! old DPAPI one, kept so the callers did not have to change).

use std::path::{Path, PathBuf};

/// `%APPDATA%\Gleanash`, or `$GLEANASH_APPDATA` (tests and live checks
/// keep the real settings untouched).
pub fn app_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("GLEANASH_APPDATA").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    Some(dirs::config_dir()?.join("Gleanash"))
}

/// The name of a library folder in the app's own files (sync state, membership) and in the key vault.
pub(crate) fn path_hash(dir: &Path) -> String {
    let p = gleanash_store::lasting_path(dir);
    let mut h: u64 = 1469598103934665603;
    for b in p.to_string_lossy().to_lowercase().bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    format!("{h:016x}")
}

/// Where a library's key ring is sealed: the platform part of "open
/// automatically". `account` names one library folder (its [`path_hash`], the
/// name the Windows key file always had). `lib_id` is kept with the secret and
/// checked when it is read back, so a folder path reused by another library
/// never opens with the earlier one's key.
pub trait KeyVault: Send + Sync {
    /// Seal `secret` to this device and user, replacing an earlier one.
    fn seal(&self, account: &str, lib_id: &str, secret: &[u8]) -> Result<(), String>;
    /// The secret sealed under `account` for `lib_id`; `None` when there is none, it is for another
    /// library, it cannot be opened here, or opening it would need the person (no window is ever shown).
    fn unseal(&self, account: &str, lib_id: &str) -> Option<Vec<u8>>;
    /// Remove it. Nothing there is not an error.
    fn erase(&self, account: &str);
    /// Remove every secret this app ever sealed here, of every library ("erase from this computer").
    /// Nothing there is not an error; `Err` says what is left.
    fn erase_all(&self) -> Result<(), String>;
}

/// What the vault keeps next to the secret (the Windows key file as a whole; the Keychain item's value).
#[cfg_attr(not(any(windows, target_os = "macos", target_os = "ios")), allow(dead_code))]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Remembered {
    pub lib: String,
    pub blob: String,
}

/// The vault of this platform.
pub fn vault() -> &'static dyn KeyVault {
    #[cfg(windows)]
    {
        &DpapiFiles
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        crate::keychain::default_vault()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    {
        &NoVault
    }
}

/// Keep the library keys of `lib_dir` for this user: the ring of every key
/// epoch on its path (§13; one key before the first rekey).
pub fn remember(lib_dir: &Path, lib_id: &str, ring: &[crate::crypto::Key]) -> Result<(), String> {
    vault().seal(&path_hash(lib_dir), lib_id, &ring.concat())
}

/// The remembered key ring of `lib_dir`, if any and if it is for that library.
pub fn recall(lib_dir: &Path, lib_id: &str) -> Option<Vec<crate::crypto::Key>> {
    let raw = vault().unseal(&path_hash(lib_dir), lib_id)?;
    (!raw.is_empty() && raw.len() % 32 == 0).then(|| raw.chunks(32).filter_map(crate::crypto::key_from).collect())
}

pub fn forget(lib_dir: &Path) {
    vault().erase(&path_hash(lib_dir));
}

/// Every remembered library key of this app on this device (Windows: the `keys` folder; macOS and iOS: every Keychain
/// item of the app's service, on the Mac in both keychains).
pub fn forget_all() -> Result<(), String> {
    vault().erase_all()
}

/// A key vault exists here (Windows: DPAPI, macOS and iOS: the Keychain).
pub const AVAILABLE: bool = cfg!(any(windows, target_os = "macos", target_os = "ios"));

/// The Windows vault: a DPAPI blob in `%APPDATA%\Gleanash\keys\<account>.bin` (the format it always had).
#[cfg(windows)]
struct DpapiFiles;

#[cfg(windows)]
impl DpapiFiles {
    fn file(account: &str) -> Option<PathBuf> {
        Some(app_dir()?.join("keys").join(format!("{account}.bin")))
    }
}

#[cfg(windows)]
impl KeyVault for DpapiFiles {
    fn seal(&self, account: &str, lib_id: &str, secret: &[u8]) -> Result<(), String> {
        let blob = protect(secret)?;
        let p = Self::file(account).ok_or("no app data folder")?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let r = Remembered { lib: lib_id.into(), blob: crate::crypto::b64e(&blob) };
        std::fs::write(&p, serde_json::to_vec(&r).unwrap_or_default()).map_err(|e| e.to_string())
    }

    fn unseal(&self, account: &str, lib_id: &str) -> Option<Vec<u8>> {
        let r: Remembered = serde_json::from_slice(&std::fs::read(Self::file(account)?).ok()?).ok()?;
        if r.lib != lib_id {
            return None;
        }
        unprotect(&crate::crypto::b64d(&r.blob)?)
    }

    fn erase(&self, account: &str) {
        if let Some(p) = Self::file(account) {
            let _ = std::fs::remove_file(p);
        }
    }

    fn erase_all(&self) -> Result<(), String> {
        let dir = app_dir().ok_or("no app data folder")?.join("keys");
        crate::erase::remove_path(&dir).map_err(|e| format!("{}: {e}", dir.display()))
    }
}

#[cfg(windows)]
const ENTROPY: &[u8] = b"gleanash remembered library key";

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let inp = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let ent = CRYPT_INTEGER_BLOB { cbData: ENTROPY.len() as u32, pbData: ENTROPY.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: the input blobs point at live slices; the output is freed in `take`.
    unsafe {
        if CryptProtectData(&inp, std::ptr::null(), &ent, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(take(out))
    }
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let inp = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let ent = CRYPT_INTEGER_BLOB { cbData: ENTROPY.len() as u32, pbData: ENTROPY.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: as in `protect`.
    unsafe {
        if CryptUnprotectData(&inp, std::ptr::null_mut(), &ent, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) == 0 {
            return None;
        }
        Some(take(out))
    }
}

#[cfg(windows)]
unsafe fn take(b: windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let v = std::slice::from_raw_parts(b.pbData, b.cbData as usize).to_vec();
    windows_sys::Win32::Foundation::LocalFree(b.pbData as _);
    v
}

/// Other systems (not Windows, macOS or iOS) have no vault: the option is not offered.
#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
struct NoVault;

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
impl KeyVault for NoVault {
    fn seal(&self, _: &str, _: &str, _: &[u8]) -> Result<(), String> {
        Err("not available on this system".into())
    }
    fn unseal(&self, _: &str, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn erase(&self, _: &str) {}
    fn erase_all(&self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn dpapi_round_trip() {
        let k = [7u8; 32];
        let b = super::protect(&k).unwrap();
        assert_ne!(&b[..], &k[..]);
        assert_eq!(super::unprotect(&b).unwrap(), k);
        let mut bad = b.clone();
        let n = bad.len() - 3;
        bad[n] ^= 1;
        assert!(super::unprotect(&bad).is_none());
    }
}
