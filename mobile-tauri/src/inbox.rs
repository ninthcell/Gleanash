//! What the share extension left for the app.
//!
//! The extension (`ios/Share/`) runs no Rust and never opens the scrapbook. It writes what was shared into `inbox/` in
//! the folder both can reach (`app::group_dir`), one folder per share, and the app adds it when it is next in front
//! ([`import`]):
//!
//! ```text
//! inbox/.tmp-<uuid>/…            a share being written (the extension may be ended in the middle of it)
//! inbox/<uuid>/share.json        {"v":1,"at":ms,"folder":id|null,"tags":[…],"note":"…","items":[{"file":"0/IMG_1.HEIC"},{"url":"https://…"}]}
//! inbox/<uuid>/0/IMG_1.HEIC      each file in a folder of its own, under the name it is added with
//! ```
//!
//! The rename to `<uuid>` is the extension's last step, so a folder with that name is whole. Here every item is committed
//! (own-edit log and all, as any add) and on the disk before its file is deleted; when the app ends in between, or the phone
//! is full, a later run adds it again and what is there already stays one entry. So a share is never lost and never there
//! twice.
//!
//! The other way, `names.json` next to `inbox/` ([`names`]) tells the extension that there is a scrapbook, and which folders
//! and tags it has. Names only, and nothing of a locked folder. Both lie readable on the phone, so its backup leaves them out.

use crate::{lock, Shell};
use gleanash::control::Control;
use gleanash::session::Session;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// The folder of the shares.
pub const DIR: &str = "inbox";
/// The list of folders and tags for the extension, beside it.
pub const NAMES: &str = "names.json";
const MANIFEST: &str = "share.json";
/// A share still being written after this long never will be: the extension was ended.
pub(crate) const HALF_WRITTEN: Duration = Duration::from_secs(24 * 3600);
/// Tags the extension offers, at most (the most used ones).
const TAGS: usize = 200;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Share {
    pub v: u32,
    /// When it was shared, ms since the epoch: older shares are added first.
    pub at: u64,
    pub folder: Option<String>,
    pub tags: Vec<String>,
    /// The note of each thing.
    pub note: String,
    pub items: Vec<Entry>,
}

/// One shared thing: a file of the share's folder (`url`: where it came from), or an address alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
}

/// What one run of [`import`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// The entries the shared things became (or were already).
    pub ids: Vec<String>,
    /// How many could not be added; they stay in the inbox for the next run.
    pub left: usize,
    /// Why.
    pub errors: Vec<String>,
}

/// How many things wait in `inbox`.
pub fn count(inbox: &Path) -> usize {
    waiting(inbox).iter().map(|d| share_in(d).items.len()).sum()
}

/// The whole shares waiting, the oldest first.
pub fn waiting(inbox: &Path) -> Vec<PathBuf> {
    let mut out: Vec<(u64, PathBuf)> = folders(inbox).filter(|p| !name_of(p).starts_with('.')).map(|p| (read(&p).map_or(0, |s| s.at), p)).collect();
    out.sort();
    out.into_iter().map(|(_, p)| p).collect()
}

fn name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn folders(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir())
}

fn read(dir: &Path) -> Option<Share> {
    serde_json::from_slice(&std::fs::read(dir.join(MANIFEST)).ok()?).ok()
}

/// The share in `dir`: its manifest, or, when that does not read, the files as they lie there. A picture is not thrown
/// away because of what was written next to it.
fn share_in(dir: &Path) -> Share {
    read(dir).unwrap_or_else(|| {
        let mut files: Vec<String> = folders(dir)
            .flat_map(|d| std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| format!("{}/{}", name_of(&d), e.file_name().to_string_lossy())).collect::<Vec<_>>())
            .collect();
        files.sort();
        Share { items: files.into_iter().map(|file| Entry { file, url: String::new() }).collect(), ..Default::default() }
    })
}

/// Add everything that waits in `inbox` to the open scrapbook. `go_on` is asked before every item (the app may be going to
/// the background again): what is left stays for the next run.
pub fn import(control: &Control, inbox: &Path, go_on: &dyn Fn() -> bool) -> Report {
    let mut out = Report::default();
    for dir in waiting(inbox) {
        let mut share = share_in(&dir);
        let mut i = 0;
        while i < share.items.len() {
            let Some(s) = control.session().filter(|_| go_on()) else { return out };
            match add(control, &s, &dir, &share, &share.items[i]) {
                Ok(ids) => {
                    out.ids.extend(ids);
                    // An address alone leaves no file to delete: the manifest says it is done.
                    let done = share.items.remove(i);
                    if done.file.is_empty() {
                        write(&dir.join(MANIFEST), &json!(share));
                    }
                }
                Err(m) => {
                    i += 1;
                    out.left += 1;
                    if !out.errors.contains(&m) {
                        out.errors.push(m);
                    }
                }
            }
        }
        if share.items.is_empty() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    out
}

/// One item: committed, given its tags, note and address, all of it on the disk, then its file deleted. Answers the entries it
/// became; none when there is nothing to add (added in an earlier run that ended before the whole share was through, or an
/// empty file).
fn add(control: &Control, s: &Session, dir: &Path, share: &Share, e: &Entry) -> Result<Vec<String>, String> {
    let call = |v: Value| control.handle_value(v).map_err(|e| e.message);
    let folder = share.folder.as_deref().filter(|f| !f.is_empty());
    let file = (!e.file.is_empty()).then(|| Path::new(&e.file));
    // Only what lies in the share's own folder.
    if file.is_some_and(|f| !f.components().all(|c| matches!(c, Component::Normal(_)))) {
        return Ok(vec![]);
    }
    let path = file.map(|f| dir.join(f));
    let added = |r: Value| {
        let ids: Vec<String> = r["ids"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        if ids.is_empty() { Err(r["message"].as_str().unwrap_or_default().to_string()) } else { Ok(ids) }
    };
    let ids = match &path {
        Some(p) if std::fs::metadata(p).map_or(0, |m| m.len()) == 0 => return Ok(vec![]),
        Some(p) => added(call(json!({"cmd": "upload", "paths": [p], "folder": folder}))?)?,
        None if e.url.is_empty() => return Ok(vec![]),
        // A page without a picture is refused there. The extension has said that it is added: the address itself stays.
        None => match call(json!({"cmd": "import_url", "url": e.url, "folder": folder})).and_then(added) {
            Ok(ids) => ids,
            Err(_) => vec![s.add_address_once(&e.url, folder)?.id],
        },
    };
    for id in &ids {
        // The same thing may have been in the scrapbook before: its own note and address stay.
        let it = call(json!({"cmd": "item", "id": id}))?;
        let mut edit = serde_json::Map::new();
        if !share.tags.is_empty() {
            edit.insert("add_tags".into(), json!(share.tags));
        }
        for (field, text) in [("annotation", share.note.trim()), ("url", e.url.as_str())] {
            if !text.is_empty() && it[field].as_str().unwrap_or_default().is_empty() {
                edit.insert(field.into(), json!(text));
            }
        }
        if !edit.is_empty() {
            call(json!({"cmd": "edit", "ids": [id], "edit": edit}))?;
        }
    }
    s.settle()?;
    if let Some(p) = path {
        std::fs::remove_file(&p).map_err(|e| e.to_string())?;
    }
    Ok(ids)
}

/// Replace `path` as a whole: a reader sees the old file or the new one.
fn write(path: &Path, v: &Value) {
    let part = path.with_extension("part");
    if std::fs::write(&part, v.to_string()).is_ok() {
        let _ = std::fs::rename(&part, path);
    }
}

/// What a stopped extension left half written, `older` than this, goes.
pub(crate) fn sweep(inbox: &Path, older: Duration) {
    for p in folders(inbox).filter(|p| name_of(p).starts_with(".tmp-")) {
        let age = std::fs::metadata(&p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
        if age > older {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

/// What `names.json` says: the scrapbook's name, the folders a share can go into and the most used tags. `None` with no
/// scrapbook open. A locked folder is left out with everything below it and the tags used in it, open or not: the file is not
/// sealed.
pub fn names(control: &Control) -> Option<Value> {
    let ask = |cmd: &str| control.handle_value(json!({"cmd": cmd})).ok();
    let (status, folders, settings) = (ask("status")?, ask("folders")?, ask("settings")?);
    if status["demo"] == true {
        return None;
    }
    let all: Vec<&Value> = folders.as_array()?.iter().collect();
    let mut shut: HashSet<&str> = all.iter().filter(|f| f["locked"] == true).filter_map(|f| f["id"].as_str()).collect();
    loop {
        let below: Vec<&str> = all.iter().filter(|f| f["parent"].as_str().is_some_and(|p| shut.contains(p))).filter_map(|f| f["id"].as_str()).filter(|id| !shut.contains(id)).collect();
        if below.is_empty() {
            break;
        }
        shut.extend(below);
    }
    let folders: Vec<Value> = all.iter().filter(|f| f["id"].as_str().is_some_and(|id| !shut.contains(id))).map(|f| json!({"id": f["id"], "name": f["name"], "parent": f["parent"]})).collect();
    Some(json!({"v": 1, "lang": settings["lang"], "name": status["name"], "folders": folders, "tags": control.open_tags(TAGS)}))
}

/// Write [`names`] into the folder shared with the extension. Without a scrapbook on this device the list goes, and with it
/// what was shared to the one that was here: it would lie there readable for good.
pub fn publish(shell: &Shell, group: &Path) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    let path = group.join(NAMES);
    match names(&shell.control) {
        Some(v) => {
            let new = v.to_string();
            if std::fs::read_to_string(&path).ok().as_deref() != Some(&new) {
                write(&path, &v);
            }
        }
        // Not open yet, or waiting for its password: shares wait for it too.
        None if shell.exists() => {}
        None => {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_dir_all(group.join(DIR));
        }
    }
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
