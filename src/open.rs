//! Opening a library folder: with its password or the key remembered for this
//! Windows account, making a new one, or joining one from another device with
//! a pairing code. The slow parts (key derivation) block: call these off the
//! window's thread. Used by the dispatcher.

use crate::i18n::tr;
use crate::pairing::JoinOffer;
use crate::session::{Locked, Session};
use gleanash_core::wire::Role;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The app data folder (made if missing): settings, membership, sync state.
pub fn app_data() -> Result<PathBuf, String> {
    let d = crate::dpapi::app_dir().ok_or("no app data folder")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d)
}

/// Result of opening a library.
pub enum Opened {
    Ready(Arc<Session>),
    /// The folder is open but locked: ask its password (error to show, if any).
    NeedPassword(Locked, String),
    /// Joined with a code, but the password did not open the bundle (code, bundle, error).
    JoinPassword(String, JoinOffer, String),
    Failed(String),
}

/// A folder for a new library: chosen and without a library in it.
pub fn check_new_dir(dir: &str) -> Result<PathBuf, String> {
    if dir.trim().is_empty() {
        return Err(tr("스크랩북 폴더를 골라 주세요").into());
    }
    let d = PathBuf::from(dir.trim());
    if d.join("library.json").exists() {
        return Err(tr("이 폴더에는 이미 스크랩북이 있습니다. '스크랩북 폴더 열기'로 여세요").into());
    }
    Ok(d)
}

/// A new library password, typed twice.
pub fn check_new_password(pw: &str, pw2: &str) -> Result<(), String> {
    if pw.chars().count() < 8 {
        return Err(tr("비밀번호는 8자 이상으로 해 주세요").into());
    }
    if pw != pw2 {
        return Err(tr("두 비밀번호가 다릅니다").into());
    }
    Ok(())
}

/// Keep the key for this Windows account (DPAPI) after opening: `Some(true)`
/// remember it, `Some(false)` forget it, `None` leave DPAPI alone (tests).
pub type Remember = Option<bool>;

fn remember_key(dir: &Path, s: &Session, r: Remember) {
    match r {
        Some(true) => {
            let _ = crate::dpapi::remember(dir, &s.lib_id(), &s.data_key());
        }
        Some(false) => crate::dpapi::forget(dir),
        None => {}
    }
}

/// Open the library in `dir` with `password`, or (empty) with the key
/// remembered for this Windows account (`quiet`: no message when there is
/// none). `locked`: the folder already opened by an earlier try. `app`: the
/// app data folder (`app_data()`).
pub fn open(app: &Path, dir: &Path, password: &str, remember: Remember, locked: Option<Locked>, quiet: bool) -> Opened {
    let l = match locked {
        Some(l) if l.dir() == dir => l,
        _ => match Locked::open(dir, app) {
            Ok(l) => l,
            Err(e) => return Opened::Failed(e),
        },
    };
    // One format only (docs/PQC_DESIGN.md §6): a library of an earlier one
    // is refused with a message, never opened halfway.
    if !gleanash_core::member::is_current_lib(&l.lib_id()) {
        return Opened::Failed(tr("이전 형식의 스크랩북이라 이 판에서는 열 수 없습니다. 새 스크랩북을 만들고 기기를 다시 연결해 주세요").into());
    }
    let dk = if password.is_empty() {
        match remember.and_then(|_| crate::dpapi::recall(&l.dir(), &l.lib_id())) {
            Some(k) => k,
            None => return Opened::NeedPassword(l, if quiet { String::new() } else { tr("스크랩북 비밀번호를 입력해 주세요").into() }),
        }
    } else {
        match l.key_for(password) {
            Ok(k) => k,
            Err(e) => return Opened::NeedPassword(l, e),
        }
    };
    let dir = l.dir();
    match l.unlock(dk) {
        Ok(s) => {
            remember_key(&dir, &s, remember);
            // Given the password: the backup key goes under it too.
            s.password_given(password);
            Opened::Ready(s)
        }
        Err(e) => {
            if remember.is_some() {
                crate::dpapi::forget(&dir);
            }
            Opened::Failed(e)
        }
    }
}

/// Make a new library in `dir` (checked with `check_new_dir` / `check_new_password`). `role`: chosen for this device, where
/// the app asks (`None`: an archive); the same in [`join`].
pub fn create(app: &Path, dir: &Path, name: &str, password: &str, role: Option<Role>, remember: Remember) -> Opened {
    match Session::create_as(dir, app, name, password, role) {
        Ok(s) => {
            if remember == Some(true) {
                remember_key(dir, &s, remember);
            }
            // The library is made with the password: a backup of it will open with it.
            s.password_given(password);
            Opened::Ready(s)
        }
        Err(e) => Opened::Failed(e),
    }
}

/// "Join from another device": the pairing code brings the library's id,
/// relay and password bundle (pairing.rs); the password opens it. `kept`:
/// what this code brought at an earlier try (codes are used once).
#[allow(clippy::too_many_arguments)]
pub fn join(app: &Path, dir: &Path, relay: &str, from_link: bool, code: &str, password: &str, role: Option<Role>, kept: Option<JoinOffer>, remember: Remember) -> Opened {
    let offer = match kept {
        Some(o) => o,
        None => match crate::pairing::join_via(relay, code, from_link) {
            Ok(o) => o,
            Err(e) => return Opened::Failed(e),
        },
    };
    // The same call `create_joined` makes: past epoch 0 the bundle is a ring.
    if let Err(e) = Session::open_offer(&offer, password) {
        return Opened::JoinPassword(code.to_string(), offer, e);
    }
    match Session::create_joined_as(dir, app, &offer, password, role) {
        Ok(s) => {
            // The library's relay comes with it (§5.2 step 3).
            let mut l = crate::sync::LibSync::load(app, &s.dir());
            l.relay = Some(offer.relay.clone()).filter(|r| !r.is_empty());
            let _ = l.save(app, &s.dir());
            if remember == Some(true) {
                remember_key(dir, &s, remember);
            }
            Opened::Ready(s)
        }
        Err(e) => Opened::Failed(e),
    }
}
