//! The desktop's one command surface (docs/DESKTOP_IPC.md, version 1): typed
//! requests and responses, events, and decrypted previews and originals as
//! streams. Tauri's invoke, custom protocol and test-only stdin transport
//! use the same dispatcher. Nothing
//! here returns key material (file keys are dropped from every item, library
//! and folder passwords only go in).
//!
//! The dispatcher opens, creates, joins and closes the library and receives
//! the session's replies.
//!
//! Threading: `dispatch` runs on the caller's thread and may block for
//! seconds (key derivation, sealing, downloading an original, decrypting a
//! large file); transports call it off any UI thread. Events are delivered to
//! every subscriber's channel from whichever thread produced them.

use crate::backend::{self, Job, Reply};
use crate::config::Config;
use crate::i18n::tr;
use crate::listing::{date_hist, select, Counts, DateBy, Query};
use crate::open::{Opened, Remember};
use crate::pairing::{JoinOffer, OfferState, OfferUi};
use crate::plaincopies::{CopyInfo, PlainCopies, Purpose, Report};
use crate::session::session_files::FileReader;
use crate::session::{Info, ItemEdit, Locked, PeerStatus, Res, Session};
use crate::sync::EnsureError;
use crate::update::Updater;
use gleanash_core::wire::Role;
use gleanash_shared::{BatchRequest, Folder, FolderRequest, Item, ItemPatch, Library};
use gleanash_store::BlobKind;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock, Weak};

/// The surface's version; requests may carry `"v": 1`, every answer and event does.
pub const VERSION: u32 = 1;
/// Largest page of `list`.
pub const MAX_PAGE: usize = 1000;
/// Largest piece of a ranged stream answer (the caller asks for the next
/// one): what one request decrypts at most (32 segments of 64 KiB).
pub const MAX_CHUNK: u64 = 2 << 20;
/// Bytes held by the opened originals kept for ranged reads: one segment
/// each for segmented files (docs/FILE_FORMAT.md); a file in the legacy
/// one-message format is decrypted whole and counts its full size (one
/// larger file is kept alone).
pub const ORIGINAL_CACHE: usize = 512 << 20;
/// Largest picture a `set_preview` may carry (a 640-pixel preview is well
/// under this; the cap only keeps a client from writing anything huge).
pub const MAX_PREVIEW: usize = 2 << 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- requests

/// Which file of an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Which {
    Preview,
    Original,
}

impl Which {
    fn kind(self) -> BlobKind {
        match self {
            Which::Preview => BlobKind::Thumb,
            Which::Original => BlobKind::Original,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Which::Preview => "thumb",
            Which::Original => "original",
        }
    }
}

/// The picture of a new clip (`add_clip`): as `set_preview`.
#[derive(Clone, Debug, Deserialize)]
pub struct ClipPreviewArg {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub palette: Vec<[u8; 3]>,
    /// The share of each palette colour, percent: as long as `palette`, or left out.
    #[serde(default)]
    pub palette_w: Vec<u8>,
    /// The picture (JPEG/PNG), base64.
    pub data: String,
}

/// `palette_w` of a request: left out, or one share (0..=100) per colour.
fn shares_fit(palette: &[[u8; 3]], weights: &[u8]) -> bool {
    weights.is_empty() || (weights.len() == palette.len() && weights.iter().all(|&w| w <= 100))
}

/// Settings a client may change (`set_settings`); absent = unchanged.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsPatch {
    pub lang: Option<String>,
    pub remember_key: Option<bool>,
    pub keep_running: Option<bool>,
    pub autostart: Option<bool>,
    pub relay: Option<String>,
    pub web_origin: Option<String>,
    pub tunnel_mb: Option<u64>,
    pub direct: Option<bool>,
    pub pair_build_relay: Option<bool>,
    /// "Check for new versions automatically" (docs/DESKTOP_UPDATE.md §4-1).
    pub update_auto: Option<bool>,
    /// "Find open copies": ask OpenAlex for an open copy of a paper PDF (sends the DOI).
    pub open_copy: Option<bool>,
    /// Folder for dragged-out files kept for apps (`null`: off). Absent: unchanged; a string: set it.
    #[serde(default, deserialize_with = "some_option")]
    pub drag_keep_dir: Option<Option<String>>,
}

/// Deserialize a field that may be absent, `null` or a value: `None` (absent handled by `default`),
/// `Some(None)` for `null`, `Some(Some(v))` for a value.
fn some_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

fn page() -> usize {
    200
}

/// One file of a [`Request::WebDrop`].
#[derive(Clone, Debug, Deserialize)]
pub struct WebFile {
    /// The name the browser gave it; "" when it gave none.
    #[serde(default)]
    pub name: String,
    /// The file's bytes, base64.
    pub data: String,
}

/// One command. On the wire: `{"v":1,"id":7,"cmd":"list","query":{…},"offset":0,"limit":200}`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    // ---- the surface and the library's lifecycle
    Hello,
    Status,
    Open {
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        password: String,
    },
    Create {
        dir: String,
        #[serde(default)]
        name: String,
        password: String,
        /// See `Join`.
        #[serde(default)]
        role: Option<Role>,
    },
    Join {
        dir: String,
        code: String,
        #[serde(default)]
        relay: Option<String>,
        password: String,
        /// What this device becomes, where the person chooses it ([`Options::roles`]; absent: an archive).
        /// Elsewhere accepted and ignored: a desktop device is always an archive (older pages still send it).
        #[serde(default)]
        role: Option<Role>,
    },
    Close {
        /// Also stop opening automatically on this Windows account: the
        /// library's remembered key (DPAPI) is deleted and `remember_key` goes off.
        /// Nothing of it for the demo.
        #[serde(default)]
        forget: bool,
    },
    Quit,
    /// The sample library (`--demo`): made in a temporary folder with
    /// its own app data, never remembered, not synced, deleted when closed.
    /// Added for the web UI (v1, additive).
    Demo,
    // ---- reading
    State,
    Counts,
    List {
        #[serde(default)]
        query: Query,
        #[serde(default)]
        offset: usize,
        #[serde(default = "page")]
        limit: usize,
    },
    /// The calendar's per-day counts (`listing::date_hist`): `{rev, min, max, none, counts}`.
    /// `query` is the list with the date filter left out (a date filter in it is ignored);
    /// `by` is `added`, `modified` or `taken`;
    /// `bounds` are ascending ms edges: `counts` is null without them, else one per interval.
    DateHist {
        #[serde(default)]
        query: Query,
        by: DateBy,
        #[serde(default)]
        bounds: Option<Vec<i64>>,
    },
    Item {
        id: String,
    },
    Folders,
    Info,
    Refresh,
    BlobInfo {
        id: String,
        which: Which,
    },
    Read {
        item: String,
        which: String,
    },
    FetchOriginal {
        id: String,
    },
    /// The viewer shows the original of `id` (a video) now, or nothing that
    /// needs one (`id` null or missing): the sync engine serves it first and
    /// keeps the other originals the user asked for coming in the background
    /// Added for the web UI (v1, additive).
    FocusOriginal {
        #[serde(default)]
        id: Option<String>,
    },
    /// A preview the window made for an item that has none (a video's frame,
    /// `web/js/5h-video.js`): the picture (base64) and what it is. Sealed and
    /// written here, under the item's own file key; the item's file fields
    /// (width, height, palette, palette_w, has_thumb) change with it. Added for the web
    /// UI (v1, additive).
    SetPreview {
        id: String,
        width: u32,
        height: u32,
        #[serde(default)]
        palette: Vec<[u8; 3]>,
        /// The share of each palette colour, percent: as long as `palette`, or left out.
        #[serde(default)]
        palette_w: Vec<u8>,
        /// The picture (JPEG/PNG), base64.
        data: String,
    },
    // ---- adding
    /// A clip of a video: a new item that names the span
    /// `a`–`b` (ms, on the original's own timeline) of the video `src`, with a
    /// preview of its own. Answers `{id, existed}`: the new item, or the clip of
    /// that span that was there already (`existed`, no new record). Added for the
    /// web UI (v1, additive).
    AddClip {
        src: String,
        a: u64,
        b: u64,
        /// The frame at `a`; without one the clip has none yet (`set_preview` can add it).
        #[serde(default)]
        preview: Option<ClipPreviewArg>,
    },
    /// A frame of the video `src` as a picture of its own: an ordinary item
    /// with an original, in the video's folders and with its tags. Answers
    /// `{id, existed}` as `add_clip`. Added v1, additive.
    AddFrame {
        src: String,
        name: String,
        /// The picture (PNG/JPEG), base64.
        data: String,
    },
    Add {
        path: String,
        #[serde(default)]
        folder: Option<String>,
    },
    Upload {
        paths: Vec<String>,
        #[serde(default)]
        folder: Option<String>,
    },
    Address {
        url: String,
        #[serde(default)]
        folder: Option<String>,
    },
    ImportUrl {
        url: String,
        #[serde(default)]
        folder: Option<String>,
    },
    /// Find the PDF of a paper link item again (resolver, then its original in
    /// one commit; `cite`, name, tags and folders stay). Fails with
    /// "PDF를 찾지 못했습니다" when no PDF comes.
    RefindPdf {
        id: String,
    },
    /// A picture dragged out of a browser: the
    /// files the drag carried, the address of the link around it (`url`) and of
    /// the picture itself (`src`). Added v1, additive.
    WebDrop {
        #[serde(default)]
        files: Vec<WebFile>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        src: Option<String>,
        #[serde(default)]
        folder: Option<String>,
    },
    PasteImage {
        width: usize,
        height: usize,
        /// RGBA bytes, base64.
        rgba: String,
        #[serde(default)]
        source: Option<String>,
        #[serde(default)]
        folder: Option<String>,
    },
    Paste {
        #[serde(default)]
        folder: Option<String>,
    },
    // ---- editing
    Patch {
        item: String,
        patch: ItemPatch,
    },
    Edit {
        ids: Vec<String>,
        edit: ItemEdit,
    },
    Batch {
        req: BatchRequest,
    },
    Folder {
        name: String,
        #[serde(default)]
        parent: Option<String>,
    },
    UpdateFolder {
        id: String,
        req: FolderRequest,
    },
    DeleteFolder {
        id: String,
    },
    EmptyTrash,
    /// The entry a clip was made from (`original_of`): the item, or null when it is gone.
    OriginalOf {
        id: String,
    },
    /// Has the original of `id` a video track (`{video}`; MP4 / QuickTime only,
    /// false for the rest)? The viewer asks when a video gives no picture: the
    /// player does not say whether there was one to decode.
    VideoTrack {
        id: String,
    },
    /// The clips that would lose their original if `ids` (or, with `trash`, the whole trash) were
    /// deleted for good: `{ids, count}`.
    ClipsOf {
        #[serde(default)]
        ids: Vec<String>,
        #[serde(default)]
        trash: bool,
    },
    /// How many boards would lose a picture if `ids` (with `trash`, also the whole trash) were
    /// deleted for good: `{count}`.
    BoardsUsing {
        #[serde(default)]
        ids: Vec<String>,
        #[serde(default)]
        trash: bool,
    },
    /// A new mood board in `folder`, with the items
    /// `items` laid out in rows. Answers `{id}`.
    BoardNew {
        name: String,
        #[serde(default)]
        folder: Option<String>,
        #[serde(default)]
        items: Vec<String>,
    },
    /// Put (add or replace, each as a whole) and remove elements of the board
    /// `id`, in one commit. Answers `{changed}`.
    BoardEdit {
        id: String,
        #[serde(default)]
        put: gleanash_core::board::Elements,
        #[serde(default)]
        del: Vec<String>,
    },
    /// The elements of the board `id` and the items they show here.
    BoardGet {
        id: String,
    },
    /// The card picture this computer keeps for board `id`, drawn from the
    /// entries `refs`: `{data}` (base64, what
    /// `board_thumb_put` was given) or `{data: null}`.
    BoardThumb {
        id: String,
        #[serde(default)]
        refs: Vec<String>,
    },
    /// Keep a board's card picture (base64), sealed, on this computer only. `{ok}`.
    BoardThumbPut {
        id: String,
        #[serde(default)]
        refs: Vec<String>,
        data: String,
    },
    RenameLibrary {
        name: String,
    },
    Tidy {
        id: String,
    },
    // ---- locked folders and the library password (secrets in, never out)
    Lock {
        folder: String,
        pw: String,
    },
    Unlock {
        folder: String,
        pw: String,
    },
    Relock {
        folder: String,
    },
    RemoveLock {
        folder: String,
    },
    OldKey {
        kid: String,
        pw: String,
    },
    Password {
        old: String,
        new: String,
    },
    // ---- files out of the library
    Copy {
        ids: Vec<String>,
    },
    Export {
        ids: Vec<String>,
        dir: String,
    },
    OpenExternal {
        id: String,
    },
    /// A web address in the default browser (the app window never navigates to links): what the page's
    /// `webUrl` takes (`http://` or `https://`, `backend::open_web`), nothing else.
    OpenUrl {
        url: String,
    },
    /// The decrypted temp copies that exist: no path.
    PlainCopies,
    /// Remove every copy now (what another app has open stays: `left`).
    PlainCopiesClear,
    /// What to do with a file another app saved among the copies: `id` is the
    /// line's id from `plain_copies`; `action` is `add` (to the library, into the folder of the item it was
    /// made from), `export` (into `dir`, a folder the person chose) or `discard`.
    PlainCopyKeep {
        id: String,
        action: String,
        #[serde(default)]
        dir: Option<String>,
    },
    // ---- devices, sync, settings
    Devices,
    RenameDevice {
        name: String,
    },
    /// Make this device an archive or a cache, where the person chooses it ([`Options::roles`]; elsewhere the command
    /// does not exist: `unknown_command`).
    SetRole {
        role: Role,
    },
    CompareAgain,
    /// What this device stores: `{thumb, original, onlyHere}`, in bytes of the sealed files.
    CacheUsage,
    /// On a cache: let go of the originals that could come again from an archive; `dry`: only say how many. `{count, bytes}`;
    /// `not_ready` while the sync engine, which knows, does not run.
    CacheClear {
        #[serde(default)]
        dry: bool,
    },
    /// Free bytes on the volume that holds `dir` (the nearest existing parent
    /// when it is not there yet); `free` is null when it cannot be told.
    /// No library needs to be open (the connect screen asks before one is).
    DiskFree {
        dir: String,
    },
    SyncStatus,
    Settings,
    SetSettings {
        #[serde(flatten)]
        patch: SettingsPatch,
    },
    /// What a pairing code asks first: `{password, restored}`.
    PairNeeds,
    PairOffer {
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        restored: bool,
    },
    PairCancel,
    // ---- membership (§13)
    Members,
    Disconnect {
        member: String,
        #[serde(default)]
        cascade: Option<bool>,
    },
    /// Remove exactly these members (never this device) with one rekey: what a
    /// confirmation named, for several devices at once (their cascades, or the
    /// temporary devices). One at a time would
    /// raise the key epoch once per device (v1, additive).
    DisconnectMembers {
        members: Vec<String>,
    },
    /// Who `disconnect` with the same fields would remove (the confirmation
    /// names them before anything happens). Added for the web UI (v1, additive).
    RemovalTargets {
        member: String,
        #[serde(default)]
        cascade: Option<bool>,
    },
    Repair {
        code: String,
        #[serde(default)]
        relay: Option<String>,
    },
    KeepBranch,
    /// The user's answer at a contested epoch (`member_state.contested`):
    /// follow the side `doc` of the epoch with id `at`.
    ContestAnswer {
        at: String,
        doc: String,
    },
    MemberState,
    Wipe,
    // ---- "erase Gleanash from this PC" (erase.rs)
    /// What the erase screen shows: the library folder and its size, the risk of deleting it, the exe.
    EraseInfo,
    /// Erase: close the library, delete the library folder when `library`, the remembered keys and the decrypted
    /// temp files, then start the helper (`--erase`) that deletes the app data, the window profile and, when `exe`,
    /// the exe once this process has ended. The host ends the program after the answer.
    Erase {
        #[serde(default)]
        library: bool,
        #[serde(default)]
        exe: bool,
    },
    // ---- data safety (safety.rs, backup.rs)
    /// Out of space / read-only state.
    Space,
    /// "최근 삭제": records that died here within 30 days.
    RecentlyDeleted,
    RestoreDeleted {
        ids: Vec<String>,
    },
    ForgetDeleted {
        ids: Vec<String>,
    },
    /// The backup settings and the last result.
    Backup,
    SetBackup {
        dest: String,
        every: String,
        /// The scrapbook password, to put the backup key under it (additive).
        #[serde(default)]
        password: Option<String>,
    },
    /// Back up now (a long job: answers when done). `password`: as in `set_backup`.
    BackupNow {
        #[serde(default)]
        password: Option<String>,
    },
    /// Pin (`pinned`: kept whatever its age, until released) or release the dated copy of `day`
    /// (`YYYY-MM-DD`) in the backup folder.
    BackupPin {
        day: String,
        pinned: bool,
    },
    /// The dated copies of this library in its backup folder, newest first: `[{day, docs, pinned, until, at}]`
    /// No folder or no backup there yet: `[]`.
    BackupGenerations,
    /// What the backup folder `backup` holds, opened with `password` (no library needs to be open): `{lib, name, gens,
    /// legacy, opened, probe}`, written nowhere. The first step of "백업으로 새 스크랩북 만들기".
    BackupProbe {
        backup: String,
        password: String,
    },
    /// A new library in the empty folder `dir` made from a backup (of either format), then open
    /// `password` opens the backup; the new library has
    /// `new_password`, or the same. `day`: the generation (`YYYY-MM-DD`), the newest by default.
    NewLibraryFromBackup {
        backup: String,
        #[serde(default)]
        day: Option<String>,
        password: String,
        dir: String,
        #[serde(default)]
        new_password: Option<String>,
    },
    /// A new library in the empty folder `dir` made from the open one, then open (the old one is closed
    /// and left as it is).
    MoveToNewLibrary {
        dir: String,
        #[serde(default)]
        new_password: Option<String>,
    },
    /// What `move_to_new_library` would carry: counts, and the originals only other devices hold.
    MoveToNewLibraryProbe,
    /// Items whose original is on no device this one knows of (A15).
    MissingOriginals,
    /// "이 날짜로 되돌리기", the preview: what restoring the backup generation of `day` (`YYYY-MM-DD`) would do
    /// `password`: the scrapbook password, when this device does not hold the
    /// generation's backup key.
    RestorePlan {
        day: String,
        #[serde(default)]
        password: Option<String>,
    },
    /// Restore the library to the generation of `day` (a long job: answers when done; events `restore`).
    RestoreTo {
        day: String,
        #[serde(default)]
        password: Option<String>,
    },
    /// "백업에서 원본 채우기": put in the originals this device lacks from the backup folder (a long job; events `restore`).
    FillOriginals {
        #[serde(default)]
        day: Option<String>,
        #[serde(default)]
        password: Option<String>,
    },
    /// A diagnostic: of the library's MP4 / QuickTime
    /// originals held here, how many keep their `moov` box before the media data and
    /// how many after it. Reads only the top-level box headers; the answer is counts,
    /// shares and a size-class table, with no item id, name or content.
    MoovSurvey,
    // ---- importing from Eagle (desktop only)
    /// What an import of this Eagle `.library` folder would bring.
    EagleProbe {
        path: String,
    },
    /// Import it (a long job: answers when done; events `import`).
    EagleImport {
        path: String,
        #[serde(flatten)]
        options: crate::eagle::Options,
    },
    /// Stop a running import between two items (what was done is kept).
    EagleCancel,
    // ---- exporting and importing other formats (desktop only)
    /// What `export_library` would write.
    ExportProbe {
        #[serde(flatten)]
        options: crate::export::ExportOptions,
    },
    /// Export the whole library into the folder `dir` (a long job: answers
    /// when done; events `export`).
    ExportLibrary {
        dir: String,
        #[serde(flatten)]
        options: crate::export::ExportOptions,
    },
    /// Stop a running export (nothing is kept: its `.part` is removed).
    ExportCancel,
    /// What an import of this plain folder would bring.
    FolderProbe {
        path: String,
    },
    FolderImport {
        path: String,
        #[serde(flatten)]
        options: crate::folder_import::Options,
    },
    /// What kind of archive a file is, before any password: `encrypted` (E3a), `plain` (E3b, no password) or
    /// `legacy` (the first format, opened with the library's password).
    ArchiveHead {
        path: String,
    },
    /// Open an archive with its password and count what it holds (`password` is not needed for a plain one).
    ArchiveProbe {
        path: String,
        #[serde(default)]
        password: String,
    },
    /// The archive's items into the open library as new items.
    ArchiveImport {
        path: String,
        #[serde(default)]
        password: String,
        #[serde(flatten)]
        options: crate::archive::ImportOptions,
    },
    /// A new library in the empty folder `dir` made from the archive, then open:
    /// the same items (E3b: with new file keys), a new library id, a new device. The new library's password
    /// is `new_password`; without one, the archive's (E3a) or the library's (the first format); a plain archive
    /// has none, so one is needed.
    ArchiveOpen {
        path: String,
        #[serde(default)]
        password: String,
        dir: String,
        #[serde(default)]
        new_password: Option<String>,
    },
    /// Stop a running import of any kind (`eagle_cancel` too).
    ImportCancel,
    // ---- the app's own update (docs/DESKTOP_UPDATE.md; src/update.rs)
    /// The update status (the `update` event's `status`).
    UpdateStatus,
    /// Check now, whatever the setting says; answers the status at once, the result comes as `update` events.
    UpdateCheck,
    /// "Check for new versions automatically" on or off; answers the status.
    UpdateSetAuto { auto: bool },
    /// Swap the downloaded exe in and restart (`ready`, or `error` with a file waiting). Waits for
    /// what the person started (an import, an export, a backup); `force` cancels what can be cancelled.
    UpdateApply {
        #[serde(default)]
        force: bool,
    },
    /// The page showed the `updated` / `rolled_back` notice of the status: forget it.
    UpdateAck,
}

/// A refused command: a stable `code` and a message for the person (in the
/// interface language).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    /// `not_yet` and `part_changed` (an original that is still arriving): the
    /// generation of its partial file the answer belongs to
    /// ([`gleanash_store::PartState::generation`]). On the wire: `generation`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

/// One item of a drag out that the receiver gets as a file promise ([`Control::drag_promises`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragPromise {
    pub id: String,
    /// The promised file's name (what the receiver shows and writes).
    pub file_name: String,
    /// The original's extension (`webloc` for a link): the host derives the file type from it.
    pub ext: String,
    /// A link item's address: also offered as a plain URL.
    pub url: Option<String>,
}

/// `dest`, or when a non-empty file is there already the next free `name 2.ext` beside it (Finder's rule).
fn free_destination(dest: &Path) -> PathBuf {
    let taken = |p: &Path| std::fs::metadata(p).map(|m| m.len() > 0 || m.is_dir()).unwrap_or(false);
    if !taken(dest) {
        return dest.to_path_buf();
    }
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    (2..10_000).map(|n| dest.with_file_name(format!("{stem} {n}{ext}"))).find(|p| !p.exists()).unwrap_or_else(|| dest.to_path_buf())
}

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Error {
        Error { code, message: message.into(), generation: None }
    }
    /// The bytes asked for are not here yet (an original still arriving: only
    /// segments that passed their tags are readable); try again when more
    /// arrived, with the same `generation`.
    pub fn not_yet(generation: u64) -> Error {
        Error { code: "not_yet", message: tr("아직 받지 못한 부분입니다").into(), generation: Some(generation) }
    }
    /// The partial file this stream read was discarded or restarted: start
    /// the request over (the original may be in place now).
    pub fn part_changed(generation: u64) -> Error {
        Error { code: "part_changed", message: tr("원본을 다시 받는 중입니다").into(), generation: Some(generation) }
    }
    fn failed(message: String) -> Error {
        Error::new("failed", message)
    }
}

pub type Answer = Result<Value, Error>;

fn is_false(b: &bool) -> bool {
    !*b
}

// ---------------------------------------------------------------- events

/// What happens without being asked. On the wire `{"v":1,"ev":"library",…}`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Event {
    /// The library changed: `items` were added or changed (as `item` shows
    /// them), `removed` went away, `replaced` [old, new] are shown under
    /// another id now (equal content merged). `full`: everything changed,
    /// pages must be fetched again. `rev` grows with every change; `list`
    /// answers carry the `rev` they were made from.
    Library { rev: u64, full: bool, items: Vec<Value>, removed: Vec<String>, replaced: Vec<(String, String)>, name: String, folders: Vec<Value> },
    /// Sync state (`sync_status`'s answer).
    Sync { status: Value },
    /// Something to tell the person once.
    Notice { text: String },
    /// The result of a change started by the window (hosted mode).
    Changed { ok: bool, text: String },
    /// A preview or original arrived (or a damaged one was dropped): read it again.
    Blob { id: String },
    /// A preview is not here; it was asked from the connected devices.
    PreviewRemote { id: String },
    /// An original is on its way (`fetch_original`). `partial`: its front can
    /// already be streamed (`/o/<id>`): the part
    /// publishes its total. Left out when false.
    OriginalWait { id: String, text: String, #[serde(skip_serializing_if = "is_false")] partial: bool },
    /// A long job's progress ("" = done).
    Progress { text: String },
    /// Progress of `restore_to` and `fill_originals`: `phase` "backup" (the state before is saved) | "records" |
    /// "originals" | "previews" | "done", `done` of `total`.
    Restore { phase: String, done: usize, total: usize },
    /// `build_down` (additive): the pairing room on the build relay is not up, so the code alone does not work.
    PairCode { code: String, link: String, seconds: u64, #[serde(default)] build_down: bool },
    PairDone { name: String },
    PairFailed { error: String },
    Opened { name: String },
    Closed,
    /// An Eagle import's progress: `phase` "folders" | "items" | "done",
    /// `done` of `total` entries, and the counts so far.
    Import { phase: String, done: usize, total: usize, added: usize, merged: usize, skipped: usize, failed: usize },
    /// An export's progress: `phase` "items" | "verify" | "done", `done` of
    /// `total` items (the archive: originals), bytes written.
    Export { phase: String, done: usize, total: usize, bytes: u64 },
    /// The update status changed (`update_status`'s answer).
    Update { status: Value },
    /// The decrypted temp copies changed: `n` copies
    /// of ours, `pending` of them kept because another app has the file open
    /// (tried again every minute), `foreign` files that another app saved
    /// there (kept, never deleted by the app). Added (v1, additive).
    PlainCopies { n: usize, pending: usize, foreign: usize },
}

// ---------------------------------------------------------------- streams

//// A decrypted preview or an opened original. Previews are held in memory;
/// an original is opened for ranged reads (docs/FILE_FORMAT.md): a range
/// decrypts only the segments covering it, nothing of it is kept but the
/// last segment read. Never written to disk.
#[derive(Clone)]
pub struct Blob {
    pub id: String,
    pub which: Which,
    pub mime: String,
    src: Src,
}

#[derive(Clone)]
enum Src {
    Mem(Arc<Vec<u8>>),
    /// The opened file, the record it belongs to, the session (to put a
    /// damaged file aside and fetch it again).
    File(Arc<FileReader>, String, Weak<Session>),
    /// An original still arriving: the file opened over its verified prefix
    /// (and the memory ranges fetched ahead), the reader (for how much of it
    /// that is now), the record it is a part of and the session (to ask for
    /// ranges). Never cached.
    Part(Arc<FileReader>, Arc<gleanash_store::PartReader>, String, Weak<Session>),
}

impl Blob {
    pub fn len(&self) -> u64 {
        match &self.src {
            Src::Mem(d) => d.len() as u64,
            Src::File(r, _, _) | Src::Part(r, ..) => r.len(),
        }
    }
    /// An original that is still arriving: only part of it reads, `all()` does
    /// not, and a range may be answered short or with `not_yet`.
    pub fn is_partial(&self) -> bool {
        matches!(self.src, Src::Part(..))
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Plaintext bytes `start..end` (exclusive).
    fn read(&self, start: u64, end: u64) -> Result<Chunk, Error> {
        let total = self.len();
        let data = match &self.src {
            Src::Mem(d) => return Ok(Chunk { start, end, total, mime: self.mime.clone(), data: d.clone(), off: start as usize }),
            Src::File(r, rec, s) => r.read_range(start, end - start).map_err(|e| match s.upgrade() {
                Some(s) => Error::failed(s.file_failed(rec, self.which.kind(), e)),
                None => Error::failed(e.to_string()),
            })?,
            // A part is not a held file: nothing is put aside or fetched again
            // when it fails, and a tag that failed is only an error here.
            Src::Part(r, p, ..) => match r.read_range(start, end - start) {
                Ok(d) => d,
                // A range fetched ahead that does not open (damaged, or not this file's):
                // no byte of it is used, nothing is put aside (it is not a held file), nothing
                // more is asked; the player waits for the main download, as without ranges.
                Err(e) if e.not_authentic() => {
                    p.share().range_discard(p.tag(), "unauthentic");
                    return Err(Error::not_yet(p.generation()));
                }
                Err(e) => return Err(part_failed(e)),
            },
        };
        Ok(Chunk { start, end, total, mime: self.mime.clone(), data: Arc::new(data), off: 0 })
    }
    /// Bytes `start..=end` (HTTP `Range: bytes=start-end`; `end` None: to the
    /// end), at most `MAX_CHUNK` of them. Out of range: `Err` (416).
    pub fn range(&self, start: u64, end: Option<u64>) -> Result<Chunk, Error> {
        let total = self.len();
        if start >= total {
            return Err(Error::new("range", format!("{start} >= {total}")));
        }
        let mut last = end.unwrap_or(total - 1).min(total - 1).min(start + MAX_CHUNK - 1);
        if let Src::Part(r, p, record, s) = &self.src {
            // Only what is verified (the front, or ranges fetched ahead and
            // opened segment by segment): a range that starts beyond it waits
            // (`not_yet`, after asking for it), one that reaches beyond it is
            // answered short.
            let ready = part_avail(r, p, start, last)?;
            if ready <= start {
                if let (Some(g), Some(s)) = (r.geometry(), s.upgrade()) {
                    s.ask_part_range(record, p, g, start / g.seg_size());
                }
                return Err(Error::not_yet(p.generation()));
            }
            last = last.min(ready - 1);
        }
        if last < start {
            return Err(Error::new("range", format!("{start}-{last}")));
        }
        self.read(start, last + 1)
    }
    /// Exactly the `n` bytes at `off` (inside the file), in as many pieces as
    /// `range` answers. An original still arriving is `not_yet` until all of
    /// them read (what is missing is asked for).
    fn exact(&self, off: u64, n: u64) -> Result<Vec<u8>, Error> {
        let mut out = Vec::with_capacity(n as usize);
        while (out.len() as u64) < n {
            let c = self.range(off + out.len() as u64, Some(off + n - 1))?;
            out.extend_from_slice(c.bytes());
        }
        Ok(out)
    }
    /// The whole file (decrypted into memory: for pictures; videos are read
    /// in ranges). An original still arriving has no whole: `not_yet`.
    pub fn all(&self) -> Result<Chunk, Error> {
        if let Src::Part(_, p, ..) = &self.src {
            return Err(Error::not_yet(p.generation()));
        }
        self.read(0, self.len())
    }
    /// Bytes held for this blob: a preview's, a legacy original's
    /// plaintext, or the one cached segment of a segmented original.
    fn held(&self) -> usize {
        match &self.src {
            Src::Mem(d) => d.len(),
            Src::Part(..) => 0,
            Src::File(r, _, _) => match r.geometry() {
                Some(g) => (g.seg_size() as usize).min(r.len() as usize),
                None => r.len() as usize,
            },
        }
    }
}

/// An error from reading the part of an original that is still arriving.
fn part_failed(e: gleanash_fileseal::Error) -> Error {
    let part = match &e {
        gleanash_fileseal::Error::Io(io) => gleanash_store::part_error(io),
        _ => None,
    };
    match part {
        Some(gleanash_store::PartError::NotYet { generation, .. }) => Error::not_yet(generation),
        Some(gleanash_store::PartError::Changed { generation }) => Error::part_changed(generation),
        None => Error::failed(e.to_string()),
    }
}

/// Where the plaintext that reads now ends, for a range that starts at
/// `start` (and wants up to `last`, inclusive): the end of the last whole
/// segment, from the one holding `start` on, that is either inside the
/// verified prefix (never the last segment of the file from there: it is
/// checked as the last only when everything arrived, and then reads from the
/// placed file) or all in this playback's memory ranges (any segment, the last
/// included: the opener checks its position and last flag). `start` or less:
/// nothing reads there yet.
fn part_avail(r: &FileReader, p: &gleanash_store::PartReader, start: u64, last: u64) -> Result<u64, Error> {
    let sealed = p.readable().map_err(|e| match gleanash_store::part_error(&e) {
        Some(gleanash_store::PartError::Changed { generation }) => Error::part_changed(generation),
        _ => Error::failed(e.to_string()),
    })?;
    let Some(g) = r.geometry() else { return Ok(0) };
    let (s, tag) = (g.seg_size(), gleanash_fileseal::TAG_LEN as u64);
    let (mut i, mut end) = (start / s, start);
    while i < g.segments && end <= last {
        let (off, n) = (g.segment_offset(i), g.segment_plain_len(i) + tag);
        let in_front = i + 1 < g.segments && off + n <= sealed;
        if !in_front && !p.can_read(off, n) {
            break;
        }
        end = i * s + g.segment_plain_len(i);
        i += 1;
    }
    Ok(end)
}

/// A piece of a [`Blob`]: `bytes()` are `start..end` of `total`.
#[derive(Clone)]
pub struct Chunk {
    pub start: u64,
    pub end: u64,
    pub total: u64,
    pub mime: String,
    data: Arc<Vec<u8>>,
    off: usize,
}

impl Chunk {
    pub fn bytes(&self) -> &[u8] {
        &self.data[self.off..self.off + (self.end - self.start) as usize]
    }
    /// A part of the file, not all of it (HTTP 206).
    pub fn partial(&self) -> bool {
        self.start > 0 || self.end < self.total
    }
}

/// Opened originals (a file handle and one segment each; legacy files
/// decrypted whole), most recently used last.
#[derive(Default)]
struct BlobCache {
    items: Vec<((String, Which), Blob)>,
    bytes: usize,
    /// What `moov::scan` found, by entry id (`Control::moov_found`): the box
    /// types to hide and whether there is a video track. Dropped with the opened
    /// file (a changed or gone item, a closed library).
    lhvc: HashMap<String, (Arc<Vec<u64>>, bool)>,
    /// Counts the drops: what was read before one is not remembered after it.
    drops: u64,
}

/// Opened originals kept at most.
const OPEN_ORIGINALS: usize = 8;

impl BlobCache {
    fn get(&mut self, k: &(String, Which)) -> Option<Blob> {
        let i = self.items.iter().position(|(x, _)| x == k)?;
        let e = self.items.remove(i);
        let b = e.1.clone();
        self.items.push(e);
        Some(b)
    }
    fn put(&mut self, k: (String, Which), b: Blob) {
        self.close_id(&k.0);
        self.bytes += b.held();
        self.items.push((k, b));
        while (self.bytes > ORIGINAL_CACHE || self.items.len() > OPEN_ORIGINALS) && self.items.len() > 1 {
            let (_, old) = self.items.remove(0);
            self.bytes -= old.held();
        }
    }
    /// The entry changed or is gone: its opened files and what was read of them.
    fn drop_id(&mut self, id: &str) {
        self.close_id(id);
        self.lhvc.remove(id);
        self.drops += 1;
    }
    fn close_id(&mut self, id: &str) {
        let bytes = &mut self.bytes;
        self.items.retain(|((x, _), b)| {
            let keep = x != id;
            if !keep {
                *bytes -= b.held();
            }
            keep
        });
    }
    fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
        self.lhvc.clear();
        self.drops += 1;
    }
}

// ---------------------------------------------------------------- the model

/// The library as the clients see it, kept from the session's replies.
#[derive(Default)]
struct Model {
    lib: Library,
    rev: u64,
    loaded: bool,
    info: Info,
    peers: PeerStatus,
    counts: Option<(u64, Arc<Counts>)>,
    /// The last lists asked for, by query, at one rev.
    lists: Vec<(Query, u64, Arc<Vec<usize>>)>,
}

impl Model {
    fn counts(&mut self) -> Arc<Counts> {
        match &self.counts {
            Some((r, c)) if *r == self.rev => c.clone(),
            _ => {
                let c = Arc::new(Counts::of(&self.lib));
                self.counts = Some((self.rev, c.clone()));
                c
            }
        }
    }
    fn list(&mut self, q: &Query) -> Arc<Vec<usize>> {
        if q.view == crate::listing::View::OnlyHere {
            // It changes with the sync status, not with the library: not kept.
            let here = self.peers.only_here.as_ref().map(|o| &o.ids);
            let mut l = select(&self.lib, q);
            l.retain(|i| here.is_some_and(|h| self.lib.items[*i].records().iter().any(|r| h.contains(r))));
            return Arc::new(l);
        }
        if let Some((_, _, l)) = self.lists.iter().find(|(x, r, _)| x == q && *r == self.rev) {
            return l.clone();
        }
        let l = Arc::new(select(&self.lib, q));
        self.lists.retain(|(_, r, _)| *r == self.rev);
        if self.lists.len() >= 4 {
            self.lists.remove(0);
        }
        self.lists.push((q.clone(), self.rev, l.clone()));
        l
    }
    /// An item as clients see it: no file key; `file` says whether it has an
    /// original of its own (a clip has none: it names a span of another item's,
    /// in `clip`), `pending` an address-only item not downloaded yet.
    fn item(&self, it: &Item) -> Value {
        let mut v = serde_json::to_value(it).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.remove("fk");
            o.insert("file".into(), json!(it.has_original()));
            o.insert("pending".into(), json!(it.fk.is_empty() && !it.url.is_empty()));
            o.insert("vault".into(), json!(it.vault));
            if let Some(n) = self.info.siblings.get(&it.id) {
                o.insert("siblings".into(), json!(n));
            }
        }
        v
    }
    fn folder(&self, f: &Folder) -> Value {
        json!({"id": f.id, "name": f.name, "parent": f.parent, "color": f.color, "created": f.created,
               "locked": f.lock.is_some(), "open": self.info.unlocked.contains(&f.id)})
    }
    fn folders(&self) -> Vec<Value> {
        self.lib.folders.iter().map(|f| self.folder(f)).collect()
    }
}

/// The codes of a refused board command (docs/DESKTOP_IPC.md).
fn board_error(e: crate::session::BoardFail) -> Error {
    use gleanash_core::board::BoardError as B;
    match e {
        crate::session::BoardFail::Board(b) => {
            let code = match b {
                B::NoBoard => "not_found",
                B::Locked => "board_locked",
                B::Full | B::TooBig => "board_full",
                _ => "bad_request",
            };
            Error::new(code, b.to_string())
        }
        crate::session::BoardFail::Other(m) => Error::failed(m),
    }
}

fn peers_json(p: &PeerStatus) -> Value {
    json!({
        "running": p.running, "relay": p.relay, "role": p.role,
        "peers": p.peers.iter().map(|x| json!({"device": x.device, "name": x.name, "kind": x.kind, "role": x.role, "direct": x.direct, "sync": x.sync})).collect::<Vec<_>>(),
        "local_only": p.local_only.len(), "sole_archive": p.sole_archive,
        "transfers": p.transfers.iter().map(|t| json!({"id": t.id, "name": t.name, "original": t.original, "out": t.out, "device": t.device, "done": t.done, "total": t.total})).collect::<Vec<_>>(),
        "wanted": p.wanted, "parked": p.parked, "error": p.last_error, "diverged": p.diverged, "syncing": p.syncing(),
        "removed_by": p.removed_by, "outvoted": p.outvoted, "waiting": p.waiting, "lost_branch": p.lost_branch, "unknown": p.unknown, "rekeying": p.rekeying, "contested": p.contested,
        "originals_missing": {"count": p.originals_missing.count, "bytes": p.originals_missing.bytes, "partial": p.originals_missing.partial,
            "locked": p.originals_missing.locked, "locked_receiving": p.originals_missing.locked_receiving},
        "only_here": p.only_here.as_ref().map(|o| json!({"ids": o.ids, "originals": o.ids.len(), "bytes": o.bytes, "oldest": o.oldest, "edits": o.edits, "addresses": o.addresses,
            "writes": o.writes, "blocked": {"n": o.blocked.0, "bytes": o.blocked.1}, "recheck": o.recheck})),
        "relay_cap": p.relay_cap.map(|(code, at)| json!({"code": code, "at": at})),
        "relay_resting": p.relay_resting,
    })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn sniff_mime(b: &[u8]) -> &'static str {
    if b.starts_with(&[0xff, 0xd8]) {
        "image/jpeg"
    } else if b.starts_with(b"\x89PNG") {
        "image/png"
    } else {
        "application/octet-stream"
    }
}

// ---------------------------------------------------------------- the dispatcher

/// How an owned dispatcher runs.
#[derive(Clone, Debug)]
pub struct Options {
    /// The app data folder (settings, membership, sync state).
    pub app: PathBuf,
    /// Start the sync engine for an opened library.
    pub sync: bool,
    /// Use DPAPI ("open automatically on this Windows account").
    pub dpapi: bool,
    /// Relay supplied at startup, ahead of the profile's default.
    pub relay: Option<String>,
    /// The person chooses whether this device is an archive or a cache: `create` and `join` take the `role`, and
    /// `set_role` changes it (the iPhone app). Off on the desktop, which is always an archive.
    pub roles: bool,
}

struct Lib {
    session: Option<Arc<Session>>,
    /// A folder whose password is being asked.
    locked: Option<Locked>,
    /// What a pairing code brought, while the password is typed again.
    joined: Option<(String, JoinOffer)>,
    error: String,
    /// The open library is the demo: its temporary folder (deleted on close).
    demo: Option<PathBuf>,
}

/// Progress events at most every 150 ms, and at every change of phase.
struct Throttle(Mutex<(std::time::Instant, String)>);

impl Default for Throttle {
    fn default() -> Throttle {
        Throttle(Mutex::new((std::time::Instant::now(), String::new())))
    }
}

impl Throttle {
    fn due(&self, phase: &str) -> bool {
        let mut l = lock(&self.0);
        if l.1 == phase && l.0.elapsed().as_millis() < 150 {
            return false;
        }
        *l = (std::time::Instant::now(), phase.to_string());
        true
    }
}

/// A restore that did not run: `blocked` (a device that overwrote records is still connected, a disconnect is
/// still followed, or the generation is today's), `wrong_password`, `password_needed`, else `failed`.
fn restore_err(e: crate::restore::RestoreError) -> Error {
    use crate::restore::RestoreError;
    match e {
        RestoreError::Blocked(b) => Error::new("blocked", b.text),
        RestoreError::Msg(m) if m == crate::restore::text_wrong_password() => Error::new("wrong_password", m),
        RestoreError::Msg(m) if m == crate::restore::text_password_needed() => Error::new("password_needed", m),
        RestoreError::Msg(m) => Error::failed(m),
    }
}

/// An archive's wrong password is `wrong_password` (as `open`'s).
/// What `new_library` makes the new library from.
enum NewFrom {
    Backup { backup: String, day: Option<String>, password: String },
    Open,
    Archive { path: String, password: String },
}

fn archive_err(e: String) -> Error {
    if e == tr("비밀번호가 틀렸습니다") {
        Error::new("wrong_password", e)
    } else {
        Error::new("bad_request", e)
    }
}

/// Where a drag out ended: nowhere (cancelled, dropped on our window, failed), on the shell (Explorer: a folder
/// window or the desktop copies the file), or on another app (which may keep referencing the file).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DragTarget {
    #[default]
    None,
    Shell,
    App,
}

impl DragTarget {
    /// The event's name (`null` for no drop outside).
    pub fn as_str(self) -> Option<&'static str> {
        match self {
            DragTarget::None => None,
            DragTarget::Shell => Some("shell"),
            DragTarget::App => Some("app"),
        }
    }
}

/// What [`Control::drag_done`] did: the clear report and how many files were kept (app drop with the keep
/// folder setting on).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DragDone {
    pub report: Report,
    pub kept: usize,
}

/// Windows: dragging out writes plain files that an app may keep referencing (macOS hands out file promises).
pub fn drag_keep_supported() -> bool {
    cfg!(windows)
}

/// The default folder for kept dragged-out files: `%USERPROFILE%\Pictures\Gleanash`, based on the system's
/// known Pictures folder (`FOLDERID_Pictures`). `None` when the system cannot tell where it is.
pub fn drag_keep_default() -> Option<String> {
    dirs::picture_dir().or_else(|| dirs::home_dir().map(|h| h.join("Pictures"))).map(|d| d.join("Gleanash").display().to_string())
}

/// Check a keep folder and make it if it is missing: an absolute path to a directory the app can write a file in.
fn check_keep_dir(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(tr("폴더를 찾을 수 없습니다").into());
    }
    let given = PathBuf::from(raw);
    if !given.is_absolute() {
        return Err(trf!("끌어낸 파일 보관 폴더로 쓸 수 없습니다: {0}", raw));
    }
    let path: PathBuf = given.components().collect();
    std::fs::create_dir_all(&path).map_err(|e| trf!("끌어낸 파일 보관 폴더로 쓸 수 없습니다: {0}", e))?;
    if !path.is_dir() {
        return Err(trf!("끌어낸 파일 보관 폴더로 쓸 수 없습니다: {0}", path.display()));
    }
    let probe = path.join(format!(".gleanash-write-{}.tmp", gleanash_store::new_id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = std::fs::remove_file(&probe);
            Ok(path)
        }
        Err(e) => Err(trf!("끌어낸 파일 보관 폴더로 쓸 수 없습니다: {0}", e)),
    }
}

pub struct Control {
    me: Weak<Control>,
    opts: Options,
    cfg: Mutex<Config>,
    lib: Mutex<Lib>,
    model: RwLock<Model>,
    subs: Mutex<Vec<Sender<Event>>>,
    blobs: Mutex<BlobCache>,
    /// One original decrypted at a time (two range requests for a file not
    /// cached yet do not both decrypt it).
    decrypting: Mutex<()>,
    offer: Mutex<Option<OfferUi>>,
    pair_said: Mutex<String>,
    /// `&r=…&m=…` of the offer on screen's link (empty on the build relay).
    pair_extra: Mutex<String>,
    /// The relay this build's web app uses: the one given at startup, else the built-in
    /// one. A library elsewhere puts `r` in its link and may also open a room here.
    build_relay: String,
    /// The cancel switch of the Eagle import running (one at a time).
    importing: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>,
    /// The check and download of the app's own update (off in a build without update values).
    update: Arc<Updater>,
    /// Long jobs of the person that cannot be cancelled (a backup, a restore): `update_apply` waits for them.
    user_jobs: AtomicUsize,
    /// What the host program does for `update_apply` (see [`Control::set_update_shell`]).
    update_shell: Mutex<Option<UpdateShell>>,
    /// When the decrypted temp copies go.
    plain: Plain,
}

/// The times of the temp copies' rules (milliseconds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlainTiming {
    /// The timer's interval: copies another app has open count as used, unused ones expire, put-off removals are
    /// tried again. 0: no timer thread (a test calls [`Control::plain_tick`] itself).
    pub tick_ms: u64,
    /// An `open` or `drag` copy goes when it was not used for this long.
    pub idle_ms: u64,
    /// A `drag` copy made by `prepare_drag` goes when no `drag_out` came within this time.
    pub prepare_ms: u64,
    /// The `copy` copies go this long after the clipboard stopped holding them (a paste that Explorer is still
    /// making can finish).
    pub clip_ms: u64,
}

impl Default for PlainTiming {
    fn default() -> PlainTiming {
        PlainTiming { tick_ms: 60_000, idle_ms: 15 * 60_000, prepare_ms: 30_000, clip_ms: 60_000 }
    }
}

/// What the dispatcher knows about the OS clipboard.
struct Clip {
    /// The clipboard's change counter right after our last copy. `None`: the clipboard does not hold what we
    /// copied (never copied, or another app replaced it), or there is no counter on this system.
    ours: Option<u32>,
    /// Copy jobs running: the changes they make themselves are not another app's.
    copying: usize,
    /// Planned removals of `copy` copies: (when, cutoff): the copies last used before `cutoff` go at that time.
    /// A copy made again after the clipboard changed was used after the cutoff and stays.
    due: Vec<(u64, u64)>,
    /// Reads the counter (replaced by tests).
    probe: Box<dyn Fn() -> Option<u32> + Send + Sync>,
}

/// Is the clipboard no longer what we copied? Then it is not ours any more and the `copy` copies are planned to
/// go (`ms` from `now`). True when that was just decided. Nothing happens while a copy job writes.
fn clip_check(cl: &mut Clip, now: u64, ms: u64) -> bool {
    if cl.copying > 0 {
        return false;
    }
    let Some(ours) = cl.ours else { return false };
    match (cl.probe)() {
        Some(cur) if cur != ours => {
            cl.ours = None;
            cl.due.push((now + ms, now));
            true
        }
        _ => false,
    }
}

/// A `copy` job in progress ([`Control::clip_copy_begin`]); `end` it when it is done.
struct ClipCopy<'a> {
    c: &'a Control,
    t0: u64,
    writes: u64,
    done: bool,
}

impl ClipCopy<'_> {
    /// The job ended: whether it wrote, and the counter right after, come from [`crate::clip::last_write`].
    fn end(self) {
        let (n, seq) = crate::clip::last_write();
        let wrote = if n != self.writes { seq } else { None };
        self.finish(wrote);
    }

    /// The job ended; `wrote`: the clipboard counter right after what it put there (`None`: nothing, or no counter).
    fn finish(mut self, wrote: Option<u32>) {
        self.done = true;
        self.c.clip_copy_end(self.t0, wrote);
    }
}

impl Drop for ClipCopy<'_> {
    fn drop(&mut self) {
        // The job went wrong (a panic): the clipboard is not looked after, but the changes of others count again.
        if !self.done {
            self.c.clip_copy_end(self.t0, None);
        }
    }
}

/// The dispatcher's state for the temp copies.
struct Plain {
    pc: Arc<PlainCopies>,
    timing: Mutex<PlainTiming>,
    /// `prepare_drag`s that no `drag_out` followed yet: the items they made a copy of, and when those go.
    preps: Mutex<Vec<(Vec<String>, u64)>>,
    /// Items whose `drag` copy is in a drag that has not ended yet (`drag_files` .. `drag_done`). Like a prepared one, such a
    /// copy is not counted for the person (no line, no first-time toast): it was not opened, copied or dropped anywhere yet.
    dragging: Mutex<std::collections::HashSet<String>>,
    /// The copies of the last `plain_copies` event (path, pending, foreign, not counted).
    last: Mutex<Vec<(PathBuf, bool, bool, bool)>>,
    /// The OS clipboard and what is planned for the `copy` copies when it changes.
    clip: Mutex<Clip>,
    /// The timer thread runs.
    running: AtomicBool,
    /// The library's sync said this device was disconnected (its copies went once).
    removed: AtomicBool,
    /// Wakes the timer thread early (a `prepare_drag` came), and when this dispatcher ends.
    wake: Arc<(Mutex<bool>, Condvar)>,
}

/// The host program's part of an update: asked when the swap is made and done.
struct UpdateShell {
    /// The window is not shown.
    background: Box<dyn Fn() -> bool + Send + Sync>,
    /// Close for good and end the process (the library is closed cleanly on the way).
    exit: Box<dyn Fn() + Send + Sync>,
}

/// `Control` as the update's view of the rest of the program.
struct ControlHost(Arc<Control>);

impl crate::update::ApplyHost for ControlHost {
    fn busy(&self) -> (bool, bool) {
        (lock(&self.0.importing).is_some(), self.0.user_jobs.load(Ordering::SeqCst) > 0)
    }
    fn cancel(&self) {
        if let Some(c) = lock(&self.0.importing).as_ref() {
            c.store(true, Ordering::Relaxed);
        }
    }
    fn background(&self) -> bool {
        lock(&self.0.update_shell).as_ref().is_some_and(|s| (s.background)())
    }
    fn exit(&self) {
        if let Some(s) = lock(&self.0.update_shell).as_ref() {
            (s.exit)();
        }
    }
}

/// Counts a long job of the person while it runs.
struct JobGuard<'a>(&'a AtomicUsize);

impl<'a> JobGuard<'a> {
    fn new(n: &'a AtomicUsize) -> JobGuard<'a> {
        n.fetch_add(1, Ordering::SeqCst);
        JobGuard(n)
    }
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Control {
    /// A dispatcher that runs the library itself (settings in `opts.app/config.json`).
    pub fn owned(opts: Options) -> Arc<Control> {
        let auto = std::fs::read(opts.app.join("config.json")).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok()).unwrap_or_default().update_auto;
        let update = Updater::from_build(&opts.app, auto);
        Control::owned_with_updater(opts, update)
    }

    /// [`Control::owned`] with this updater (tests give one with its own network and clock).
    pub fn owned_with_updater(opts: Options, update: Arc<Updater>) -> Arc<Control> {
        let mut cfg: Config = std::fs::read(opts.app.join("config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if let Some(relay) = &opts.relay {
            cfg.relay = Some(relay.clone());
        }
        update.set_auto(cfg.update_auto);
        let build_relay = opts.relay.clone().unwrap_or_else(crate::sync::default_relay);
        let plain = PlainCopies::for_app(&opts.app);
        let c = Arc::new_cyclic(|me: &Weak<Control>| {
            let w = me.clone();
            update.set_listener(move |status| {
                if let Some(c) = w.upgrade() {
                    c.emit(Event::Update { status });
                }
            });
            Control {
                me: me.clone(),
                build_relay,
                pair_extra: Mutex::new(String::new()),
                opts,
                cfg: Mutex::new(cfg),
                lib: Mutex::new(Lib { session: None, locked: None, joined: None, error: String::new(), demo: None }),
                model: RwLock::new(Model::default()),
                subs: Mutex::new(vec![]),
                blobs: Mutex::new(BlobCache::default()),
                decrypting: Mutex::new(()),
                offer: Mutex::new(None),
                pair_said: Mutex::new(String::new()),
                importing: Mutex::new(None),
                update,
                user_jobs: AtomicUsize::new(0),
                update_shell: Mutex::new(None),
                plain: Plain {
                    pc: plain,
                    timing: Mutex::new(PlainTiming::default()),
                    preps: Mutex::new(vec![]),
                    dragging: Mutex::new(Default::default()),
                    last: Mutex::new(vec![]),
                    clip: Mutex::new(Clip { ours: None, copying: 0, due: vec![], probe: Box::new(crate::clip::sequence) }),
                    running: AtomicBool::new(false),
                    removed: AtomicBool::new(false),
                    wake: Arc::new((Mutex::new(false), Condvar::new())),
                },
            }
        });
        c.update.start();
        c.plain_env();
        c
    }

    /// The window was shown again (tray, second start): the update check runs when the last one is old (§4-1).
    pub fn update_window_shown(&self) {
        self.update.window_shown();
    }

    /// The host program says what `update_apply` needs from it: whether the window is hidden (the new
    /// process then starts in the tray too) and how to end the process once the exe is swapped.
    pub fn set_update_shell(&self, background: impl Fn() -> bool + Send + Sync + 'static, exit: impl Fn() + Send + Sync + 'static) {
        *lock(&self.update_shell) = Some(UpdateShell { background: Box::new(background), exit: Box::new(exit) });
    }

    /// Tests: pretend an import runs (the cancel switch it would watch), and that it ended.
    #[cfg(all(test, not(target_os = "macos")))] // (only the update's tests use it, and they do not run on the Mac)
    pub(crate) fn test_hold_import(&self) -> Arc<std::sync::atomic::AtomicBool> {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *lock(&self.importing) = Some(flag.clone());
        flag
    }

    #[cfg(all(test, not(target_os = "macos")))]
    pub(crate) fn test_release_import(&self) {
        *lock(&self.importing) = None;
    }

    /// This process reached its first screen (or the tray) with the library open: tells the update watcher
    /// that a swap went well (nothing happens in a start that follows no swap).
    pub fn update_healthy(&self) {
        self.update.mark_healthy();
    }

    pub fn session(&self) -> Option<Arc<Session>> {
        lock(&self.lib).session.clone()
    }

    /// Every event from now on (the channel closes when the receiver is dropped).
    pub fn subscribe(&self) -> Receiver<Event> {
        let (tx, rx) = channel();
        lock(&self.subs).push(tx);
        rx
    }

    fn emit(&self, e: Event) {
        lock(&self.subs).retain(|s| s.send(e.clone()).is_ok());
    }

    /// A reply of the session or of a job: into the model and out as events.
    fn feed(&self, r: &Reply) {
        match r {
            Reply::Update(u) => {
                let ev = {
                    let mut m = self.model.write().unwrap_or_else(|e| e.into_inner());
                    if u.full {
                        m.lib.items = u.items.clone();
                        m.lib.reindex();
                    } else {
                        for id in &u.removed {
                            m.lib.remove_item(id);
                        }
                        for it in &u.items {
                            m.lib.put_item(it.clone());
                        }
                    }
                    m.lib.folders = u.folders.clone();
                    m.lib.name = u.name.clone();
                    m.info = u.info.clone();
                    m.rev += 1;
                    m.loaded = true;
                    let items = if u.full { vec![] } else { u.items.iter().map(|i| m.item(i)).collect() };
                    Event::Library { rev: m.rev, full: u.full, items, removed: u.removed.clone(), replaced: u.replaced.clone(), name: u.name.clone(), folders: m.folders() }
                };
                // Files of changed items may have a new key or be gone.
                {
                    let mut b = lock(&self.blobs);
                    for id in u.items.iter().map(|i| &i.id).chain(&u.removed) {
                        b.drop_id(id);
                    }
                    if u.full {
                        b.clear();
                    }
                }
                self.emit(ev);
                self.plain_items_gone(u);
            }
            Reply::Peers(p) => {
                self.model.write().unwrap_or_else(|e| e.into_inner()).peers = p.clone();
                self.emit(Event::Sync { status: peers_json(p) });
                // This device was disconnected (§13.8): its copies of the library go, once.
                if p.removed_by.is_some() && !self.plain.removed.swap(true, Ordering::SeqCst) {
                    if let Some(s) = self.session() {
                        let lib = s.lib_id();
                        self.plain_clear(|c| c.lib == lib);
                    }
                }
            }
            Reply::Notice(t) => self.emit(Event::Notice { text: t.clone() }),
            Reply::BlobArrived(id) => {
                lock(&self.blobs).drop_id(id);
                self.emit(Event::Blob { id: id.clone() });
            }
            Reply::ThumbRemote(id) => self.emit(Event::PreviewRemote { id: id.clone() }),
            Reply::OriginalWait(id, t) => self.emit(Event::OriginalWait { id: id.clone(), text: t.clone(), partial: false }),
            Reply::Progress(t) => self.emit(Event::Progress { text: t.clone() }),
            Reply::Changed(r) => match r {
                Ok(t) if !t.is_empty() => self.emit(Event::Changed { ok: true, text: t.clone() }),
                Err(e) => self.emit(Event::Changed { ok: false, text: e.clone() }),
                _ => {}
            },
            Reply::FolderCreated(_) | Reply::Added(_) | Reply::Library(_) | Reply::Rev(_) | Reply::Thumb(..) | Reply::Original(..) | Reply::ThumbSkipped(_) => {}
        }
    }

    /// One line of JSON in, one answer out: `{"v":1,"id":…,"ok":true,"result":…}`
    /// or `{"v":1,"id":…,"ok":false,"code":"…","error":"…"}`.
    pub fn handle_json(&self, line: &str) -> Value {
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return answer(&Value::Null, Err(Error::new("bad_request", format!("not JSON: {e}")))),
        };
        let id = v.get("id").cloned().unwrap_or(Value::Null);
        answer(&id, self.handle_value(v))
    }

    pub fn handle_value(&self, v: Value) -> Answer {
        if let Some(n) = v.get("v").and_then(|x| x.as_u64()) {
            if n != VERSION as u64 {
                return Err(Error::new("version", format!("this app speaks version {VERSION}, not {n}")));
            }
        }
        let name = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("").to_string();
        match serde_json::from_value::<Request>(v) {
            Ok(r) => self.dispatch(r),
            Err(e) if e.to_string().starts_with("unknown variant") => Err(Error::new("unknown_command", format!("unknown command: {name}"))),
            Err(e) => Err(Error::new("bad_request", format!("{name}: {e}"))),
        }
    }

    fn need(&self) -> Result<Arc<Session>, Error> {
        self.session().ok_or_else(|| Error::new("no_library", "no library open"))
    }

    /// Run one backend job as the window would, here and now: its progress
    /// and notices become events, its result the answer.
    fn job(&self, s: &Arc<Session>, job: Job) -> Answer {
        let out: Mutex<Option<Result<String, String>>> = Mutex::new(None);
        let created: Mutex<Option<Result<Folder, String>>> = Mutex::new(None);
        let added: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let makes_copies = matches!(job, Job::Copy(_) | Job::OpenOriginal(_));
        backend::run(s, &self.plain.pc, job, &|r| match r {
            Reply::Changed(x) => *lock(&out) = Some(x),
            Reply::FolderCreated(x) => *lock(&created) = Some(x),
            Reply::Added(x) => lock(&added).extend(x),
            other => self.feed(&other),
        });
        if makes_copies {
            self.plain_sync(true);
        }
        if let Some(f) = created.into_inner().unwrap_or_else(|e| e.into_inner()) {
            return f.map(|f| json!(f.id)).map_err(Error::failed);
        }
        let message = match out.into_inner().unwrap_or_else(|e| e.into_inner()) {
            None => String::new(),
            Some(Ok(m)) => m,
            Some(Err(e)) => return Err(Error::failed(e)),
        };
        // An add also says which entries it stored.
        let ids = added.into_inner().unwrap_or_else(|e| e.into_inner());
        Ok(if ids.is_empty() { json!({ "message": message }) } else { json!({"message": message, "ids": ids}) })
    }

    fn items_of(&self, ids: &[String]) -> Vec<Item> {
        let m = self.model.read().unwrap_or_else(|e| e.into_inner());
        ids.iter().filter_map(|id| m.lib.item(id).cloned()).collect()
    }

    /// `ids` for a file going out (copy, export, open with the default app, drag out): a clip has no file of its
    /// own, so it stands for its original, the whole file. A clip
    /// whose original is gone gives nothing; an original reached twice (itself and a clip of it) counts once. A mood
    /// board is no file and gives nothing.
    fn file_ids(&self, ids: &[String]) -> Vec<String> {
        let s = self.session();
        let mut out: Vec<String> = vec![];
        for id in ids {
            let mapped = match self.items_of(std::slice::from_ref(id)).pop() {
                Some(it) if it.board.is_some() => None,
                Some(it) if it.clip.is_some() => s.as_ref().and_then(|s| s.original_of_clip(&it.id)).map(|o| o.id),
                _ => Some(id.clone()),
            };
            if let Some(m) = mapped {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
        }
        out
    }

    /// Refuse a request for the files of mood boards only: there are none.
    fn not_only_boards(&self, ids: &[String]) -> Result<(), Error> {
        let items = self.items_of(ids);
        if !items.is_empty() && items.len() == ids.len() && items.iter().all(|it| it.board.is_some()) {
            return Err(Error::new("bad_request", tr("보드는 파일이 아니라서 밖으로 꺼낼 수 없습니다")));
        }
        Ok(())
    }

    /// Carry out one request (blocking; see the module docs).
    pub fn dispatch(&self, req: Request) -> Answer {
        use Request as R;
        match req {
            R::Hello => Ok(json!({"v": VERSION, "app": "gleanash-desktop", "version": env!("CARGO_PKG_VERSION"), "owned": true})),
            R::Status => Ok(self.status()),
            R::Open { dir, password } => self.open(dir, password),
            R::Create { dir, name, password, role } => self.create(dir, name, password, self.chosen(role)),
            R::Join { dir, code, relay, password, role } => self.join(dir, code, relay, password, self.chosen(role)),
            R::Close { forget } => if forget { self.close_and_forget() } else { self.close() }.map(|_| Value::Null),
            R::Demo => self.demo(),
            R::Quit => {
                if let Some(s) = self.session() {
                    s.stop_sync();
                    let _ = s.store().shut();
                }
                self.plain_clear(|_| true);
                Ok(Value::Null)
            }
            R::State => Ok(self.state()),
            R::Counts => {
                self.need()?;
                let c = self.model.write().unwrap_or_else(|e| e.into_inner()).counts();
                Ok(serde_json::to_value(&*c).unwrap_or_default())
            }
            R::List { query, offset, limit } => {
                self.need()?;
                let mut m = self.model.write().unwrap_or_else(|e| e.into_inner());
                let l = m.list(&query);
                let end = (offset + limit.min(MAX_PAGE)).min(l.len());
                let items: Vec<Value> = l.get(offset.min(end)..end).unwrap_or(&[]).iter().map(|i| m.item(&m.lib.items[*i])).collect();
                // Built by moving the items in (`json!` would copy every item once more).
                let mut o = serde_json::Map::new();
                o.insert("rev".into(), json!(m.rev));
                o.insert("total".into(), json!(l.len()));
                o.insert("offset".into(), json!(offset));
                o.insert("items".into(), Value::Array(items));
                Ok(Value::Object(o))
            }
            R::DateHist { query, by, bounds } => {
                self.need()?;
                let mut m = self.model.write().unwrap_or_else(|e| e.into_inner());
                let mut q = query;
                q.filters.date = None;
                let l = m.list(&q);
                let h = date_hist(&m.lib, &l, by, bounds.as_deref());
                Ok(json!({"rev": m.rev, "min": h.min, "max": h.max, "none": h.none, "counts": h.counts}))
            }
            R::Item { id } => {
                let s = self.need()?;
                let m = self.model.read().unwrap_or_else(|e| e.into_inner());
                let it = m.lib.item(&id).ok_or_else(|| Error::new("not_found", tr("항목이 없습니다")))?;
                let mut v = m.item(it);
                let orig = s.original_source(&id);
                if let Some(o) = v.as_object_mut() {
                    o.insert("records".into(), json!(it.records()));
                    o.insert("preview_here".into(), json!(s.store().has_blob(&s.blob_source(&id, BlobKind::Thumb), BlobKind::Thumb)));
                    o.insert("original_here".into(), json!(s.store().has_blob(&orig, BlobKind::Original)));
                }
                Ok(v)
            }
            R::Folders => {
                self.need()?;
                Ok(json!(self.model.read().unwrap_or_else(|e| e.into_inner()).folders()))
            }
            R::Info => {
                self.need()?;
                let m = self.model.read().unwrap_or_else(|e| e.into_inner());
                let i = &m.info;
                Ok(json!({"name": m.lib.name, "dir": i.dir, "device": i.device, "hidden": i.hidden, "broken": i.broken,
                          "needs_key": i.needs_key.iter().map(|o| json!({"kid": o.kid, "folder": o.folder, "folder_name": o.folder_name, "items": o.items})).collect::<Vec<_>>(),
                          "unlocked": i.unlocked, "siblings": i.siblings.len()}))
            }
            R::Refresh => {
                self.need()?.refresh_full();
                Ok(Value::Null)
            }
            R::BlobInfo { id, which } => {
                let s = self.need()?;
                let src = s.blob_source(&id, which.kind());
                let here = s.store().has_blob(&src, which.kind());
                Ok(json!({"here": here, "len": s.store().blob_len(&src, which.kind())}))
            }
            R::Read { item, which } => {
                let s = self.need()?;
                // Streaming: a segment at a time (a 2 GB original is not held).
                let mut h = crate::session::HashWriter::default();
                s.copy_file_to(&item, &which, &mut h).map(|n| json!({"len": n, "sha256": hex(&h.finish())})).map_err(Error::failed)
            }
            R::FetchOriginal { id } => {
                let s = self.need()?;
                let src = s.original_source(&id);
                s.ensure_original_state(&src, &|m| self.emit(Event::OriginalWait { id: id.clone(), text: m, partial: s.part_source(&id).is_some() })).map(|_| Value::Null).map_err(|e| match e {
                    EnsureError::DirectOnly => Error::new("direct_only", e.to_string()),
                    EnsureError::Other(msg) => Error::new("not_here", msg),
                })
            }
            R::FocusOriginal { id } => {
                let s = self.need()?;
                s.focus_original(id.as_deref());
                Ok(Value::Null)
            }
            R::SetPreview { id, width, height, palette, palette_w, data } => {
                let s = self.need()?;
                let bytes = crate::crypto::b64d(&data).ok_or_else(|| Error::new("bad_request", "data: not base64"))?;
                if bytes.is_empty() || bytes.len() > MAX_PREVIEW {
                    return Err(Error::new("bad_request", "preview: empty or too large"));
                }
                if width == 0 || height == 0 || width > 16384 || height > 16384 || palette.len() > 8 || !shares_fit(&palette, &palette_w) {
                    return Err(Error::new("bad_request", "preview: bad size"));
                }
                let wrote = s.set_preview(&id, width, height, palette, palette_w, &bytes).map_err(Error::failed)?;
                if wrote {
                    // The page reads the preview again (its URL gains a version).
                    self.emit(Event::Blob { id: id.clone() });
                }
                Ok(json!({"ok": wrote}))
            }
            R::AddClip { src, a, b, preview } => {
                let s = self.need()?;
                let preview = match preview {
                    None => None,
                    Some(p) => {
                        let bytes = crate::crypto::b64d(&p.data).ok_or_else(|| Error::new("bad_request", "data: not base64"))?;
                        if bytes.is_empty() || bytes.len() > MAX_PREVIEW {
                            return Err(Error::new("bad_request", "preview: empty or too large"));
                        }
                        if p.width == 0 || p.height == 0 || p.width > 16384 || p.height > 16384 || p.palette.len() > 8 || !shares_fit(&p.palette, &p.palette_w) {
                            return Err(Error::new("bad_request", "preview: bad size"));
                        }
                        Some(crate::session::ClipPreview { width: p.width, height: p.height, palette: p.palette, palette_w: p.palette_w, bytes })
                    }
                };
                match s.add_clip(&src, a, b, preview) {
                    Ok((it, existed)) => Ok(json!({"id": it.id, "existed": existed})),
                    Err(crate::session::ClipFail::Clip(e)) => Err(Error::new("bad_request", e.to_string())),
                    Err(crate::session::ClipFail::Other(m)) => Err(Error::failed(m)),
                }
            }
            R::AddFrame { src, name, data } => {
                let s = self.need()?;
                let bytes = crate::crypto::b64d(&data).ok_or_else(|| Error::new("bad_request", "data: not base64"))?;
                if !matches!(image::guess_format(&bytes), Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg)) {
                    return Err(Error::new("bad_request", "data: not a PNG or JPEG"));
                }
                match s.add_frame(&src, &name, &bytes).map_err(Error::failed)? {
                    Some((it, existed)) => Ok(json!({"id": it.id, "existed": existed})),
                    None => Err(Error::new("bad_request", "src: no such video here")),
                }
            }
            R::Add { path, folder } => {
                let s = self.need()?;
                s.add_path(Path::new(&path), folder.as_deref(), "").map(|(it, _)| json!(it.id)).map_err(Error::failed)
            }
            R::Upload { paths, folder } => self.job(&self.need()?, Job::Upload(paths.into_iter().map(PathBuf::from).collect(), folder)),
            R::Address { url, folder } => self.need()?.add_address(&url, folder.as_deref()).map(|it| json!(it.id)).map_err(Error::failed),
            R::ImportUrl { url, folder } => self.job(&self.need()?, Job::ImportUrl(url, folder)),
            R::RefindPdf { id } => self.job(&self.need()?, Job::RefindPdf(id)),
            R::WebDrop { files, url, src, folder } => {
                let files = files.into_iter().map(|f| crate::crypto::b64d(&f.data).map(|b| (f.name, b)).ok_or_else(|| Error::new("bad_request", "data: not base64"))).collect::<Result<Vec<_>, _>>()?;
                self.web_drop(files, url, src, folder)
            }
            R::PasteImage { width, height, rgba, source, folder } => {
                let s = self.need()?;
                let rgba = crate::crypto::b64d(&rgba).ok_or_else(|| Error::new("bad_request", "rgba: not base64"))?;
                if rgba.len() != width * height * 4 {
                    return Err(Error::new("bad_request", "rgba: not width × height × 4 bytes"));
                }
                self.job(&s, Job::PasteImage(width, height, rgba, source, folder))
            }
            R::Paste { folder } => self.paste(folder),
            R::Patch { item, patch } => self.job(&self.need()?, Job::Patch(item, patch)),
            R::Edit { ids, edit } => self.need()?.edit(&ids, &edit).map(|_| Value::Null).map_err(Error::failed),
            R::Batch { req } => self.job(&self.need()?, Job::Batch(req, String::new())),
            R::Folder { name, parent } => self.job(&self.need()?, Job::CreateFolder(name, parent)),
            R::UpdateFolder { id, req } => self.job(&self.need()?, Job::UpdateFolder(id, req)),
            R::DeleteFolder { id } => self.job(&self.need()?, Job::DeleteFolder(id)),
            R::EmptyTrash => self.job(&self.need()?, Job::EmptyTrash),
            R::VideoTrack { id } => {
                let blob = self.blob(&id, Which::Original)?;
                Ok(json!({"video": self.moov_found(&blob, 0, blob.len())?.1}))
            }
            R::OriginalOf { id } => {
                let found = self.need()?.original_of_clip(&id);
                let m = self.model.read().unwrap_or_else(|e| e.into_inner());
                Ok(found.and_then(|o| m.lib.item(&o.id)).map_or(Value::Null, |it| m.item(it)))
            }
            R::ClipsOf { ids, trash } => {
                let ids = self.need()?.clips_of(&ids, trash);
                Ok(json!({"count": ids.len(), "ids": ids}))
            }
            R::BoardsUsing { ids, trash } => Ok(json!({"count": self.need()?.boards_using(&ids, trash)})),
            R::BoardNew { name, folder, items } => {
                let it = self.need()?.board_new(&name, folder.as_deref(), &items).map_err(board_error)?;
                Ok(json!({"id": it.id}))
            }
            R::BoardEdit { id, put, del } => {
                let changed = self.need()?.board_edit(&id, &gleanash_core::board::Edit { put, del }).map_err(board_error)?;
                Ok(json!({"changed": changed}))
            }
            R::BoardGet { id } => {
                let c = self.need()?.board_get(&id).map_err(board_error)?;
                Ok(serde_json::to_value(c).unwrap_or_default())
            }
            R::BoardThumb { id, refs } => {
                let data = self.need()?.board_thumb(&id, &refs).map(|b| crate::crypto::b64e(&b));
                Ok(json!({"data": data}))
            }
            R::BoardThumbPut { id, refs, data } => {
                let s = self.need()?;
                let bytes = crate::crypto::b64d(&data).ok_or_else(|| Error::new("bad_request", "data: not base64"))?;
                if bytes.is_empty() || bytes.len() > MAX_PREVIEW || refs.len() > gleanash_core::board::MAX_ELEMENTS {
                    return Err(Error::new("bad_request", "board picture: empty or too large"));
                }
                Ok(json!({"ok": s.set_board_thumb(&id, &refs, &bytes).map_err(Error::failed)?}))
            }
            R::RenameLibrary { name } => self.job(&self.need()?, Job::RenameLibrary(name)),
            R::Tidy { id } => self.job(&self.need()?, Job::Tidy(id)),
            R::Lock { folder, pw } => self.job(&self.need()?, Job::LockFolder(folder, pw)),
            R::Unlock { folder, pw } => self.job(&self.need()?, Job::UnlockFolder(folder, pw)).map_err(|e| Error::new("wrong_password", e.message)),
            R::Relock { folder } => {
                let s = self.need()?;
                // The decrypted copies of the folder's items go first (§4); `plain_left`: copies another app has
                // open (removed when it lets go), `plain_foreign`: files an app saved there (kept).
                let rep = self.plain_clear(|c| c.vault.as_deref() == Some(folder.as_str()));
                let mut ans = self.job(&s, Job::Relock(folder))?;
                if let Some(o) = ans.as_object_mut() {
                    o.insert("plain_left".into(), json!(rep.deferred));
                    o.insert("plain_foreign".into(), json!(rep.foreign));
                }
                Ok(ans)
            }
            R::RemoveLock { folder } => self.job(&self.need()?, Job::RemoveLock(folder)),
            R::OldKey { kid, pw } => self.job(&self.need()?, Job::OpenOldKey(kid, pw)),
            R::Password { old, new } => {
                if new.chars().count() < 8 {
                    return Err(Error::new("bad_request", tr("비밀번호는 8자 이상으로 해 주세요")));
                }
                self.job(&self.need()?, Job::ChangePassword(old, new))
            }
            R::Copy { ids } => {
                let s = self.need()?;
                // Boards alone: the clipboard is left as it was.
                self.not_only_boards(&ids)?;
                let items = self.items_of(&self.file_ids(&ids));
                let copy = self.clip_copy_begin();
                let r = self.job(&s, Job::Copy(items));
                copy.end();
                r
            }
            R::Export { ids, dir } => {
                let s = self.need()?;
                self.not_only_boards(&ids)?;
                let items = self.items_of(&self.file_ids(&ids));
                self.job(&s, Job::Export(items, PathBuf::from(dir)))
            }
            R::OpenExternal { id } => {
                let s = self.need()?;
                self.not_only_boards(std::slice::from_ref(&id))?;
                let it = self.items_of(&self.file_ids(&[id])).pop().ok_or_else(|| Error::new("not_found", tr("항목이 없습니다")))?;
                self.job(&s, Job::OpenOriginal(it))
            }
            R::OpenUrl { url } => {
                crate::backend::open_web(&url).map_err(|m| Error::new("bad_request", m))?;
                Ok(Value::Null)
            }
            R::PlainCopies => Ok(self.plain_list()),
            R::PlainCopiesClear => {
                let rep = self.plain_clear(|_| true);
                let (n, _, foreign) = self.plain_counts(&self.plain.pc.list());
                Ok(json!({"deleted": rep.deleted, "left": n, "foreign": foreign}))
            }
            R::PlainCopyKeep { id, action, dir } => self.plain_keep(&id, &action, dir.as_deref()),
            R::Devices => {
                let s = self.need()?;
                let rows = s.member_rows();
                let removed = s.removed_members();
                let m = self.model.read().unwrap_or_else(|e| e.into_inner());
                let devs: Vec<Value> = m
                    .info
                    .devices
                    .iter()
                    .map(|d| {
                        let row = d.member.as_ref().and_then(|x| rows.iter().find(|r| &r.id == x));
                        let peer = m.peers.peers.iter().find(|p| p.device == d.id);
                        let was_removed = d.member.as_ref().is_some_and(|x| removed.contains(x));
                        json!({"id": d.id, "name": d.doc.name, "kind": d.doc.kind, "role": d.doc.role, "temp": d.doc.temp, "this": d.this, "member": d.member,
                               "introduced_by": row.and_then(|r| r.introduced_by.clone()), "relay": d.relay, "connected": peer.is_some(),
                               "direct": peer.map(|p| p.direct), "sync": peer.map(|p| p.sync), "removed": was_removed})
                    })
                    .collect();
                Ok(json!(devs))
            }
            R::RenameDevice { name } => self.job(&self.need()?, Job::RenameDevice(name)),
            R::SetRole { role } => {
                if !self.opts.roles {
                    return Err(Error::new("unknown_command", "unknown command: set_role"));
                }
                self.need()?.set_role(role).map(|_| Value::Null).map_err(Error::failed)
            }
            R::CompareAgain => self.job(&self.need()?, Job::CompareAgain),
            R::CacheUsage => {
                let u = self.need()?.cache_usage();
                Ok(json!({"thumb": u.previews, "original": u.originals, "onlyHere": u.only_here}))
            }
            R::CacheClear { dry } => {
                let (count, bytes) = self.need()?.cache_clear(dry).ok_or_else(|| Error::new("not_ready", "the sync engine does not run"))?;
                if !dry {
                    lock(&self.blobs).clear(); // an open file keeps its room
                }
                Ok(json!({"count": count, "bytes": bytes}))
            }
            R::SyncStatus => {
                let s = self.need()?;
                Ok(peers_json(&s.sync_status()))
            }
            R::Settings => Ok(self.settings()),
            R::SetSettings { patch } => self.set_settings(patch),
            R::UpdateStatus => Ok(self.update.status()),
            // Runs in the background: the answer says "checking" now, `update` events follow.
            R::UpdateCheck => Ok(self.update.check_now()),
            R::UpdateSetAuto { auto } => {
                self.set_settings(SettingsPatch { update_auto: Some(auto), ..Default::default() })?;
                Ok(self.update.status())
            }
            R::UpdateApply { force } => {
                let me = self.me.upgrade().ok_or_else(|| Error::new("not_ready", "the app is ending"))?;
                self.update.apply(Arc::new(ControlHost(me)), force).map_err(|e| Error::new("not_ready", e.0))
            }
            R::UpdateAck => {
                self.update.ack();
                Ok(self.update.status())
            }
            R::PairNeeds => {
                self.refuse_demo_pairing()?;
                let s = self.need()?;
                Ok(json!({"password": s.pair_needs_password(), "restored": s.epoch_id().n > 0}))
            }
            R::PairOffer { password, restored } => self.pair_offer(password.as_deref(), restored),
            R::PairCancel => {
                *lock(&self.offer) = None;
                lock(&self.pair_said).clear();
                Ok(Value::Null)
            }
            R::Members => Ok(json!(self.need()?.member_rows())),
            R::Disconnect { member, cascade } => {
                let s = self.need()?;
                let t = s.removal_targets(&member, cascade.unwrap_or(true));
                s.disconnect(t).map(|rid| json!(rid)).map_err(Error::failed)
            }
            R::DisconnectMembers { members } => {
                let s = self.need()?;
                let me = s.member_file().me();
                s.disconnect(members.into_iter().filter(|m| *m != me).collect()).map(|rid| json!(rid)).map_err(Error::failed)
            }
            R::RemovalTargets { member, cascade } => Ok(json!(self.need()?.removal_targets(&member, cascade.unwrap_or(true)))),
            R::Repair { code, relay } => {
                let s = self.need()?;
                let relay = relay.unwrap_or_else(|| self.library_relay(&s));
                s.repair_with_code(&relay, &code).map(|_| Value::Null).map_err(Error::failed)
            }
            R::KeepBranch => {
                self.need()?.keep_my_branch();
                Ok(Value::Null)
            }
            R::ContestAnswer { at, doc } => self.need()?.answer_contest(&at, &doc).map(|_| Value::Null).map_err(Error::failed),
            R::MemberState => {
                let s = self.need()?;
                let mf = s.member_file();
                let st = s.sync_status();
                // `removed_by_ids`: the members behind `removed_by`, for the page's offer to disconnect them back.
                let removed_by_ids = mf.removed.as_ref().filter(|_| !mf.keep_branch).map(|r| r.by.clone()).unwrap_or_default();
                Ok(json!({"me": mf.me(), "epoch": s.epoch_id(), "removed_by": st.removed_by, "removed_by_ids": removed_by_ids, "outvoted": st.outvoted, "waiting": st.waiting, "lost_branch": st.lost_branch, "unknown": st.unknown, "rekeying": st.rekeying, "contested": st.contested, "following": mf.follow.is_some(), "held": mf.held.as_ref().map_or(0, |h| h.todo.len()), "intents": mf.intents, "rekeys": mf.rekeys.len(), "admits": mf.admits.len(), "lingers": mf.lingers, "device": s.store().device()}))
            }
            R::Wipe => self.wipe(),
            R::EraseInfo => self.erase_info(),
            R::Erase { library, exe } => self.erase(library, exe),
            R::Space => Ok(json!(self.need()?.space())),
            R::RecentlyDeleted => Ok(json!(self.need()?.recently_deleted())),
            R::RestoreDeleted { ids } => self.need()?.restore_deleted(&ids).map(|v| json!(v)).map_err(Error::failed),
            R::ForgetDeleted { ids } => self.need()?.forget_deleted(&ids).map(|n| json!(n)).map_err(Error::failed),
            R::Backup => {
                let s = self.need()?;
                let c = s.backup_config();
                let now = gleanash_store::now_ms();
                // `archives_unseen` (additive): every archive this cache has not connected to for 7 days
                // or more, by name, for the device list's notices.
                let unseen: Vec<Value> = s.unseen_archives().into_iter().map(|(name, days)| json!({"name": name, "days": days})).collect();
                #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
                let mut r = json!({"dest": c.dest, "every": if c.every.is_empty() { "off" } else { c.every.as_str() }, "last": c.last, "due": crate::backup::due(&c, now), "archive_warning": crate::backup::archive_warning(&s, now), "archives_unseen": unseen});
                // `dest_missing` (additive, macOS only): the folder's bookmark does not resolve (the disk is out).
                #[cfg(target_os = "macos")]
                if !cfg!(test) && !c.dest.is_empty() && crate::macbookmark::dest_missing(&self.opts.app, Path::new(&c.dest)) {
                    r["dest_missing"] = json!(true);
                }
                Ok(r)
            }
            R::SetBackup { dest, every, password } => self.need()?.set_backup_with(&dest, &every, password.as_deref()).map(|c| json!(c)).map_err(|e| Error::new("bad_request", e)),
            R::BackupNow { password } => {
                let s = self.need()?;
                let _job = JobGuard::new(&self.user_jobs);
                s.backup_now_with(password.as_deref()).map(|l| json!(l)).map_err(Error::failed)
            }
            R::BackupPin { day, pinned } => self.need()?.backup_pin(&day, pinned).map(|p| json!(p)).map_err(|e| Error::new("bad_request", e)),
            R::BackupGenerations => self.need()?.backup_generations().map(|g| json!(g)).map_err(Error::failed),
            R::BackupProbe { backup, password } => {
                let _job = JobGuard::new(&self.user_jobs);
                match crate::newlib::probe_backup(self.session().as_ref(), Path::new(backup.trim()), &password) {
                    Ok(p) => Ok(json!(p)),
                    Err(e) if e == tr("비밀번호가 틀렸습니다") => Err(Error::new("wrong_password", e)),
                    Err(e) => Err(Error::new("bad_request", e)),
                }
            }
            R::NewLibraryFromBackup { backup, day, password, dir, new_password } => self.new_library(NewFrom::Backup { backup, day, password }, dir, new_password),
            R::MoveToNewLibrary { dir, new_password } => self.new_library(NewFrom::Open, dir, new_password),
            R::MoveToNewLibraryProbe => {
                let s = self.need()?;
                let _job = JobGuard::new(&self.user_jobs);
                crate::newlib::Source::from_session(&s).map(|src| json!(src.probe())).map_err(Error::failed)
            }
            R::MissingOriginals => Ok(json!(self.need()?.missing_originals())),
            R::RestorePlan { day, password } => self.need()?.restore_plan(day.trim(), password.as_deref()).map(|p| json!(p)).map_err(restore_err),
            R::RestoreTo { day, password } => {
                let s = self.need()?;
                let _job = JobGuard::new(&self.user_jobs);
                let throttle = Throttle::default();
                self.one_job_err(restore_err, |cancel| s.restore_to(day.trim(), password.as_deref(), cancel, &|phase, done, total| self.restore_event(&throttle, phase, done, total)))
            }
            R::FillOriginals { day, password } => {
                let s = self.need()?;
                let _job = JobGuard::new(&self.user_jobs);
                let throttle = Throttle::default();
                self.one_job_err(restore_err, |cancel| s.fill_originals(day.as_deref().map(str::trim), password.as_deref(), cancel, &|phase, done, total| self.restore_event(&throttle, phase, done, total)))
            }
            R::MoovSurvey => self.moov_survey(),
            R::DiskFree { dir } => Ok(json!({"free": gleanash_store::space::free_bytes(Path::new(dir.trim()))})),
            R::EagleProbe { path } => {
                let s = self.need()?;
                crate::eagle::probe(&s.app, &s.lib_id(), Path::new(path.trim())).map(|p| json!(p)).map_err(|e| Error::new("bad_request", e))
            }
            R::EagleImport { path, options } => self.eagle_import(path, options),
            R::EagleCancel | R::ImportCancel | R::ExportCancel => Ok(json!(lock(&self.importing).as_ref().map(|c| c.store(true, std::sync::atomic::Ordering::Relaxed)).is_some())),
            R::ExportProbe { options } => crate::export::probe(&*self.need()?, &options).map(|p| json!(p)).map_err(|e| Error::new("bad_request", e)),
            R::ExportLibrary { dir, options } => {
                let s = self.need()?;
                let throttle = Throttle::default();
                let r = self.one_job(|cancel| {
                    crate::export::export(&s, Path::new(dir.trim()), &options, cancel, &|p| {
                        if throttle.due(p.phase) {
                            self.emit(Event::Export { phase: p.phase.into(), done: p.done, total: p.total, bytes: p.bytes })
                        }
                    })
                });
                // Folders opened for the export only are closed again: the decrypted copies of their items
                // opened meanwhile go too, as with "relock".
                if !options.passwords.is_empty() {
                    let readable = s.readable_folders();
                    for id in options.passwords.keys().filter(|id| !readable.contains(id.as_str())) {
                        self.plain_clear(|c| c.vault.as_deref() == Some(id.as_str()));
                    }
                }
                r
            }
            R::FolderProbe { path } => crate::folder_import::probe(&*self.need()?, Path::new(path.trim())).map(|p| json!(p)).map_err(|e| Error::new("bad_request", e)),
            R::FolderImport { path, options } => {
                let s = self.need()?;
                let throttle = Throttle::default();
                self.one_job(|cancel| crate::folder_import::import(&s, Path::new(path.trim()), &options, cancel, &|p| self.import_event(&throttle, p)))
            }
            R::ArchiveHead { path } => crate::archive::head(Path::new(path.trim()), self.session().as_deref()).map(|h| json!(h)).map_err(archive_err),
            R::ArchiveProbe { path, password } => crate::archive::probe(Path::new(path.trim()), &password, self.session().as_deref()).map(|p| json!(p)).map_err(archive_err),
            R::ArchiveImport { path, password, options } => {
                let s = self.need()?;
                let throttle = Throttle::default();
                self.one_job(|cancel| crate::archive::import(&s, Path::new(path.trim()), &password, &options, cancel, &|p| self.import_event(&throttle, p))).map_err(|e| archive_err(e.message))
            }
            R::ArchiveOpen { path, password, dir, new_password } => self.new_library(NewFrom::Archive { path, password }, dir, new_password),
        }
    }

    // ------------------------------------------------------------ lifecycle (owned)

    fn remember(&self) -> Remember {
        let o = &self.opts;
        o.dpapi.then(|| lock(&self.cfg).remember_key)
    }

    fn status(&self) -> Value {
        let l = lock(&self.lib);
        let m = self.model.read().unwrap_or_else(|e| e.into_inner());
        let state = if l.session.is_some() {
            "open"
        } else if l.locked.is_some() {
            "locked"
        } else {
            "closed"
        };
        json!({"state": state, "loaded": m.loaded, "name": m.lib.name, "items": m.lib.items.len(),
               "dir": l.session.as_ref().map(|s| s.dir()).or_else(|| l.locked.as_ref().map(|x| x.dir())), "error": l.error,
               "demo": l.session.is_some() && l.demo.is_some()})
    }

    /// The library is open: tell this dispatcher about everything it does,
    /// start syncing.
    fn adopt(&self, s: Arc<Session>) -> Answer {
        self.adopt_as(s, None)
    }

    /// `demo`: the demo's temporary folder — not remembered as the last
    /// library, not synced.
    fn adopt_as(&self, s: Arc<Session>, demo: Option<PathBuf>) -> Answer {
        let o = &self.opts;
        #[cfg(target_os = "macos")]
        let demo_dir = demo.clone();
        let sync = if demo.is_some() {
            None
        } else {
            let mut c = lock(&self.cfg);
            c.last_library = s.dir().display().to_string();
            if let Ok(b) = serde_json::to_vec_pretty(&*c) {
                let _ = std::fs::write(o.app.join("config.json"), b);
            }
            o.sync.then(|| c.sync_opts(&o.app, &s))
        };
        {
            let mut l = lock(&self.lib);
            l.session = Some(s.clone());
            l.locked = None;
            l.joined = None;
            l.error.clear();
            l.demo = demo;
        }
        self.plain.removed.store(false, Ordering::SeqCst);
        *self.model.write().unwrap_or_else(|e| e.into_inner()) = Model::default();
        // Paper lookups read the "find open copies" setting when they run.
        let me = self.me.clone();
        *lock(&s.fetcher) = Arc::new(move |url: &str, gate| {
            let open_copy = me.upgrade().is_none_or(|c| lock(&c.cfg).open_copy);
            crate::fetch::fetch_page_with(url, open_copy, gate)
        });
        let me = self.me.clone();
        backend::attach_session(
            &s,
            Arc::new(move |r| {
                if let Some(c) = me.upgrade() {
                    c.feed(&r);
                }
            }),
            sync,
        );
        let name = self.model.read().unwrap_or_else(|e| e.into_inner()).lib.name.clone();
        self.emit(Event::Opened { name: name.clone() });
        // macOS: a bookmark brings this folder back at the next start. A disk that cannot
        // keep one (exFAT can answer `EPERM`) is said once: the folder is asked for again next time.
        #[cfg(target_os = "macos")]
        if demo_dir.is_none() && !cfg!(test) {
            if let Err(e) = crate::macbookmark::remember_library(&o.app, &s.dir()) {
                eprintln!("bookmark of the scrapbook folder: {e}");
                self.emit(Event::Notice { text: tr("이 디스크의 폴더는 다음 실행 때 다시 골라야 합니다").into() });
            }
        }
        Ok(json!({ "name": name }))
    }

    fn opened(&self, r: Opened) -> Answer {
        match r {
            Opened::Ready(s) => self.adopt(s),
            Opened::NeedPassword(l, e) => {
                let mut x = lock(&self.lib);
                x.locked = Some(l);
                x.error = e.clone();
                Err(Error::new(if e.is_empty() { "password_needed" } else { "wrong_password" }, e))
            }
            Opened::JoinPassword(code, offer, e) => {
                let mut x = lock(&self.lib);
                x.joined = Some((code, offer));
                x.error = e.clone();
                Err(Error::new("wrong_password", e))
            }
            Opened::Failed(e) => {
                // Another process holds the store's folder lock.
                if e == crate::session::in_use_text() {
                    lock(&self.lib).error = e.clone();
                    return Err(Error::new("in_use", e));
                }
                lock(&self.lib).error = e.clone();
                Err(Error::failed(e))
            }
        }
    }

    fn open(&self, dir: Option<String>, password: String) -> Answer {
        let o = &self.opts;
        if self.session().is_some() {
            return Err(Error::new("already_open", "already open"));
        }
        let dir = dir.filter(|d| !d.trim().is_empty()).unwrap_or_else(|| lock(&self.cfg).last_library.clone());
        if dir.trim().is_empty() {
            return Err(Error::new("bad_request", tr("스크랩북 폴더를 골라 주세요")));
        }
        let locked = lock(&self.lib).locked.take();
        let r = crate::open::open(&o.app, Path::new(dir.trim()), &password, self.remember(), locked, false);
        self.opened(r)
    }

    /// The role of a new device, where the person chooses it: an archive when nothing was asked. (`None`: nobody chooses here.
    /// Said in any case: the folder may have been another scrapbook's before, with a role of its own.)
    fn chosen(&self, role: Option<Role>) -> Option<Role> {
        self.opts.roles.then(|| role.unwrap_or(Role::Archive))
    }

    fn create(&self, dir: String, name: String, password: String, role: Option<Role>) -> Answer {
        let o = &self.opts;
        if self.session().is_some() {
            return Err(Error::new("already_open", "already open"));
        }
        let d = crate::open::check_new_dir(&dir).map_err(|e| Error::new("bad_request", e))?;
        crate::open::check_new_password(&password, &password).map_err(|e| Error::new("bad_request", e))?;
        let r = crate::open::create(&o.app, &d, &name, &password, role, self.remember());
        self.opened(r)
    }

    fn join(&self, dir: String, code: String, relay: Option<String>, password: String, role: Option<Role>) -> Answer {
        let o = &self.opts;
        if self.session().is_some() {
            return Err(Error::new("already_open", "already open"));
        }
        let code = crate::pairing::clean_code(&code).ok_or_else(|| Error::new("bad_request", tr("연결 코드는 12자입니다 (예: K7QM-2XPA-9RTD)")))?;
        let d = crate::open::check_new_dir(&dir).map_err(|e| Error::new("bad_request", e))?;
        let from_link = relay.as_deref().is_some_and(|r| !r.trim().is_empty());
        let relay = relay.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| lock(&self.cfg).relay()).trim().to_string();
        if !crate::sync::relay_ok(&relay) {
            return Err(Error::new("bad_request", trf!("릴레이 주소가 올바르지 않습니다: {0}", relay)));
        }
        let kept = lock(&self.lib).joined.take().filter(|(c, _)| *c == code).map(|(_, o)| o);
        // A relay handed in with the code is a pairing link's `r` (only the words of an error differ).
        let r = crate::open::join(&o.app, &d, &relay, from_link, &code, &password, role, kept, self.remember());
        self.opened(r)
    }

    /// A new library in `dir` (`new_library_from_backup`, `move_to_new_library`): made from the source,
    /// then the one that was open is closed and the new one is open. Answers `{name, made}`.
    fn new_library(&self, from: NewFrom, dir: String, new_password: Option<String>) -> Answer {
        let o = &self.opts;
        let (old, password) = match &from {
            NewFrom::Backup { password, .. } => (self.session(), new_password.filter(|p| !p.is_empty()).unwrap_or_else(|| password.clone())),
            NewFrom::Archive { password, .. } => {
                // A plain archive has no password to fall back on.
                let p = new_password.filter(|p| !p.is_empty()).or_else(|| Some(password.clone()).filter(|p| !p.is_empty())).ok_or_else(|| Error::new("bad_request", tr("새 스크랩북의 비밀번호를 입력해 주세요")))?;
                (self.session(), p)
            }
            NewFrom::Open => {
                let s = self.need()?;
                // The password is not kept anywhere: the new scrapbook's is asked for.
                let p = new_password.filter(|p| !p.is_empty()).ok_or_else(|| Error::new("bad_request", tr("새 스크랩북의 비밀번호를 입력해 주세요")))?;
                (Some(s), p)
            }
        };
        let _job = JobGuard::new(&self.user_jobs);
        let throttle = Throttle::default();
        let mut made_session = None;
        let r = self.one_job(|cancel| {
            let src = match &from {
                NewFrom::Backup { backup, day, password } => crate::newlib::Source::from_backup(old.as_ref(), Path::new(backup.trim()), day.as_deref(), password)?,
                NewFrom::Open => crate::newlib::Source::from_session(old.as_ref().ok_or("no library")?)?,
                NewFrom::Archive { path, password } => crate::newlib::Source::from_archive(Path::new(path.trim()), password)?,
            };
            let progress = |phase: &str, done: usize, total: usize| {
                if throttle.due("newlib") {
                    self.emit(Event::Import { phase: phase.into(), done, total, added: done, merged: 0, skipped: 0, failed: 0 })
                }
            };
            let (s, made) = crate::newlib::create(&src, &crate::newlib::Make { dir: Path::new(dir.trim()), app: &o.app, password: &password, cancel, progress: &progress })?;
            made_session = Some(s);
            Ok(made)
        });
        let made = match r {
            Ok(m) => m,
            Err(e) if e.message == tr("비밀번호가 틀렸습니다") => return Err(Error::new("wrong_password", e.message)),
            // An archive's errors are the person's file or folder (as `archive_import`'s).
            Err(e) if matches!(from, NewFrom::Archive { .. }) && e.code == "failed" => return Err(archive_err(e.message)),
            Err(e) => return Err(e),
        };
        let Some(s) = made_session else { return Err(Error::failed("no library".into())) };
        // The moved library keeps the relay the old one had; the old one is closed and left as it is.
        if matches!(from, NewFrom::Open) {
            let old_relay = old.as_ref().and_then(|s| crate::sync::LibSync::load(&o.app, &s.dir()).relay);
            if old_relay.is_some() {
                let mut l = crate::sync::LibSync::load(&o.app, &s.dir());
                l.relay = old_relay;
                let _ = l.save(&o.app, &s.dir());
            }
        }
        if self.session().is_some() {
            self.close()?;
        }
        let name = self.adopt(s)?;
        Ok(json!({"name": name["name"], "made": made}))
    }

    /// The demo library: drawn pictures in a new library under
    /// `%TEMP%/gleanash-demo/<pid>-<time>` (`library/`, and its own `app/`
    /// data, so the profile is never touched); a random password nobody
    /// needs (the folder goes when the demo is closed).
    fn demo(&self) -> Answer {
        if self.session().is_some() {
            return Err(Error::new("already_open", "already open"));
        }
        let root = std::env::temp_dir().join("gleanash-demo");
        // Demos of earlier runs that were not closed (a crash, a killed process): their folders go
        // now, once they are a few hours old (never one another running copy is using).
        if let Ok(rd) = std::fs::read_dir(&root) {
            for e in rd.flatten() {
                let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 6 * 3600);
                if old {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        // A counter too: two demos of one process may start in the same millisecond (parallel tests).
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let base = root.join(format!("{}-{}-{seq}", std::process::id(), crate::demo::now_ms()));
        let (dir, app) = (base.join("library"), base.join("app"));
        let fail = |e: String| {
            let _ = std::fs::remove_dir_all(&base);
            Error::failed(e)
        };
        std::fs::create_dir_all(&app).map_err(|e| fail(e.to_string()))?;
        let pw = hex(&crate::crypto::random::<16>());
        let s = Session::create(&dir, &app, tr("데모 스크랩북"), &pw).map_err(fail)?;
        if let Err(e) = crate::demo::fill_session(&s) {
            s.stop_sync();
            let _ = s.store().shut();
            return Err(fail(e));
        }
        self.adopt_as(s, Some(base))
    }

    /// `eagle_import`: one at a time; progress as `import` events; the
    /// answer is the outcome (eagle::Outcome) once it ends (done, cancelled
    /// or stopped).
    fn eagle_import(&self, path: String, options: crate::eagle::Options) -> Answer {
        let s = self.need()?;
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut g = lock(&self.importing);
            if g.is_some() {
                return Err(Error::failed(tr("가져오기가 이미 진행 중입니다").into()));
            }
            *g = Some(cancel.clone());
        }
        // Events at most every 150 ms, and at every change of phase.
        let last: Mutex<(std::time::Instant, &str)> = Mutex::new((std::time::Instant::now(), ""));
        let r = crate::eagle::import(&s, Path::new(path.trim()), &options, &cancel, &|p| {
            let mut l = lock(&last);
            if l.1 == p.phase && l.0.elapsed().as_millis() < 150 {
                return;
            }
            *l = (std::time::Instant::now(), p.phase);
            self.emit(Event::Import { phase: p.phase.into(), done: p.done, total: p.total, added: p.added, merged: p.merged, skipped: p.skipped, failed: p.failed })
        });
        *lock(&self.importing) = None;
        r.map(|o| json!(o)).map_err(|e| Error::new("bad_request", e))
    }

    /// A long job of its own (an import or an export: one at a time), with
    /// the cancel switch `import_cancel` / `export_cancel` set; `bad_request`
    /// with the reason when it fails.
    fn one_job<T: Serialize>(&self, f: impl FnOnce(&std::sync::atomic::AtomicBool) -> Res<T>) -> Answer {
        self.one_job_err(|e| Error::new("bad_request", e), f)
    }

    /// [`Control::one_job`] with its own mapping of a failure to an error.
    fn one_job_err<T: Serialize, E>(&self, err: impl FnOnce(E) -> Error, f: impl FnOnce(&std::sync::atomic::AtomicBool) -> Result<T, E>) -> Answer {
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut g = lock(&self.importing);
            if g.is_some() {
                return Err(Error::failed(tr("가져오기나 내보내기가 이미 진행 중입니다").into()));
            }
            *g = Some(cancel.clone());
        }
        let r = f(&cancel);
        *lock(&self.importing) = None;
        r.map(|o| json!(o)).map_err(err)
    }

    fn restore_event(&self, t: &Throttle, phase: &str, done: usize, total: usize) {
        if t.due(phase) || done >= total {
            self.emit(Event::Restore { phase: phase.into(), done, total })
        }
    }

    fn import_event(&self, t: &Throttle, p: &crate::eagle::Progress) {
        if t.due(p.phase) {
            self.emit(Event::Import { phase: p.phase.into(), done: p.done, total: p.total, added: p.added, merged: p.merged, skipped: p.skipped, failed: p.failed })
        }
    }

    /// Stop a running import and wait (a few seconds at most: it stops
    /// between two items) until it has committed what it sealed.
    fn stop_import(&self) {
        if let Some(c) = lock(&self.importing).as_ref() {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        for _ in 0..600 {
            if lock(&self.importing).is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn close(&self) -> Result<(), Error> {
        self.close_with(true)
    }

    /// `release`: end the macOS bookmark access of the folder (opened at the start) with the library. The exit
    /// keeps it until the store has written its clean marker (`shutdown`).
    fn close_with(&self, release: bool) -> Result<(), Error> {
        self.stop_import();
        let (s, demo) = {
            let mut l = lock(&self.lib);
            // (one that waits for its password holds its folder too)
            l.locked = None;
            (l.session.take(), l.demo.take())
        };
        *lock(&self.offer) = None;
        if let Some(s) = s {
            s.detach();
            let _ = s.store().flush_now();
            // Nothing of this library stays decrypted in the temp folder (§4).
            let lib = s.lib_id();
            self.plain_clear(|c| c.lib == lib);
            if let Some(base) = demo {
                // The demo is gone with its folder (its store closed first: Windows keeps open files).
                s.stop_sync();
                let _ = s.store().shut();
                drop(s);
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        if std::fs::remove_dir_all(&base).is_ok() || !base.exists() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                });
            }
        }
        *self.model.write().unwrap_or_else(|e| e.into_inner()) = Model::default();
        lock(&self.blobs).clear();
        #[cfg(target_os = "macos")]
        if release {
            crate::macbookmark::release_library();
        }
        let _ = release;
        self.emit(Event::Closed);
        Ok(())
    }

    /// `close` with `forget`: the next start asks the password. The key is
    /// deleted after the close, when the sync engine (which renews a remembered
    /// key after a rekey) has stopped.
    fn close_and_forget(&self) -> Result<(), Error> {
        let dir = {
            let l = lock(&self.lib);
            l.session.as_ref().filter(|_| l.demo.is_none()).map(|s| s.dir())
        };
        self.close()?;
        if let Some(dir) = dir {
            if self.opts.dpapi {
                crate::dpapi::forget(&dir);
            }
            // No session now: this only turns the setting off and saves it.
            self.set_settings(SettingsPatch { remember_key: Some(false), ..Default::default() })?;
        }
        Ok(())
    }

    /// The host is exiting (owned: its window closed for good, tray "quit",
    /// the Windows session ending): withdraw a pairing code, stop syncing,
    /// close the library and mark its folder closed cleanly, so the next open
    /// here keeps this device's id (store `cleanRule`). Safe to call twice and
    /// with nothing open.
    pub fn shutdown(&self) {
        self.update.stop();
        let s = self.session();
        *lock(&self.offer) = None;
        let _ = self.close_with(false);
        if let Some(s) = s {
            s.stop_sync();
            let _ = s.store().shut();
        }
        #[cfg(target_os = "macos")]
        crate::macbookmark::release_library();
        // The app ends: every copy goes (what another app has open is removed at the next start).
        self.plain_clear(|_| true);
    }

    /// The app went to the background, where the system may stop it at any moment and end it without a word (iOS):
    /// leave the relay and put the library down ([`gleanash_store::Store::rest`]), so that the next start keeps this
    /// device's id. The library stays open. `false` when something is still changing it (an import, a rekey being
    /// followed): call it again.
    pub fn rest(&self) -> bool {
        let Some(s) = self.session() else {
            // One that waits for its password is an open folder too.
            return lock(&self.lib).locked.as_ref().is_none_or(|l| l.store.rest().is_ok());
        };
        // The library first: on a bad network it can take a while to leave the relay, and the time may be up before that. What
        // still comes in until then takes the mark back, so it is put down once more.
        let _ = s.store().rest();
        s.pause_sync();
        s.store().rest().is_ok() && s.store().is_resting()
    }

    /// In front again after [`Control::rest`]: back on the relay.
    pub fn wake(&self) {
        let Some(s) = self.session() else { return };
        if let Err(e) = s.resume_sync() {
            s.emit(Reply::Notice(e));
        }
    }

    /// The tags of the entries outside locked folders, the most used first, `most` at most: for a list that is not sealed (what
    /// the iPhone's share extension offers).
    pub fn open_tags(&self, most: usize) -> Vec<String> {
        let m = self.model.read().unwrap_or_else(|e| e.into_inner());
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for t in m.lib.items.iter().filter(|i| !i.deleted && i.vault.is_none()).flat_map(|i| &i.tags) {
            *uses.entry(t).or_default() += 1;
        }
        let mut tags: Vec<(&str, usize)> = uses.into_iter().collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        tags.into_iter().take(most).map(|t| t.0.to_string()).collect()
    }

    /// The decrypted originals of `ids` as files for dragging out
    /// (`plaincopies::Purpose::Drag`, the ledger of `plaincopies` keeps them):
    /// for a host that drags items out of its window (the OS drag only
    /// carries files on disk). Addresses-only items are skipped. This is the
    /// drag itself starting: the copies a `prepare_drag` made are the drag's now
    /// (no 30-second removal); [`Control::drag_done`] tells how it ended.
    pub fn drag_files(&self, ids: &[String]) -> Result<Vec<PathBuf>, Error> {
        let ids = &self.file_ids(ids); // a clip drags its original
        // Copies that were counted before (a drop of an earlier drag is still alive) stay counted; the ones only
        // prepared are not, until this drag ends in a drop.
        let counted: std::collections::HashSet<String> = {
            let un = self.plain_uncounted();
            self.plain.pc.list().into_iter().filter(|c| c.purpose == Purpose::Drag && !un.contains(&c.item)).map(|c| c.item).collect()
        };
        {
            let mut p = lock(&self.plain.preps);
            for (v, _) in p.iter_mut() {
                v.retain(|x| !ids.contains(x));
            }
            p.retain(|(v, _)| !v.is_empty());
        }
        lock(&self.plain.dragging).extend(ids.iter().filter(|i| !counted.contains(*i)).cloned());
        let r = self.drag_files_made(ids);
        self.plain_sync(false);
        r
    }

    /// The folder dragged-out files are kept in, when the setting is on.
    fn drag_keep(&self) -> Option<PathBuf> {
        if !drag_keep_supported() {
            return None;
        }
        self.drag_keep_dir().map(PathBuf::from)
    }

    /// The saved keep folder (`None`: off).
    pub fn drag_keep_dir(&self) -> Option<String> {
        lock(&self.cfg).drag_keep_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(String::from)
    }

    fn drag_files_made(&self, ids: &[String]) -> Result<Vec<PathBuf>, Error> {
        let s = self.need()?;
        let keep = self.drag_keep();
        let mut out = vec![];
        for it in self.items_of(ids) {
            if it.board.is_some() {
                continue;
            }
            // A link goes out as an internet shortcut; one whose address the shell may not get, not at all.
            if crate::export::is_address(&it) {
                if let Ok(p) = self.plain.pc.create_link_in(&s, &it, Purpose::Drag, keep.as_deref()) {
                    out.push(p);
                }
                continue;
            }
            if it.ext == "url" || !it.has_original() {
                continue;
            }
            out.push(self.plain.pc.create_in(&s, &it, Purpose::Drag, keep.as_deref(), &|m| self.emit(Event::OriginalWait { id: it.id.clone(), text: m, partial: false })).map_err(Error::failed)?);
        }
        Ok(out)
    }

    /// What dragging `ids` out hands over as **file promises** (macOS): per item the name of
    /// the file the receiver gets, its extension, and for a link the address (a `.webloc` and `public.url`). Nothing is
    /// decrypted here: the receiver asks for each file ([`Control::write_promise`]), so no `drag` copy exists. Same
    /// choice of items as [`Control::drag_files`] (a clip stands for its original, a board and an item with no original
    /// are left out).
    pub fn drag_promises(&self, ids: &[String]) -> Result<Vec<DragPromise>, Error> {
        self.need()?;
        let mut out = vec![];
        for it in self.items_of(&self.file_ids(ids)) {
            if it.board.is_some() {
                continue;
            }
            if crate::export::is_address(&it) {
                // A link the system may not get is not offered at all.
                if crate::export::webloc(&it.url).is_some() {
                    let stem = crate::demo::safe_name(&it.name);
                    let file_name = format!("{}.webloc", if stem.is_empty() { "link" } else { &stem });
                    out.push(DragPromise { id: it.id.clone(), file_name, ext: "webloc".into(), url: Some(it.url.clone()) });
                }
                continue;
            }
            if it.ext == "url" || !it.has_original() {
                continue;
            }
            out.push(DragPromise { id: it.id.clone(), file_name: crate::demo::safe_file_name(&it.full_name()), ext: it.ext.clone(), url: None });
        }
        Ok(out)
    }

    /// The receiver of a file promise asked for item `id` at `dest` (the folder it chose and the promised file name):
    /// write the plain original (a link: its `.webloc`) there, at once, nothing in the app's temp copies. A file
    /// that is already there and not empty stays: the new file gets the next free name the way Finder does (`name 2.ext`).
    /// Brings the original from another device first if needed (a promise's queue may wait for it). Returns the path
    /// written. An item that is gone or hidden since (trashed, a locked folder shut) is refused.
    pub fn write_promise(&self, id: &str, dest: &Path) -> Result<PathBuf, Error> {
        let s = self.need()?;
        let it = self.items_of(&[id.to_string()]).pop().filter(|i| i.board.is_none()).ok_or_else(|| Error::new("not_found", tr("항목이 없습니다")))?;
        let dest = free_destination(dest);
        let wrote = (|| -> Result<(), String> {
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&dest).map_err(|e| e.to_string())?;
            if crate::export::is_address(&it) {
                let bytes = crate::export::webloc(&it.url).ok_or_else(|| tr("웹 주소가 아닙니다").to_string())?;
                std::io::Write::write_all(&mut f, &bytes).map_err(|e| e.to_string())?;
            } else {
                let from = s.original_source(&it.id);
                s.ensure_original(&from, &|m| self.emit(Event::OriginalWait { id: it.id.clone(), text: m, partial: false }))?;
                let mut w = std::io::BufWriter::with_capacity(1 << 16, f);
                s.copy_file_to(&from, "original", &mut w)?;
                std::io::Write::flush(&mut w).map_err(|e| e.to_string())?;
            }
            Ok(())
        })();
        match wrote {
            Ok(()) => {
                crate::export::mark_from_internet(&dest);
                Ok(dest)
            }
            Err(e) => {
                // Half a file is not left behind.
                let _ = std::fs::remove_file(&dest);
                Err(Error::failed(e))
            }
        }
    }

    /// App start (§4): remove what the last run left, and the folders of earlier versions; the timer starts when
    /// something is put off. The host calls this once, in the process that stays (a second start of the program
    /// ends before it, and must not remove the running copy's files).
    pub fn plain_startup(&self) -> Report {
        let r = self.plain.pc.startup();
        self.plain_sync(false);
        r
    }

    /// The pointer went down on `ids` (the drag may start): decrypt their
    /// originals ahead. When no [`Control::drag_files`] follows within
    /// [`PlainTiming::prepare_ms`], the copies this made go (§4). Copies that
    /// were there already keep their own rule (unused for 15 minutes). Returns how many files.
    pub fn prepare_drag(&self, ids: &[String]) -> Result<usize, Error> {
        let ids = &self.file_ids(ids);
        let before: std::collections::HashSet<String> = self.plain.pc.list().into_iter().filter(|c| c.purpose == Purpose::Drag).map(|c| c.item).collect();
        let r = self.drag_files_made(ids);
        let fresh: Vec<String> = ids.iter().filter(|id| !before.contains(*id)).cloned().collect();
        if !fresh.is_empty() {
            let due = self.plain.pc.now() + lock(&self.plain.timing).prepare_ms;
            lock(&self.plain.preps).push((fresh, due));
        }
        self.plain_sync(true);
        r.map(|f| f.len())
    }

    /// The drag of `ids` ended at `target`. Not dropped outside (`DragTarget::None`, or it failed): its copies go at
    /// once. Dropped on the shell (`Shell`) or on an app (`App`), or with the keep setting off: whoever received the
    /// files may still read them, so the usual rule counts (unused for 15 minutes). With the setting on and an app
    /// drop, the copies from the keep folder are kept: out of the ledger, left where they are, never removed.
    pub fn drag_done(&self, ids: &[String], target: DragTarget) -> DragDone {
        let ids = &self.file_ids(ids);
        lock(&self.plain.dragging).retain(|i| !ids.contains(i));
        if target == DragTarget::None {
            let report = self.plain_clear(|c| c.purpose == Purpose::Drag && ids.contains(&c.item));
            return DragDone { report, kept: 0 };
        }
        let mut kept = 0;
        if target == DragTarget::App && self.drag_keep().is_some() {
            kept = self.plain.pc.keep_drag(ids);
        }
        // The copies count from now on (the line, the first-time toast); kept ones left the ledger.
        self.plain_sync(false);
        DragDone { report: Report::default(), kept }
    }

    /// The window was closed (to the tray): the person is done with what was
    /// decrypted for it, the copies of "open" and "drag" go (§4). What another app
    /// has open stays (`deferred`) and goes when it lets go. The `copy` copies stay:
    /// the clipboard may still be pasted from after the window is gone; they go when the
    /// clipboard changes ([`Control::clipboard_updated`]) or at the library's end.
    pub fn window_closed(&self) -> Report {
        self.plain_clear(|c| c.purpose != Purpose::Copy)
    }

    /// The host's listener heard the OS clipboard change (Windows: `WM_CLIPBOARDUPDATE`). When it no longer holds
    /// what the last `copy` put there (the counter differs), the `copy` copies go one minute from now, those
    /// made again meanwhile excepted (§4, [`PlainTiming::clip_ms`]). Our own copy jobs' changes do not count.
    pub fn clipboard_updated(&self) {
        let now = self.plain.pc.now();
        let changed = clip_check(&mut lock(&self.plain.clip), now, lock(&self.plain.timing).clip_ms);
        if changed {
            self.plain_sync(true);
        }
    }

    /// Tests: read the clipboard's counter from `f` (the real one is the OS's).
    pub fn set_clipboard_probe(&self, f: impl Fn() -> Option<u32> + Send + Sync + 'static) {
        lock(&self.plain.clip).probe = Box::new(f);
    }

    /// A `copy` job starts: until it ends the clipboard changes are its own.
    fn clip_copy_begin(&self) -> ClipCopy<'_> {
        lock(&self.plain.clip).copying += 1;
        ClipCopy { c: self, t0: self.plain.pc.now(), writes: crate::clip::last_write().0, done: false }
    }

    /// A `copy` job that started at `t0` ended; `wrote`: the clipboard counter right after what it put there.
    /// What the clipboard held before (if it was ours) is replaced: those copies go after the minute, the ones
    /// this job (re)made excepted. Then the clipboard is looked at once more: another app may have changed it
    /// while the job ran.
    fn clip_copy_end(&self, t0: u64, wrote: Option<u32>) {
        let (now, ms) = (self.plain.pc.now(), lock(&self.plain.timing).clip_ms);
        let mut cl = lock(&self.plain.clip);
        cl.copying = cl.copying.saturating_sub(1);
        if let Some(seq) = wrote {
            if cl.ours.is_some() {
                cl.due.push((now + ms, t0));
            }
            cl.ours = Some(seq);
        }
        clip_check(&mut cl, now, ms);
        drop(cl);
        self.plain_sync(true);
    }

    /// The times of the temp copies' rules (tests make them short or set `tick_ms` 0 and call [`Control::plain_tick`]).
    pub fn set_plain_timing(&self, t: PlainTiming) {
        *lock(&self.plain.timing) = t;
        self.plain_sync(true);
    }

    /// A test run (`GLEANASH_TEST_CONTROL=1`, never in a release: [`crate::TEST_HOOKS`]) may shorten the rules: `GLEANASH_TEST_PLAIN_TICK_MS`,
    /// `GLEANASH_TEST_PLAIN_IDLE_MS`, `GLEANASH_TEST_PLAIN_PREPARE_MS`, `GLEANASH_TEST_PLAIN_CLIP_MS`.
    fn plain_env(&self) {
        if !crate::TEST_HOOKS || std::env::var("GLEANASH_TEST_CONTROL").as_deref() != Ok("1") {
            return;
        }
        let get = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok());
        let mut t = lock(&self.plain.timing);
        t.tick_ms = get("GLEANASH_TEST_PLAIN_TICK_MS").unwrap_or(t.tick_ms);
        t.idle_ms = get("GLEANASH_TEST_PLAIN_IDLE_MS").unwrap_or(t.idle_ms);
        t.prepare_ms = get("GLEANASH_TEST_PLAIN_PREPARE_MS").unwrap_or(t.prepare_ms);
        t.clip_ms = get("GLEANASH_TEST_PLAIN_CLIP_MS").unwrap_or(t.clip_ms);
    }

    /// Remove the copies `pick` chooses, and tell the clients when the list changed.
    fn plain_clear(&self, pick: impl Fn(&CopyInfo) -> bool) -> Report {
        let r = self.plain.pc.clear_where(pick);
        self.plain_sync(false);
        r
    }

    /// Items trashed, deleted, merged away or hidden (a locked folder shut): their copies go (§4).
    fn plain_items_gone(&self, u: &crate::session::Update) {
        let mut ids: std::collections::HashSet<&str> = u.removed.iter().map(String::as_str).collect();
        ids.extend(u.replaced.iter().map(|(old, _)| old.as_str()));
        ids.extend(u.items.iter().filter(|i| i.deleted).map(|i| i.id.as_str()));
        if ids.is_empty() {
            return;
        }
        let r = self.plain.pc.clear_where(|c| ids.contains(c.item.as_str()));
        if r != Report::default() {
            self.plain_sync(false);
        }
    }

    /// `plain_copy_keep`: the person's choice for a file an app saved among the copies.
    fn plain_keep(&self, id: &str, action: &str, dir: Option<&str>) -> Answer {
        let pc = &self.plain.pc;
        let c = pc.foreign(id).ok_or_else(|| Error::new("not_found", tr("이 파일은 이미 없습니다")))?;
        let done = match action {
            "add" => {
                let s = self.need()?;
                // The library it was made for, else the open one (a file found at the start has none recorded).
                if !c.lib.is_empty() && c.lib != s.lib_id() {
                    return Err(Error::new("refused", tr("이 파일은 다른 스크랩북의 원본에서 풀린 것입니다. 내보내거나 버려 주세요")));
                }
                if pc.is_open(&c.path) {
                    return Err(Error::new("busy", tr("다른 앱이 열고 있어 지금은 옮길 수 없습니다")));
                }
                // The folder of the item it came from (when that item is still there and in one).
                let folder = self.model.read().unwrap_or_else(|e| e.into_inner()).lib.item(&c.item).and_then(|i| i.folders.first().cloned());
                s.add_path(&c.path, folder.as_deref(), "").map_err(Error::failed)?;
                pc.discard_foreign(&c.path).map_err(Error::failed)?;
                tr("스크랩북에 추가했습니다").to_string()
            }
            "export" => {
                let d = dir.map(str::trim).filter(|d| !d.is_empty()).ok_or_else(|| Error::new("bad_request", "plain_copy_keep export needs a dir"))?;
                pc.export_foreign(id, Path::new(d)).map_err(Error::failed)?;
                tr("내보냈습니다").to_string()
            }
            "discard" => {
                pc.discard_foreign(&c.path).map_err(Error::failed)?;
                tr("버렸습니다").to_string()
            }
            _ => return Err(Error::new("bad_request", format!("plain_copy_keep: unknown action {action}"))),
        };
        self.plain_sync(false);
        Ok(json!({"message": done}))
    }

    /// Items whose `drag` copy is not counted yet: prepared by a pointer-down and not dragged, or being dragged now.
    fn plain_uncounted(&self) -> std::collections::HashSet<String> {
        let mut u: std::collections::HashSet<String> = lock(&self.plain.preps).iter().flat_map(|(v, _)| v.iter().cloned()).collect();
        u.extend(lock(&self.plain.dragging).iter().cloned());
        u
    }

    /// Whether the person is told of this copy: not one made ahead of a drag that may never start, nor one in a drag
    /// that has not ended (a pointer-down on a picture alone must not say "unpacked").
    fn plain_counted(c: &CopyInfo, uncounted: &std::collections::HashSet<String>) -> bool {
        !(c.purpose == Purpose::Drag && !c.foreign && uncounted.contains(&c.item))
    }

    /// (copies of ours, of them put off, foreign files); the prepared and dragged ones are not in it.
    fn plain_counts(&self, l: &[CopyInfo]) -> (usize, usize, usize) {
        let un = self.plain_uncounted();
        let mine = || l.iter().filter(|c| Self::plain_counted(c, &un));
        (mine().filter(|c| !c.foreign).count(), mine().filter(|c| c.pending).count(), l.iter().filter(|c| c.foreign).count())
    }

    /// After anything that changed the copies: the `plain_copies` event when the list differs from the last one told,
    /// and the timer when something waits for it.
    fn plain_sync(&self, wake: bool) {
        let l = self.plain.pc.list();
        let un = self.plain_uncounted();
        let sig: Vec<(PathBuf, bool, bool, bool)> = l.iter().map(|c| (c.path.clone(), c.pending, c.foreign, !Self::plain_counted(c, &un))).collect();
        let changed = {
            let mut last = lock(&self.plain.last);
            let changed = *last != sig;
            *last = sig;
            changed
        };
        if changed {
            let (n, pending, foreign) = self.plain_counts(&l);
            self.emit(Event::PlainCopies { n, pending, foreign });
        }
        if l.iter().any(|c| !c.foreign && (c.pending || c.purpose != Purpose::Copy)) || !lock(&self.plain.preps).is_empty() || !lock(&self.plain.clip).due.is_empty() {
            self.plain_kick(wake);
        }
    }

    /// Start the timer thread if it is not running (it ends when nothing is left to wait for); `wake`: it plans again now.
    fn plain_kick(&self, wake: bool) {
        if lock(&self.plain.timing).tick_ms == 0 {
            return;
        }
        if self.plain.running.swap(true, Ordering::SeqCst) {
            if wake {
                *lock(&self.plain.wake.0) = true;
                self.plain.wake.1.notify_all();
            }
            return;
        }
        let (me, wake) = (self.me.clone(), self.plain.wake.clone());
        let spawned = std::thread::Builder::new().name("gl-plain".into()).spawn(move || loop {
            let wait = match me.upgrade() {
                Some(c) => c.plain_wait_ms(),
                None => return,
            };
            {
                let g = lock(&wake.0);
                let (mut g, _) = wake.1.wait_timeout_while(g, std::time::Duration::from_millis(wait), |woken| !*woken).unwrap_or_else(|e| e.into_inner());
                *g = false;
            }
            let Some(c) = me.upgrade() else { return };
            c.plain_tick();
            if !c.plain_timer_needed() {
                c.plain.running.store(false, Ordering::SeqCst);
                // Something came in between: carry on (unless a new thread was started).
                if !c.plain_timer_needed() || c.plain.running.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        });
        if spawned.is_err() {
            self.plain.running.store(false, Ordering::SeqCst);
        }
    }

    fn plain_timer_needed(&self) -> bool {
        self.plain.pc.timer_needed() || !lock(&self.plain.preps).is_empty() || !lock(&self.plain.clip).due.is_empty()
    }

    /// How long the timer sleeps: the interval, or less until the next `prepare_drag`'s or clipboard removal's time.
    fn plain_wait_ms(&self) -> u64 {
        let tick = lock(&self.plain.timing).tick_ms;
        let now = self.plain.pc.now();
        let next = lock(&self.plain.preps).iter().map(|(_, due)| due.saturating_sub(now)).min().unwrap_or(u64::MAX);
        let clip = lock(&self.plain.clip).due.iter().map(|(due, _)| due.saturating_sub(now)).min().unwrap_or(u64::MAX);
        tick.min(next).min(clip).max(20)
    }

    /// One round of the timer (§4): the copies of `prepare_drag`s that no drag followed go, copies another app has open
    /// count as used, the ones unused for [`PlainTiming::idle_ms`] go, and so does what was put off before.
    /// The thread calls this every [`PlainTiming::tick_ms`]; a test calls it with its own clock.
    pub fn plain_tick(&self) -> Report {
        let (idle, now) = (lock(&self.plain.timing).idle_ms, self.plain.pc.now());
        let mut due: Vec<String> = vec![];
        lock(&self.plain.preps).retain(|(ids, at)| {
            let past = *at <= now;
            if past {
                due.extend(ids.iter().cloned());
            }
            !past
        });
        let mut rep = Report::default();
        if !due.is_empty() {
            rep.add(self.plain.pc.clear_where(|c| c.purpose == Purpose::Drag && due.contains(&c.item)));
        }
        // The clipboard stopped holding our copies a minute ago: the ones not used since then go.
        let mut cuts: Vec<u64> = vec![];
        lock(&self.plain.clip).due.retain(|(at, cutoff)| {
            let past = *at <= now;
            if past {
                cuts.push(*cutoff);
            }
            !past
        });
        if let Some(cut) = cuts.into_iter().max() {
            rep.add(self.plain.pc.clear_where(|c| c.purpose == Purpose::Copy && !c.foreign && c.used < cut));
        }
        rep.add(self.plain.pc.tick(idle));
        self.plain_sync(false);
        rep
    }

    /// `plain_copies`: what exists, with no path. `expires` (Unix ms) is when an unused copy goes
    /// (`used` + the idle time; `null` for a clipboard copy and a foreign file).
    fn plain_list(&self) -> Value {
        let l = self.plain.pc.list();
        let (idle, now) = (lock(&self.plain.timing).idle_ms, self.plain.pc.now());
        let (n, pending, foreign) = self.plain_counts(&l);
        let un = self.plain_uncounted();
        let m = self.model.read().unwrap_or_else(|e| e.into_inner());
        let rows: Vec<Value> = l
            .iter()
            .map(|c| {
                let name = m.lib.item(&c.item).map(|i| i.full_name()).unwrap_or_default();
                let expires = (!c.foreign && c.purpose != Purpose::Copy).then(|| c.used + idle);
                json!({"id": c.id, "item": c.item, "name": name, "purpose": c.purpose, "created": c.created, "used": c.used, "expires": expires,
                       "size": c.size, "pending": c.pending, "foreign": c.foreign, "locked": c.vault.is_some(), "prepared": !Self::plain_counted(c, &un)})
            })
            .collect();
        json!({"now": now, "idle_ms": idle, "n": n, "pending": pending, "foreign": foreign, "copies": rows})
    }

    /// "이 기기의 데이터 지우기" after this device was disconnected (§13.8):
    /// close the library and delete its folder. Refused otherwise.
    fn wipe(&self) -> Answer {
        let s = self.need()?;
        if s.sync_status().removed_by.is_none() {
            return Err(Error::new("refused", "only after this device was disconnected"));
        }
        let dir = s.dir();
        drop(s);
        self.close()?;
        if self.remember().is_some() {
            crate::dpapi::forget(&dir);
        }
        std::fs::remove_dir_all(&dir).map_err(|e| Error::failed(e.to_string()))?;
        Ok(Value::Null)
    }

    // ------------------------------------------------------------ erase from this PC

    /// The library folder an erase would delete: the open library's, else the last one (a locked start has no session).
    /// Not the demo (its folder is temporary), and only a folder that holds a library.
    fn erase_library_dir(&self) -> Option<PathBuf> {
        let dir = {
            let l = lock(&self.lib);
            if l.demo.is_some() {
                return None;
            }
            l.session.as_ref().map(|s| s.dir())
        }
        .or_else(|| Some(PathBuf::from(lock(&self.cfg).last_library.clone())).filter(|p| !p.as_os_str().is_empty()))?;
        dir.join("library.json").exists().then_some(dir)
    }

    /// "Erase Gleanash from this PC", the first screen: what is there to delete and what deleting the library costs.
    fn erase_info(&self) -> Answer {
        let dir = self.erase_library_dir();
        let (bytes, complete) = dir.as_deref().map(|d| crate::erase::dir_size(d, 2_000_000)).unwrap_or((0, true));
        let s = self.session();
        let s_open = s.is_some();
        // What would be lost with the folder: this PC is the only archive, or holds originals no other device has.
        // A stopped engine knows nothing about the other devices: unknown, not "safe".
        let st = s.as_ref().map(|s| s.sync_status()).filter(|p| p.running);
        // `originals`: the original files in the folder (what "erase this device's data" deletes after a disconnect).
        let originals = s.as_ref().map(|s| s.store().status().originals);
        let (items, name) = match s {
            Some(_) => {
                let mut m = self.model.write().unwrap_or_else(|e| e.into_inner());
                (m.counts().all, m.lib.name.clone())
            }
            None => (0, String::new()),
        };
        Ok(json!({
            "library_dir": dir.map(|d| d.display().to_string()), "library_bytes": bytes, "library_bytes_complete": complete,
            "library_name": name, "items": items, "originals": originals,
            "open": s_open, "sole_archive": st.as_ref().map(|p| p.sole_archive), "local_only": st.as_ref().map(|p| p.local_only.len()),
            "app_dir": crate::dpapi::app_dir().map(|d| d.display().to_string()),
            "exe": crate::erase::own_exe().map(|d| d.display().to_string()),
        }))
    }

    /// The program's part of the erase (erase.rs): everything that can go while it runs, then the helper for the rest.
    /// What stays is listed in `left` (the page tells the person); a library folder that cannot be deleted stops the erase
    /// before the app data and keys go, so the person is not left with a library nobody can open.
    ///
    /// macOS: the same first part, plus every Keychain item of the app and this instance's plain
    /// copies; no helper and no "delete the program". The app data folder goes when the program ends (the shell's
    /// `finish_erase`), after the window's data and the library's clean close.
    fn erase(&self, library: bool, exe: bool) -> Answer {
        let lib_dir = if library { self.erase_library_dir() } else { None };
        // Close it (a clean close, the lock released) before anything is deleted. On the Mac the folder's bookmark access
        // is kept until the folder is deleted: the sandbox allows the delete only while it is open.
        let s = self.session();
        self.close_with(!cfg!(target_os = "macos"))?;
        if let Some(s) = s {
            s.stop_sync();
            let _ = s.store().shut();
        }
        let mut left: Vec<String> = Vec::new();
        let lib_deleted = lib_dir.as_ref().map(|dir| crate::erase::remove_path(dir));
        #[cfg(target_os = "macos")]
        crate::macbookmark::release_library();
        if let (Some(Err(e)), Some(dir)) = (&lib_deleted, &lib_dir) {
            return Err(Error::failed(trf!("스크랩북 폴더를 지우지 못했습니다: {0}", format!("{}: {e}", dir.display()))));
        }
        // The remembered library keys of every library, not only the open one's (Windows: the `keys` folder; the Mac: every
        // Keychain item of the app, in the data protection and the login keychain).
        if let Err(e) = crate::dpapi::forget_all() {
            left.push(e);
        }
        // The decrypted copies of this instance, also in a test profile (`plain_clear` ran for the open library at its close).
        #[cfg(target_os = "macos")]
        {
            self.plain_clear(|_| true);
            if let Err(e) = crate::erase::remove_path(self.plain.pc.root()) {
                left.push(format!("{}: {e}", self.plain.pc.root().display()));
            }
        }
        for d in crate::erase::temp_dirs() {
            if let Err(e) = crate::erase::remove_path(&d) {
                left.push(format!("{}: {e}", d.display()));
            }
        }
        #[cfg(not(target_os = "macos"))]
        let exe_path = {
            let exe_path = if exe { crate::erase::own_exe() } else { None };
            crate::erase::spawn_helper(exe_path.as_deref()).map_err(|e| Error::failed(trf!("지우기를 마치지 못했습니다: {0}", e)))?;
            exe_path
        };
        #[cfg(target_os = "macos")]
        let exe_path: Option<PathBuf> = {
            let _ = exe; // (no "delete the program" on the Mac: the person moves the app to the Trash)
            None
        };
        Ok(json!({"library_deleted": lib_dir.is_some(), "left": left, "exe": exe_path.map(|p| p.display().to_string())}))
    }

    // ------------------------------------------------------------ the rest

    fn library_relay(&self, s: &Session) -> String {
        s.sync_opts().map(|o| o.relay).filter(|r| !r.is_empty()).unwrap_or_else(|| lock(&self.cfg).relay())
    }

    /// [`Request::WebDrop`] with the bytes as they are, for a shell that holds
    /// them: no base64 there and back. Answers `{message, ids?}`.
    pub fn web_drop(&self, files: Vec<(String, Vec<u8>)>, url: Option<String>, src: Option<String>, folder: Option<String>) -> Answer {
        let s = self.need()?;
        self.job(&s, Job::WebDrop { files, url, src, folder })
    }

    /// What the clipboard holds, added to `folder` (as Ctrl+V in the window).
    fn paste(&self, folder: Option<String>) -> Answer {
        let s = self.need()?;
        match crate::clip::read().map_err(|e| Error::failed(trf!("클립보드를 읽지 못했습니다: {0}", e)))? {
            crate::clip::Pasted::Files(f) => self.job(&s, Job::Upload(f, folder)),
            crate::clip::Pasted::Image { w, h, rgba, source } => self.job(&s, Job::PasteImage(w, h, rgba, source, folder)),
            crate::clip::Pasted::Urls(urls) => {
                let (mut last, mut ids) = (Ok(Value::Null), Vec::new());
                for u in urls {
                    last = self.job(&s, Job::ImportUrl(u, folder.clone()));
                    if let Ok(v) = &last {
                        ids.extend(v["ids"].as_array().cloned().unwrap_or_default());
                    }
                }
                // The answer is the last address's, with the entries of all of them.
                last.map(|mut v| {
                    if !ids.is_empty() {
                        v["ids"] = Value::Array(ids);
                    }
                    v
                })
            }
            crate::clip::Pasted::Nothing => Err(Error::new("empty", tr("클립보드에 붙여넣을 그림, 파일, 웹 주소가 없습니다"))),
        }
    }

    fn settings(&self) -> Value {
        // The relay shown is the library's (the record's wins),
        // else the setting; `relay_move` is "devices on the new relay n/m" while a move is under way.
        let s = self.session();
        let relay = s.as_ref().map(|s| self.library_relay(s));
        let mv = s.as_ref().and_then(|s| s.relay_progress()).map(|p| json!({"moved": p.moved, "total": p.total, "left": p.left}));
        // `relay_down_min`: the main relay has said no `welcome` for 30 minutes or more (§3.9.4).
        let down = s.as_ref().and_then(|s| s.relay_outage());
        // `relay_cap`: the main relay closed this device out for a limit of the room (4008 / 4030).
        let cap = s.as_ref().and_then(|s| s.relay_cap());
        let c = lock(&self.cfg);
        // `relay_link`: the relay QR and the link behind "Copy link", for the library's relay now.
        let link = s.as_ref().zip(relay.as_deref()).filter(|(_, r)| !r.trim().is_empty()).and_then(|(s, r)| s.relay_link(&c.web_origin(), r));
        json!({"lang": c.lang, "remember_key": c.remember_key, "keep_running": c.keep_running, "autostart": c.autostart,
               "relay": relay.unwrap_or_else(|| c.relay()), "web_origin": c.web_origin(), "tunnel_mb": c.tunnel_mb, "direct": c.direct, "dpapi": crate::dpapi::AVAILABLE,
               "relay_move": mv, "relay_down_min": down.as_ref().map(|d| d.minutes), "relay_down_host": down.map(|d| d.host),
               "relay_cap": cap.map(|(code, at)| json!({"code": code, "at": at})),
               "relay_link": link, "build_relay": self.build_relay, "pair_build_relay": c.pair_build_relay,
               "update_auto": c.update_auto, "open_copy": c.open_copy, "drag_keep_dir": c.drag_keep_dir,
               "drag_keep_default": drag_keep_default(), "drag_keep_supported": drag_keep_supported()})
    }

    fn set_settings(&self, p: SettingsPatch) -> Answer {
        let o = &self.opts;
        let s = self.session();
        let mut c = lock(&self.cfg).clone();
        if let Some(l) = &p.lang {
            let lang = crate::i18n::Lang::from_code(l).ok_or_else(|| Error::new("bad_request", format!("language {l}")))?;
            c.lang = lang.code().into();
            crate::i18n::set_lang(lang);
        }
        if let Some(on) = p.keep_running {
            c.keep_running = on;
        }
        if let Some(on) = p.update_auto {
            c.update_auto = on;
            self.update.set_auto(on);
        }
        if let Some(on) = p.autostart {
            // The host writes Windows' startup entry from this setting.
            c.autostart = on;
            c.autostart_armed = true;
        }
        if let Some(on) = p.pair_build_relay {
            c.pair_build_relay = on;
        }
        if let Some(on) = p.open_copy {
            c.open_copy = on;
        }
        if let Some(dir) = &p.drag_keep_dir {
            c.drag_keep_dir = match dir {
                None => None,
                Some(raw) => Some(check_keep_dir(raw).map_err(|e| Error::new("bad_request", e))?.display().to_string()),
            };
        }
        if let Some(rk) = p.remember_key {
            c.remember_key = rk;
            if let (Some(s), true) = (&s, o.dpapi) {
                if rk {
                    crate::dpapi::remember(&s.dir(), &s.lib_id(), &s.data_key()).map_err(Error::failed)?;
                } else {
                    crate::dpapi::forget(&s.dir());
                }
            }
        }
        if p.relay.is_some() || p.web_origin.is_some() || p.tunnel_mb.is_some() || p.direct.is_some() {
            // The field may hold a relay link: its `m` is checked against this library's keys, and `r` goes on as the address.
            let typed = match (&p.relay, &s) {
                (Some(raw), Some(s)) => Some(s.relay_from_field(raw).map_err(|e| Error::new("relay_check", e.message()))?),
                (Some(raw), None) if crate::relaymove::parse_link(raw).is_some() => return Err(Error::new("relay_check", crate::relaymove::RelayError::NotLibraryLink.message())),
                (raw, _) => raw.clone(),
            };
            let relay = typed.unwrap_or_else(|| s.as_ref().map(|s| self.library_relay(s)).unwrap_or_else(|| c.relay()));
            let web = p.web_origin.clone().unwrap_or_else(|| c.web_origin());
            let mb = p.tunnel_mb.unwrap_or(c.tunnel_mb).to_string();
            let (r, w, n) = crate::config::check_sync_settings(&relay, &web, &mb).map_err(|e| Error::new("bad_request", e))?;
            let direct = p.direct.unwrap_or(c.direct);
            // A changed address is checked before it is saved:
            // a failed check refuses the whole save, with the reason.
            let now = s.as_ref().map(|s| self.library_relay(s)).unwrap_or_else(|| c.relay());
            if o.sync && !r.is_empty() && !crate::relaymove::same_relay(&r, &now) {
                crate::relaymove::precheck(&r, &w, crate::relaymove::PRECHECK_TIMEOUT).map_err(|e| Error::new("relay_check", e.message()))?;
            }
            crate::config::apply_sync_settings_in(&o.app, &mut c, if o.sync { s.as_ref() } else { None }, r, w, n, direct).map_err(Error::failed)?;
        }
        if let Ok(b) = serde_json::to_vec_pretty(&c) {
            let _ = std::fs::write(o.app.join("config.json"), b);
        }
        *lock(&self.cfg) = c;
        Ok(self.settings())
    }

    /// The demo never syncs (`adopt_as` starts no sync for it), so a device paired to it would
    /// get nothing: refuse with `demo` while the demo is the open library.
    fn refuse_demo_pairing(&self) -> Result<(), Error> {
        let l = lock(&self.lib);
        if l.session.is_some() && l.demo.is_some() {
            return Err(Error::new("demo", tr("데모 스크랩북은 다른 기기와 연결할 수 없습니다")));
        }
        Ok(())
    }

    /// "기기 추가": offer the library on the relay; the code and the outcome
    /// come as `pair_code` / `pair_done` / `pair_failed` events.
    fn pair_offer(&self, password: Option<&str>, restored: bool) -> Answer {
        self.refuse_demo_pairing()?;
        let s = self.need()?;
        let relay = self.library_relay(&s);
        if relay.is_empty() {
            return Err(Error::new("no_relay", tr("릴레이 주소가 설정되지 않아 기기를 추가할 수 없습니다. 메뉴 → 동기화 설정에서 넣어 주세요")));
        }
        let opts = s.pair_opts(password, restored).map_err(|e| match password {
            None => Error::new("password_needed", e),
            Some(_) => archive_err(e),
        })?;
        let b = s.pair_bundle(&relay).map_err(Error::failed)?;
        *lock(&self.offer) = None;
        lock(&self.pair_said).clear();
        let cell: Arc<OnceLock<Arc<Mutex<OfferState>>>> = Arc::new(OnceLock::new());
        let (c2, me) = (cell.clone(), self.me.clone());
        // The link: `r`/`m` when the library is not on the build relay. The room: also on the build
        // relay then, unless the setting says no, so a typed code still finds it.
        *lock(&self.pair_extra) = s.pair_link_extra(&relay, &self.build_relay);
        let also: Vec<String> = if lock(&self.cfg).pair_build_relay && !self.build_relay.trim().is_empty() && !crate::relaymove::same_relay(&relay, &self.build_relay) { vec![self.build_relay.trim().to_string()] } else { vec![] };
        let o = OfferUi::start_member(&relay, &also, b, Some(crate::member::member_fn(&s, opts)), move || {
            if let (Some(st), Some(c)) = (c2.get(), me.upgrade()) {
                let st = st.lock().unwrap_or_else(|e| e.into_inner()).clone();
                c.pair_event(st);
            }
        });
        let _ = cell.set(o.state.clone());
        let st = o.state();
        *lock(&self.offer) = Some(o);
        self.pair_event(st);
        Ok(Value::Null)
    }

    /// The pairing offer's state, as an event (each change once).
    pub fn pair_event(&self, st: OfferState) {
        let (said, ev) = match st {
            OfferState::Starting => return,
            OfferState::Showing { code, until, build_down } => {
                let link = crate::sync::pairing_link(&lock(&self.cfg).web_origin(), &code) + &lock(&self.pair_extra);
                let seconds = until.saturating_duration_since(std::time::Instant::now()).as_secs();
                (format!("code {code} {build_down}"), Event::PairCode { code, link, seconds, build_down })
            }
            OfferState::Paired(n) => (format!("paired {n}"), Event::PairDone { name: n }),
            OfferState::Failed(e) => (format!("failed {e}"), Event::PairFailed { error: e }),
        };
        {
            let mut p = lock(&self.pair_said);
            if *p == said {
                return;
            }
            *p = said;
        }
        self.emit(ev);
    }

    /// The whole state at once (end-to-end checks; a UI pages with `list`).
    fn state(&self) -> Value {
        let s = self.session();
        let l = lock(&self.lib);
        let m = self.model.read().unwrap_or_else(|e| e.into_inner());
        let items: Vec<Value> = m.lib.items.iter().map(|it| m.item(it)).collect();
        let (v, digest, records) = match &s {
            Some(s) => s.store().with(|r| (serde_json::to_value(r.vector()).unwrap_or_default(), json!(r.digest()), json!(r.records().filter(|x| x.is_live()).count()))),
            None => (Value::Null, Value::Null, Value::Null),
        };
        json!({
            "open": s.is_some(),
            "loaded": m.loaded,
            "start": {"mode": "", "busy": false, "error": l.error, "locked": l.locked.is_some()},
            "name": s.as_ref().map(|_| m.lib.name.clone()),
            "rev": m.rev,
            "items": items,
            "folders": m.folders(),
            "hidden": m.info.hidden,
            "device": m.info.device,
            "devices": m.info.devices.iter().map(|d| json!({"id": d.id, "name": d.doc.name, "this": d.this})).collect::<Vec<_>>(),
            "sync": peers_json(&m.peers),
            // The version vector (as the web app's `L.store.info().v`).
            "v": v,
            "digest": digest,
            "records": records,
        })
    }

    // ------------------------------------------------------------ streams

    /// The decrypted preview or original of entry `id`, in memory. A preview
    /// not here is asked from the connected devices (`preview_remote`, then
    /// `blob` when it arrived) and answered `not_here`; an original not here
    /// is `not_here` too (`fetch_original` brings it). Never written to disk.
    pub fn blob(&self, id: &str, which: Which) -> Result<Blob, Error> {
        self.blob_tagged(id, which, None)
    }

    /// [`Control::blob`] for the playback `tag` (the `?c=<tag>` of the player's
    /// URL): an original still arriving keeps the ranges it asks ahead for under
    /// that tag, up to a limit, until [`Control::release_ranges`] says the
    /// viewer closed.
    pub fn blob_tagged(&self, id: &str, which: Which, tag: Option<&str>) -> Result<Blob, Error> {
        let s = self.need()?;
        let key = (id.to_string(), which);
        if which == Which::Original {
            if let Some(b) = lock(&self.blobs).get(&key) {
                return Ok(b);
            }
        }
        let src = s.blob_source(id, which.kind());
        if !s.store().has_blob(&src, which.kind()) {
            if which == Which::Original {
                if let Some(b) = self.part_blob(&s, id, tag)? {
                    return Ok(b);
                }
            }
            if which == Which::Preview && s.want_preview(id) {
                self.emit(Event::PreviewRemote { id: id.to_string() });
            }
            return Err(Error::new("not_here", if which == Which::Original { s.where_text() } else { tr("이 파일은 아직 이 기기에 없습니다").into() }));
        }
        let _one = (which == Which::Original).then(|| lock(&self.decrypting));
        if which == Which::Original {
            if let Some(b) = lock(&self.blobs).get(&key) {
                return Ok(b);
            }
        }
        let b = match which {
            Which::Preview => {
                let data = s.read_file(id, which.name()).map_err(Error::failed)?;
                Blob { id: id.to_string(), which, mime: sniff_mime(&data).to_string(), src: Src::Mem(Arc::new(data)) }
            }
            Which::Original => {
                // Opened, not decrypted: ranges decrypt their segments (docs/FILE_FORMAT.md).
                let (rec, r) = s.file_reader(id, which.name()).map_err(Error::failed)?;
                let mime = match self.model.read().unwrap_or_else(|e| e.into_inner()).lib.item(id).map(|i| i.mime.clone()).filter(|m| !m.is_empty()) {
                    Some(m) => m,
                    None => sniff_mime(&r.read_range(0, 64).map_err(|e| Error::failed(s.file_failed(&rec, BlobKind::Original, e)))?).into(),
                };
                Blob { id: id.to_string(), which, mime, src: Src::File(Arc::new(r), rec, Arc::downgrade(&s)) }
            }
        };
        if which == Which::Original {
            lock(&self.blobs).put(key, b.clone());
        }
        Ok(b)
    }

    /// An original that is not here but is being received and can be read as
    /// it arrives: opened over the prefix
    /// whose segments passed their tags. `Ok(None)`: nothing like that (go on
    /// as an original that is not here). Not cached: the next request opens
    /// the part again, or the placed file once it is complete.
    ///
    /// Errors: `not_yet` (with the download's generation) when not even the
    /// header is verified; `part_changed` when the download was discarded or
    /// restarted and the original is still not in place.
    fn part_blob(&self, s: &Arc<Session>, id: &str, tag: Option<&str>) -> Result<Option<Blob>, Error> {
        use crate::session::session_files::PartOpenError as E;
        match s.open_part(id, tag) {
            Ok(p) => {
                let mime = match self.model.read().unwrap_or_else(|e| e.into_inner()).lib.item(id).map(|i| i.mime.clone()).filter(|m| !m.is_empty()) {
                    Some(m) => m,
                    // The first segment may not be verified yet: no guess then.
                    None => p.file.read_range(0, 64).map(|b| sniff_mime(&b).to_string()).unwrap_or_else(|_| "application/octet-stream".into()),
                };
                Ok(Some(Blob { id: id.to_string(), which: Which::Original, mime, src: Src::Part(Arc::new(p.file), p.part, p.record, Arc::downgrade(s)) }))
            }
            Err(E::None) => Ok(None),
            Err(E::NotYet { generation }) => Err(Error::not_yet(generation)),
            // Finished in between: the placed file answers.
            Err(E::Changed { .. }) if s.store().has_blob(&s.blob_source(id, BlobKind::Original), BlobKind::Original) => Ok(None),
            Err(E::Changed { generation }) => Err(Error::part_changed(generation)),
            Err(E::Failed(m)) => Err(Error::failed(m)),
        }
    }

    /// The viewer of these playbacks closed (`shell {op: "cancel"}`; `None`: the
    /// webview went away): the memory ranges they asked ahead for are dropped.
    pub fn release_ranges(&self, tags: Option<&[String]>) {
        if let Ok(s) = self.need() {
            s.store().release_ranges(tags);
        }
    }

    /// One request of a stream: the whole file, or `range` = (start, end
    /// inclusive or open) as in an HTTP Range header, at most `MAX_CHUNK`.
    pub fn stream(&self, id: &str, which: Which, range: Option<(u64, Option<u64>)>) -> Result<Chunk, Error> {
        let b = self.blob(id, which)?;
        match range {
            None => b.all(),
            Some((start, end)) => b.range(start, end),
        }
    }

    /// The `lhvC` box types to hide from a player in `chunk` of the original
    /// `blob` (file offsets, for [`crate::moov::mask`]).
    /// Read from the `moov` once per original and remembered. An original
    /// still arriving is read when the answered bytes overlap its `moov`, and
    /// is `not_yet` (nothing remembered) while all of the `moov` does not read.
    pub fn lhvc_patches(&self, blob: &Blob, chunk: &Chunk) -> Result<Arc<Vec<u64>>, Error> {
        Ok(self.moov_found(blob, chunk.start, chunk.end)?.0)
    }

    /// [`crate::moov::scan`] of the bytes `start..end` of `blob`, once per
    /// original: the `lhvC` offsets and whether there is a video track.
    fn moov_found(&self, blob: &Blob, start: u64, end: u64) -> Result<(Arc<Vec<u64>>, bool), Error> {
        let drops = {
            let c = lock(&self.blobs);
            if let Some(f) = c.lhvc.get(&blob.id) {
                return Ok(f.clone());
            }
            c.drops
        };
        let Some(found) = crate::moov::scan(blob.len(), start, end, &mut |off, n| blob.exact(off, n))? else {
            return Ok(Default::default());
        };
        let found = (Arc::new(found.lhvc), found.video);
        let mut c = lock(&self.blobs);
        if c.drops == drops {
            c.lhvc.insert(blob.id.clone(), found.clone());
        }
        Ok(found)
    }

    /// `moov_survey`: the video originals of the open library by where their `moov` box is.
    fn moov_survey(&self) -> Answer {
        use crate::moov::{classify, is_candidate, Survey};
        let s = self.need()?;
        // The ids of the candidates; the model lock is not held while files are read.
        let cands: Vec<String> = {
            let m = self.model.read().unwrap_or_else(|e| e.into_inner());
            m.lib.items.iter().filter(|i| !i.deleted && is_candidate(&i.ext, &i.mime)).map(|i| i.id.clone()).collect()
        };
        let mut sv = Survey::new();
        for id in cands {
            if !s.store().has_blob(&s.original_source(&id), BlobKind::Original) {
                sv.absent();
                continue;
            }
            let Ok((_, r)) = s.file_reader(&id, "original") else {
                sv.add(0, Err("open".into()), 0);
                continue;
            };
            let len = r.len();
            let mut asked = 0u64;
            let res = classify(len, &mut |off, n| {
                asked += n;
                r.read_range(off, n).map_err(|e| e.to_string())
            });
            sv.add(len, res, asked);
        }
        Ok(serde_json::to_value(sv.finish()).unwrap_or_default())
    }

    /// Bytes of decrypted originals held for streams (tests, diagnostics).
    pub fn cached_bytes(&self) -> usize {
        lock(&self.blobs).bytes
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // The timer thread (it holds no strong reference) ends at once.
        *lock(&self.plain.wake.0) = true;
        self.plain.wake.1.notify_all();
        self.update.stop();
        if let Some(s) = self.lib.get_mut().unwrap_or_else(|e| e.into_inner()).session.take() {
            s.detach();
            let _ = s.store().flush_now();
        }
    }
}

/// The answer line for request `id`.
pub fn answer(id: &Value, r: Answer) -> Value {
    match r {
        // `result` is moved in, not copied (a page of 1,000 items).
        Ok(v) => {
            let mut o = serde_json::Map::new();
            o.insert("v".into(), json!(VERSION));
            o.insert("id".into(), id.clone());
            o.insert("ok".into(), Value::Bool(true));
            o.insert("result".into(), v);
            Value::Object(o)
        }
        Err(e) => {
            let mut o = json!({"v": VERSION, "id": id, "ok": false, "code": e.code, "error": e.message});
            if let (Some(g), Some(m)) = (e.generation, o.as_object_mut()) {
                m.insert("generation".into(), json!(g));
            }
            o
        }
    }
}

/// An event line.
pub fn event_json(e: &Event) -> Value {
    let mut v = serde_json::to_value(e).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.insert("v".into(), json!(VERSION));
    }
    v
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
