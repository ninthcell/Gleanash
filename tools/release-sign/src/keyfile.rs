//! The password-encrypted private key file, and the passwords.
//!
//! ```json
//! {"format": 2, "kind": "gleanash-update-key", "name": "K1", "public": "<base64>",
//!  "kdf": {"alg": "pbkdf2-hmac-sha384+hkdf-sha384", "salt": "<base64>", "iter": 600000},
//!  "sealed": "<base64: AES-256-GCM nonce || ciphertext of the 32-byte ML-DSA-87 seed>"}
//! ```
//!
//! The key is wrapped exactly like the library key ring (`gleanash_ident::kek`,
//! `seal`, `open`); the name and public key are in the associated data, so they
//! cannot be edited without breaking the file. Format 2 (pure ML-DSA-87);
//! a format 1 file (composite key) is refused.

use gleanash_pqc::sign::{PrivateKey, SK_LEN};
use gleanash_update::trust::KeyEntry;
use serde::{Deserialize, Serialize};
use std::io::BufRead;
use zeroize::Zeroizing;

pub const ITER: u32 = 600_000;
/// Key file format: 2 = ML-DSA-87 seed. Format 1 held a composite key.
const FORMAT: u32 = 2;
const ALG: &str = "pbkdf2-hmac-sha384+hkdf-sha384";
const MIN_PASSWORD: usize = 12;

#[derive(Serialize, Deserialize)]
struct Kdf {
    alg: String,
    salt: String,
    iter: u32,
}

#[derive(Serialize, Deserialize)]
struct KeyFile {
    format: u32,
    kind: String,
    name: String,
    public: String,
    kdf: Kdf,
    sealed: String,
}

fn aad(name: &str, public: &str) -> String {
    format!("gleanash update key v1|{name}|{public}")
}

pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 32 || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')) {
        return Err(format!("key name {name:?}: use 1 to 32 letters, digits, - _ ."));
    }
    Ok(())
}

/// A fresh key pair from the system's random numbers, and its entry for `update-keys.json`.
pub fn generate(name: &str, role: Option<&str>) -> Result<(PrivateKey, KeyEntry), String> {
    let mut seed = Zeroizing::new([0u8; SK_LEN]);
    getrandom::fill(&mut *seed).map_err(|e| format!("no system random numbers: {e}"))?;
    let sk = PrivateKey::from_seed(&seed);
    let entry = KeyEntry { name: name.to_string(), public: super::base64_of(&sk.public_key().to_bytes()), role: role.map(String::from) };
    Ok((sk, entry))
}

pub fn seal(sk: &PrivateKey, name: &str, password: &str, public: &str) -> Result<String, String> {
    let salt = super::base64_of(&gleanash_ident::random::<16>());
    let kek = gleanash_ident::kek(password, &salt, ITER).ok_or("cannot derive the key from the password")?;
    let sealed = gleanash_ident::seal(&kek, &aad(name, public), &sk.to_bytes()[..]);
    let f = KeyFile { format: FORMAT, kind: "gleanash-update-key".into(), name: name.into(), public: public.into(), kdf: Kdf { alg: ALG.into(), salt, iter: ITER }, sealed };
    Ok(serde_json::to_string_pretty(&f).expect("key file serializes") + "\n")
}

/// The key's name and the key, if the password is right.
pub fn open(text: &str, password: &str) -> Result<(String, PrivateKey), String> {
    let f: KeyFile = serde_json::from_str(text).map_err(|_| "not a release-sign key file")?;
    if f.format != FORMAT || f.kind != "gleanash-update-key" || f.kdf.alg != ALG {
        return Err("not a release-sign key file of this version".into());
    }
    // A hand-edited file must not make this tool grind for hours or run with a feeble KDF.
    if !(100_000..=10_000_000).contains(&f.kdf.iter) {
        return Err("the key file's iteration count is out of range".into());
    }
    check_name(&f.name)?;
    let kek = gleanash_ident::kek(password, &f.kdf.salt, f.kdf.iter).ok_or("the key file's salt is damaged")?;
    let raw = Zeroizing::new(gleanash_ident::open(&kek, &aad(&f.name, &f.public), &f.sealed).ok_or("wrong password, or the key file was changed")?);
    let sk = PrivateKey::from_bytes(&raw).map_err(|_| "the key file holds no valid key")?;
    if super::base64_of(&sk.public_key().to_bytes()) != f.public {
        return Err("the key file's public key does not belong to its private key".into());
    }
    Ok((f.name, sk))
}

fn from_env(var: &str) -> Result<Zeroizing<String>, String> {
    std::env::var(var).map(Zeroizing::new).map_err(|_| format!("environment variable {var} is not set"))
}

/// A line from stdin, shown as typed except on a Windows console, where echo is off.
fn read_line(prompt: &str) -> Result<Zeroizing<String>, String> {
    eprint!("{prompt}");
    let _quiet = echo::off();
    // Wiped when dropped, and large enough from the start that growing leaves no copy behind.
    let mut s = Zeroizing::new(String::with_capacity(1024));
    std::io::stdin().lock().read_line(&mut s).map_err(|e| format!("cannot read the password: {e}"))?;
    eprintln!();
    let end = s.trim_end_matches(['\r', '\n']).len();
    s.truncate(end);
    Ok(s)
}

pub fn existing_password(env: Option<&str>) -> Result<Zeroizing<String>, String> {
    match env {
        Some(v) => from_env(v),
        None => read_line("Key password: "),
    }
}

/// A new password: asked twice, and long enough.
pub fn new_password(env: Option<&str>) -> Result<Zeroizing<String>, String> {
    let p = match env {
        Some(v) => from_env(v)?,
        None => {
            let a = read_line(&format!("New key password ({MIN_PASSWORD}+ characters): "))?;
            let b = read_line("Again: ")?;
            if *a != *b {
                return Err("the two passwords differ".into());
            }
            a
        }
    };
    if p.chars().count() < MIN_PASSWORD {
        return Err(format!("the password needs at least {MIN_PASSWORD} characters"));
    }
    Ok(p)
}

#[cfg(windows)]
mod echo {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE};

    pub struct Quiet(Option<(*mut core::ffi::c_void, u32)>);

    pub fn off() -> Quiet {
        // SAFETY: plain console handle calls; a stdin that is not a console fails and is left alone.
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0u32;
            if h.is_null() || GetConsoleMode(h, &mut mode) == 0 {
                return Quiet(None);
            }
            SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT);
            Quiet(Some((h, mode)))
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            if let Some((h, mode)) = self.0 {
                // SAFETY: restores the mode read above on the same handle.
                unsafe { SetConsoleMode(h, mode) };
            }
        }
    }
}

#[cfg(not(windows))]
mod echo {
    pub struct Quiet;
    pub fn off() -> Quiet {
        Quiet
    }
}
