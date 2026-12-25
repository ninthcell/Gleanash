//! macOS and iOS: the remembered library key ring in the Keychain. The
//! [`KeyVault`] of these platforms.
//!
//! One generic password item per library folder: service `app.gleanash`, account = the folder's
//! `path_hash` (the name the Windows key file has), value = the JSON of [`Remembered`] with the ring
//! in `blob`. The item is for this device only: `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` and
//! `kSecAttrSynchronizable` false, so iCloud Keychain never carries it.
//!
//! iOS has the data protection keychain only. Its items stay when the app is deleted: the app clears them when it
//! starts without any data of its own (`mobile-tauri`).
//!
//! Which keychain holds it on the Mac. The data protection keychain (`kSecUseDataProtectionKeychain`) is tried
//! first; it needs the `application-identifier` entitlement of a team-signed app. An unsigned
//! development build gets `errSecMissingEntitlement` (-34018) and falls back to the login keychain
//! (file based). Reading looks in both, so an item written by either build is found. Every call
//! logs which keychain it used.
//!
//! No window is ever shown: user interaction is switched off while the vault talks to the Keychain
//! (the counterpart of `CRYPTPROTECT_UI_FORBIDDEN`). A call that would have needed one fails.

use crate::dpapi::{KeyVault, Remembered};
use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
#[cfg(target_os = "macos")]
use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
use security_framework::passwords::{delete_generic_password_options, generic_password, set_generic_password_options, PasswordOptions};
use std::sync::Mutex;

/// The service of every item of the app.
pub const SERVICE: &str = "app.gleanash";
/// `errSecMissingEntitlement`: the data protection keychain without a team-signed app.
const MISSING_ENTITLEMENT: i32 = -34018;
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// Which of the two keychains an operation used (for the log and for tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    DataProtection,
    #[cfg(target_os = "macos")]
    Login,
}

/// The keychains of this system, in the order they are tried.
#[cfg(target_os = "macos")]
const STORES: &[Store] = &[Store::DataProtection, Store::Login];
#[cfg(not(target_os = "macos"))]
const STORES: &[Store] = &[Store::DataProtection];

impl Store {
    fn name(self) -> &'static str {
        match self {
            Store::DataProtection => "data protection keychain",
            #[cfg(target_os = "macos")]
            Store::Login => "login keychain",
        }
    }
}

/// While the value lives the Keychain shows no window.
#[cfg(target_os = "macos")]
fn no_window() -> Option<KeychainUserInteractionLock> {
    SecKeychain::disable_user_interaction().ok()
}
/// iOS shows none for these items.
#[cfg(not(target_os = "macos"))]
fn no_window() {}

pub struct Keychain {
    service: String,
    /// The Keychain calls of this vault one at a time: the "no user interaction" switch is process-wide.
    gate: Mutex<()>,
    /// The keychain the last `seal` ended up in.
    last: Mutex<Option<Store>>,
}

impl Keychain {
    pub fn with_service(service: &str) -> Keychain {
        Keychain { service: service.into(), gate: Mutex::new(()), last: Mutex::new(None) }
    }

    /// The keychain the last successful `seal` of this vault used.
    pub fn last_store(&self) -> Option<Store> {
        *self.last.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn options(&self, account: &str, store: Store) -> PasswordOptions {
        let mut o = PasswordOptions::new_generic_password(&self.service, account);
        // Both lookups name "not synchronised": an iCloud copy is a different item and never ours.
        o.set_access_synchronized(Some(false));
        if store == Store::DataProtection {
            o.use_protected_keychain();
        }
        o
    }

    fn put(&self, account: &str, value: &[u8], store: Store) -> Result<(), security_framework::base::Error> {
        let mut o = self.options(account, store);
        if store == Store::DataProtection {
            // The data protection keychain keeps the protection class in the access control object; the
            // file based login keychain has no such class (its items never leave this Mac anyway).
            o.set_access_control(SecAccessControl::create_with_protection(Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly), 0)?);
        }
        // SecItemAdd answers errSecDuplicateItem for an existing one: the crate then updates it.
        set_generic_password_options(value, o)
    }

    /// The accounts of this vault's service in one keychain (what `erase_all` walks). Search errors (no such item, the data
    /// protection keychain without its entitlement) mean "none there".
    fn accounts(&self, store: Store) -> Vec<String> {
        let mut q = ItemSearchOptions::new();
        q.class(ItemClass::generic_password()).service(&self.service).load_attributes(true).limit(Limit::All);
        #[cfg(target_os = "macos")]
        if store == Store::DataProtection {
            q.ignore_legacy_keychains();
        }
        match q.search() {
            Ok(found) => found.iter().filter_map(|r| r.simplify_dict()).filter_map(|d| d.get("acct").cloned()).collect(),
            Err(e) => {
                if e.code() != NOT_FOUND && e.code() != MISSING_ENTITLEMENT {
                    eprintln!("keychain: listing the {} failed: {e}", store.name());
                }
                Vec::new()
            }
        }
    }

    fn get(&self, account: &str, store: Store) -> Result<Vec<u8>, security_framework::base::Error> {
        generic_password(self.options(account, store))
    }
}

impl KeyVault for Keychain {
    fn seal(&self, account: &str, lib_id: &str, secret: &[u8]) -> Result<(), String> {
        let value = serde_json::to_vec(&Remembered { lib: lib_id.into(), blob: crate::crypto::b64e(secret) }).map_err(|e| e.to_string())?;
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let _ui = no_window();
        let used = match self.put(account, &value, Store::DataProtection) {
            Ok(()) => Store::DataProtection,
            #[cfg(target_os = "macos")]
            Err(e) if e.code() == MISSING_ENTITLEMENT => {
                eprintln!("keychain: the data protection keychain needs a team-signed app (-34018); using the login keychain");
                match self.put(account, &value, Store::Login) {
                    Ok(()) => Store::Login,
                    Err(e) => return Err(format!("login keychain: {e}")),
                }
            }
            Err(e) => return Err(format!("data protection keychain: {e}")),
        };
        eprintln!("keychain: sealed the library key in the {}", used.name());
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(used);
        Ok(())
    }

    fn unseal(&self, account: &str, lib_id: &str) -> Option<Vec<u8>> {
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let _ui = no_window();
        for &store in STORES {
            match self.get(account, store) {
                Ok(v) => {
                    eprintln!("keychain: read the library key from the {}", store.name());
                    let r: Remembered = serde_json::from_slice(&v).ok()?;
                    return if r.lib == lib_id { crate::crypto::b64d(&r.blob) } else { None };
                }
                Err(e) if e.code() == NOT_FOUND || e.code() == MISSING_ENTITLEMENT => {}
                Err(e) => {
                    eprintln!("keychain: reading from the {} failed: {e}", store.name());
                }
            }
        }
        None
    }

    fn erase(&self, account: &str) {
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let _ui = no_window();
        for &store in STORES {
            match delete_generic_password_options(self.options(account, store)) {
                Ok(()) => eprintln!("keychain: removed the library key from the {}", store.name()),
                Err(e) if e.code() == NOT_FOUND || e.code() == MISSING_ENTITLEMENT => {}
                Err(e) => eprintln!("keychain: removing from the {} failed: {e}", store.name()),
            }
        }
    }

    fn erase_all(&self) -> Result<(), String> {
        self.erase_every_item()
    }
}

impl Keychain {
    /// Every item of this service, in every keychain. Whatever stays is in the `Err`.
    fn erase_every_item(&self) -> Result<(), String> {
        for &store in STORES {
            for account in self.accounts(store) {
                self.erase(&account);
            }
        }
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let _ui = no_window();
        let left: Vec<String> = STORES.iter().flat_map(|s| self.accounts(*s).into_iter().map(move |a| format!("{} ({})", a, s.name()))).collect();
        if left.is_empty() {
            Ok(())
        } else {
            Err(format!("Keychain items left for service {}: {}", self.service, left.join(", ")))
        }
    }
}

/// The vault of the app: service `app.gleanash`. A run with its own profile (`GLEANASH_APPDATA`: tests and live checks)
/// uses `app.gleanash.test.<8 hex of the profile folder's hash>`, so it never touches an item of the owner's real use, and
/// its "erase everything" (`erase_all`) never touches an item of another test run that goes on at the same time.
pub(crate) fn default_vault() -> &'static Keychain {
    static V: std::sync::OnceLock<Keychain> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        let own_profile = std::env::var_os("GLEANASH_APPDATA").filter(|d| !d.is_empty());
        Keychain::with_service(&match own_profile {
            Some(d) => format!("{SERVICE}.test.{}", &crate::dpapi::path_hash(std::path::Path::new(&d))[..8]),
            None => SERVICE.to_string(),
        })
    })
}

/// iOS: the half of this device's value (`hostid.rs`) that is kept here: random, made at the first call, an item for this
/// device only. `None`: it cannot be read or written now.
#[cfg(target_os = "ios")]
pub(crate) fn device_value(make: impl FnOnce() -> String) -> Option<String> {
    let k = Keychain::with_service("app.gleanash.device");
    match k.get("value", Store::DataProtection) {
        Ok(v) => String::from_utf8(v).ok().filter(|v| !v.is_empty()),
        Err(e) if e.code() == NOT_FOUND => {
            let v = make();
            match k.put("value", v.as_bytes(), Store::DataProtection) {
                Ok(()) => Some(v),
                Err(e) => {
                    eprintln!("keychain: keeping this device's value failed: {e}");
                    None
                }
            }
        }
        Err(e) => {
            eprintln!("keychain: reading this device's value failed: {e}");
            None
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn test_vault() -> Keychain {
        Keychain::with_service(&format!("app.gleanash.test-{}", std::process::id()))
    }

    /// Seal, unseal, erase: the whole life of an item, with a test-only service name. The item is
    /// removed at the end, also when an assertion fails.
    #[test]
    fn keychain_round_trip() {
        let v = test_vault();
        let acct = "00000000deadbeef";
        struct Cleanup<'a>(&'a Keychain, &'a str);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                self.0.erase(self.1);
            }
        }
        let _c = Cleanup(&v, acct);
        v.erase(acct);
        assert!(v.unseal(acct, "lib-a").is_none());
        let ring = [7u8; 64];
        v.seal(acct, "lib-a", &ring).expect("seal");
        eprintln!("keychain test: sealed in {:?}", v.last_store());
        assert_eq!(v.unseal(acct, "lib-a").as_deref(), Some(&ring[..]));
        // Another library at the same path never gets the key.
        assert!(v.unseal(acct, "lib-b").is_none());
        // Sealing again replaces.
        v.seal(acct, "lib-a", &[9u8; 32]).expect("seal again");
        assert_eq!(v.unseal(acct, "lib-a").as_deref(), Some(&[9u8; 32][..]));
        v.erase(acct);
        assert!(v.unseal(acct, "lib-a").is_none());
        // Erasing what is not there is fine.
        v.erase(acct);
    }

    /// "Erase from this Mac": every item of the service goes, whatever its account, and an item of another service stays.
    #[test]
    fn erase_all_removes_every_item_of_the_service_only() {
        // Its own service: `keychain_round_trip` runs at the same time with `test_vault()`'s.
        let v = Keychain::with_service(&format!("app.gleanash.test-eraseall-{}", std::process::id()));
        let other = Keychain::with_service(&format!("app.gleanash.test-other-{}", std::process::id()));
        let accounts = ["00000000aaaa0001", "00000000aaaa0002", "00000000aaaa0003"];
        for a in accounts {
            v.seal(a, "lib-a", &[1u8; 32]).expect("seal");
        }
        other.seal("00000000bbbb0001", "lib-b", &[2u8; 32]).expect("seal other");
        assert_eq!(v.accounts(Store::Login).len() + v.accounts(Store::DataProtection).len(), 3);
        v.erase_all().expect("erase_all");
        for a in accounts {
            assert!(v.unseal(a, "lib-a").is_none(), "{a} is still there");
        }
        assert!(v.accounts(Store::Login).is_empty() && v.accounts(Store::DataProtection).is_empty());
        assert!(other.unseal("00000000bbbb0001", "lib-b").is_some(), "another service's item stays");
        other.erase("00000000bbbb0001");
        // Nothing to erase is fine.
        v.erase_all().expect("erase_all of nothing");
    }
}
