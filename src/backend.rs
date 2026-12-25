//! Talking to the library: the local library folder (end-to-end encrypted,
//! see `session.rs` and `crypto.rs`), or the built-in demo.
//! All slow work happens on background threads; the window never waits.
//! No UI types here: pictures are [`Image`] (RGBA bytes), and every reply goes
//! to the caller's [`Sink`], which also wakes its window.

use crate::fetch::Page;
use crate::i18n::tr;
use crate::session::{PeerStatus, Session, Update};
use gleanash_shared::*;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

pub type Res<T> = Result<T, String>;

/// A decoded picture: `size` = [width, height], `rgba` = 4 bytes per pixel,
/// not premultiplied, rows top to bottom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Image {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

impl Image {
    /// Bytes held by the pixels.
    pub fn bytes(&self) -> usize {
        self.rgba.len()
    }
}

/// Where the worker's and the session's replies go (any thread). The
/// command dispatcher turns them into events.
pub type Sink = Arc<dyn Fn(Reply) + Send + Sync>;

/// A finished preview: its bytes (JPEG/PNG), the picture's width and height,
/// its palette and the share of each palette colour.
pub type MadePreview = (Vec<u8>, u32, u32, Vec<[u8; 3]>, Vec<u8>);

/// Make a preview on this computer: with the `image` crate, else with the system's
/// decoder (`wic`: WIC on Windows, ImageIO on macOS) for the formats it does not
/// read (TIFF, AVIF, HEIC, JXL, ICO).
pub fn make_preview(bytes: &[u8]) -> Option<MadePreview> {
    upright(bytes).and_then(|img| preview_of(&img)).or_else(|| preview_of(&crate::wic::decode(bytes)?))
}

/// The picture in `bytes`, turned as its EXIF says; of a moving one the first frame.
fn upright(bytes: &[u8]) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut dec = reader.into_decoder().ok()?;
    let orient = dec.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(dec).ok()?;
    if let Some(o) = orient {
        img.apply_orientation(o);
    }
    Some(img)
}

/// Whether two files show the same picture, at whatever size and compression
/// width to height within 2 %, and the 64-bit
/// difference hashes of their 32×32 grey versions at most 10 bits apart.
pub fn same_picture(a: &[u8], b: &[u8]) -> bool {
    let (Some(a), Some(b)) = (upright(a), upright(b)) else { return false };
    Look::of(&a).same(&Look::of(&b))
}

/// What [`same_picture`] compares of a decoded picture: its shape and difference hash.
pub(crate) struct Look {
    shape: f64,
    hash: u64,
}

impl Look {
    pub(crate) fn of(img: &image::DynamicImage) -> Look {
        Look { shape: f64::from(img.width()) / f64::from(img.height().max(1)), hash: difference_hash(img) }
    }

    /// The file `bytes` decoded and turned upright (of a moving one the first frame).
    pub(crate) fn of_file(bytes: &[u8]) -> Option<Look> {
        upright(bytes).map(|i| Look::of(&i))
    }

    pub(crate) fn same(&self, o: &Look) -> bool {
        (self.shape - o.shape).abs() <= 0.02 * self.shape.max(o.shape) && (self.hash ^ o.hash).count_ones() <= 10
    }
}

fn difference_hash(img: &image::DynamicImage) -> u64 {
    let mut small = img.thumbnail_exact(32, 32).to_rgba8();
    // Over mid grey: a shape drawn only in the alpha channel still shows, black or white.
    for p in small.pixels_mut() {
        let a = u32::from(p[3]);
        for c in 0..3 {
            p[c] = ((u32::from(p[c]) * a + 128 * (255 - a)) / 255) as u8;
        }
    }
    let g = image::imageops::resize(&image::imageops::grayscale(&small), 9, 8, image::imageops::FilterType::Triangle);
    (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).fold(0, |h, (x, y)| h << 1 | u64::from(g.get_pixel(x, y)[0] < g.get_pixel(x + 1, y)[0]))
}

/// The preview of a picture already decoded (and turned upright): 640 px, JPEG (PNG when it has
/// alpha), with its size and palette. A video's frame from the shell (`shellthumb`) comes here.
pub fn preview_of(img: &image::DynamicImage) -> Option<MadePreview> {
    let (w, h) = (img.width(), img.height());
    let (pal, pal_w) = crate::demo::palette(img);
    let thumb = img.thumbnail(640, 640);
    let mut out = Vec::new();
    if thumb.color().has_alpha() {
        thumb.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    } else {
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
        thumb.to_rgb8().write_with_encoder(enc).ok()?;
    }
    Some((out, w, h, pal, pal_w))
}

#[derive(Clone)]
pub enum Backend {
    Local(Arc<Session>),
    Demo(Arc<Mutex<crate::demo::Demo>>),
}

impl Backend {
    pub fn label(&self) -> String {
        match self {
            Backend::Local(s) => s.dir().display().to_string(),
            Backend::Demo(_) => tr("데모 스크랩북").into(),
        }
    }
}

pub enum Job {
    Library,
    Rev,
    Thumb(String),
    Original(String),
    Patch(String, ItemPatch),
    Batch(BatchRequest, String),
    CreateFolder(String, Option<String>),
    UpdateFolder(String, FolderRequest),
    DeleteFolder(String),
    EmptyTrash,
    RenameLibrary(String),
    Upload(Vec<PathBuf>, Option<String>),
    ImportUrl(String, Option<String>),
    /// Find the PDF of a paper link item again.
    RefindPdf(String),
    /// A picture dragged out of a browser: the
    /// files that came with the drag (name, bytes), the address of the link it
    /// was in, the address of the picture itself, and the folder.
    WebDrop { files: Vec<(String, Vec<u8>)>, url: Option<String>, src: Option<String>, folder: Option<String> },
    /// Ctrl/⌘+C: put these pictures' files (and the picture) on the clipboard.
    Copy(Vec<Item>),
    /// Ctrl/⌘+V of a picture: (width, height, RGBA, address it came from, folder).
    PasteImage(usize, usize, Vec<u8>, Option<String>, Option<String>),
    Export(Vec<Item>, PathBuf),
    OpenOriginal(Item),
    /// Give a folder a password, or a new one if it is open (its pictures get that key).
    LockFolder(String, String),
    /// Open a locked folder for this session.
    UnlockFolder(String, String),
    /// Close an opened locked folder again.
    Relock(String),
    /// Remove a folder's password (it must be open).
    RemoveLock(String),
    /// An old password of a folder (vault record id, password), for items sealed with it.
    OpenOldKey(String, String),
    /// Change the library password: (old, new).
    ChangePassword(String, String),
    /// Rename this device in the device list.
    RenameDevice(String),
    /// After a divergence: reconnect and compare everything again.
    CompareAgain,
    /// "정리" of a merged entry: keep its representative, delete the other records.
    Tidy(String),
}

pub enum Reply {
    /// The whole library (demo).
    Library(Res<Library>),
    /// What changed in the local library (merged and decrypted).
    Update(Box<Update>),
    Peers(PeerStatus),
    /// Something to tell the person once (a folder lifted, password changed elsewhere…).
    Notice(String),
    /// A preview or original arrived from another device (or a damaged one was dropped).
    BlobArrived(String),
    /// The preview is not here; it was asked from the connected devices.
    ThumbRemote(String),
    /// A preview job not done: off screen by the time a worker got to it
    /// (`Worker::set_thumb_filter`); ask again when it is wanted.
    ThumbSkipped(String),
    /// The original for the large view is on its way (progress text).
    OriginalWait(String, String),
    Rev(Res<u64>),
    Thumb(String, Res<Image>),
    Original(String, Res<Image>),
    /// The entries an add stored (new ones, or those its files were merged into), before its `Changed`.
    Added(Vec<String>),
    /// A change was made; the message is shown to the person (empty = quiet).
    Changed(Res<String>),
    FolderCreated(Res<Folder>),
    Progress(String),
}

/// Which previews are still wanted (by id), asked by the worker before it decodes one.
pub type ThumbFilter = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub struct Worker {
    general: Sender<Job>,
    thumbs: Sender<Job>,
    session: Option<Arc<Session>>,
    filter: Arc<std::sync::RwLock<Option<ThumbFilter>>>,
}

/// Tell `sink` about everything the open library does (also from its own
/// threads: remote changes, sync status), fill address-only items and
/// content hashes in the background, and start syncing (`sync`). Undone by
/// `Session::detach`.
pub fn attach_session(s: &Arc<Session>, sink: Sink, sync: Option<crate::sync::SyncOpts>) {
    s.auto_fill.store(true, std::sync::atomic::Ordering::Relaxed);
    s.auto_backfill.store(true, std::sync::atomic::Ordering::Relaxed);
    // Also while the window is hidden in the tray: the tray status follows.
    s.attach(Box::new(move |r| sink(r)));
    if let Some(o) = sync {
        let s = s.clone();
        std::thread::spawn(move || {
            if let Err(e) = s.start_sync(o) {
                eprintln!("sync: {e}");
            }
        });
    }
}

impl Worker {
    /// `sync`: how to run the sync engine of a local library (started once the
    /// window is attached; stopped when the worker goes). Replies go to `sink`.
    pub fn start(backend: Backend, sink: Sink, sync: Option<crate::sync::SyncOpts>) -> Worker {
        let (gtx, grx) = channel::<Job>();
        let (ttx, trx) = channel::<Job>();
        let grx = Arc::new(Mutex::new(grx));
        let trx = Arc::new(Mutex::new(trx));
        let filter: Arc<std::sync::RwLock<Option<ThumbFilter>>> = Default::default();
        for (rx, n) in [(grx, 2), (trx, 4)] {
            for _ in 0..n {
                let rx = rx.clone();
                let sink = sink.clone();
                let b = backend.clone();
                let filter = filter.clone();
                std::thread::spawn(move || loop {
                    let job = match rx.lock().unwrap_or_else(|e| e.into_inner()).recv() {
                        Ok(j) => j,
                        Err(_) => return,
                    };
                    if let Job::Thumb(id) = &job {
                        let f = filter.read().unwrap_or_else(|e| e.into_inner()).clone();
                        if f.is_some_and(|f| !f(id)) {
                            sink(Reply::ThumbSkipped(id.clone()));
                            continue;
                        }
                    }
                    let send = |r: Reply| sink(r);
                    match &b {
                        Backend::Demo(d) => crate::demo::run(d, job, &send),
                        Backend::Local(s) => run(s, &crate::plaincopies::PlainCopies::for_app(&s.app), job, &send),
                    }
                });
            }
        }
        let mut session = None;
        if let Backend::Local(s) = &backend {
            attach_session(s, sink, sync);
            session = Some(s.clone());
        }
        Worker { general: gtx, thumbs: ttx, session, filter }
    }

    /// Skip preview jobs whose id `f` no longer wants (scrolled away while queued).
    pub fn set_thumb_filter(&self, f: ThumbFilter) {
        *self.filter.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    pub fn send(&self, job: Job) {
        let q = match job {
            Job::Thumb(_) => &self.thumbs,
            _ => &self.general,
        };
        let _ = q.send(job);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(s) = &self.session {
            s.detach();
        }
    }
}

fn file_name_of(u: &str) -> String {
    let n = crate::fetch::file_name(u);
    if n.is_empty() {
        "image".into()
    } else {
        n
    }
}

/// The name a dropped file gets: its own, or that of a pasted picture when the
/// browser gave none or only `image.png` (as `web/js/5b-clipboard.js` does).
fn dropped_name(name: &str, bytes: &[u8]) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let generic = stem.is_empty() || (stem.eq_ignore_ascii_case("image") && ["png", "jpg", "jpeg", "gif", "webp"].iter().any(|e| ext.eq_ignore_ascii_case(e)));
    if !generic {
        return name.to_string();
    }
    let ext = image::guess_format(bytes).ok().and_then(|g| g.extensions_str().first().copied()).unwrap_or("png");
    let pasted = crate::clip::pasted_name();
    format!("{}.{ext}", pasted.strip_suffix(".png").unwrap_or(&pasted))
}

/// What an add of several files says.
/// An original of `size` plain bytes is over what another device accepts
/// (sealed, [`gleanash_sync::MAX_ORIGINAL`]): it stays on this PC.
pub(crate) fn too_big_to_send(size: u64) -> bool {
    gleanash_fileseal::sealed_len(size) > gleanash_sync::MAX_ORIGINAL
}

fn added_message(ok: usize, merged: usize, errs: &[String]) -> String {
    let msg = if errs.is_empty() { trf!("{0}개를 추가했습니다", ok) } else { trf!("{0}개 추가, {1}개 실패: {2}", ok, errs.len(), errs[0]) };
    match merged {
        0 => msg,
        _ if ok == 0 && errs.is_empty() => tr("이미 스크랩북에 있어 합쳤습니다").to_string(),
        _ => format!("{msg} · {}", trf!("{0}개는 이미 스크랩북에 있어 합쳤습니다", merged)),
    }
}

/// [`Job::WebDrop`]: the items at once from the bytes that came, nothing
/// downloaded here (the session looks at the addresses afterwards).
fn web_drop(s: &Session, files: Vec<(String, Vec<u8>)>, url: Option<String>, src: Option<String>, folder: Option<&str>, send: &dyn Fn(Reply)) {
    // A video page: a link item whose preview is the picture.
    let video = url.as_deref().filter(|u| crate::fetch::video_page(u, src.as_deref()));
    let results: Vec<Res<(Item, bool)>> = match (video, files.first()) {
        (Some(url), Some((_, bytes))) => vec![s.add_dropped_link(url, bytes, folder)],
        _ => {
            let origin = src.clone().or_else(|| url.clone()).unwrap_or_default();
            let mut from: Vec<String> = src.iter().chain(url.iter()).cloned().collect();
            from.dedup();
            files.iter().map(|(name, bytes)| s.add_dropped(bytes, &dropped_name(name, bytes), folder, &origin, from.clone(), false)).collect()
        }
    };
    let (mut ok, mut merged, mut errs, mut ids, mut name) = (0, 0, Vec::new(), Vec::new(), String::new());
    for r in results {
        match r {
            Ok((it, was)) => {
                *(if was { &mut merged } else { &mut ok }) += 1;
                ids.push(it.id);
                name = it.name;
            }
            Err(e) => errs.push(e),
        }
    }
    send(Reply::Added(ids));
    send(Reply::Changed(match (ok, merged, errs.len()) {
        (1, 0, 0) => Ok(trf!("'{0}'을(를) 추가했습니다", name)),
        (0, 0, 1) => Err(errs.remove(0)),
        _ => Ok(added_message(ok, merged, &errs)),
    }));
}

/// An address as it is kept, if it is a web address.
fn web_address(u: Option<String>) -> Option<String> {
    u.map(|u| gleanash_core::link::tidy_url(&u)).filter(|u| gleanash_core::embedlink::web_url(u))
}

/// One job on the local library.
/// `copies` keeps the decrypted temp copies the job makes (`copy`, `open_external`).
pub fn run(s: &Session, copies: &crate::plaincopies::PlainCopies, job: Job, send: &dyn Fn(Reply)) {
    let changed = |r: Res<()>, msg: &str| send(Reply::Changed(r.map(|_| msg.to_string())));
    match job {
        Job::Library | Job::Rev => s.refresh_full(),
        Job::Thumb(id) => {
            let remote = !s.store().has_blob(&s.blob_source(&id, gleanash_store::BlobKind::Thumb), gleanash_store::BlobKind::Thumb) && s.item_of(&id).is_some_and(|i| i.has_thumb && !i.fk.is_empty());
            if remote {
                // Asked from the peers (once syncing runs); `BlobArrived` brings it.
                s.want_preview(&id);
                send(Reply::ThumbRemote(id.clone()));
                if s.store().has_blob(&id, gleanash_store::BlobKind::Thumb) {
                    send(Reply::BlobArrived(id)); // arrived meanwhile
                }
            } else {
                send(Reply::Thumb(id.clone(), s.read_file(&id, "thumb").and_then(|b| decode_image(&b, 640))));
            }
        }
        Job::Original(id) => {
            // A merged entry: whichever of its records has the original here.
            let src = s.original_source(&id);
            let r = s.ensure_original(&src, &|m| send(Reply::OriginalWait(id.clone(), m))).and_then(|_| s.read_file(&src, "original")).and_then(|b| decode_image(&b, 8192));
            send(Reply::Original(id.clone(), r));
        }
        Job::CompareAgain => changed(s.restart_sync(), tr("모든 기록을 다시 비교합니다")),
        Job::Tidy(id) => send(Reply::Changed(s.tidy(&id).map(|n| trf!("같은 사진 {0}개를 정리했습니다", n)))),
        Job::RefindPdf(id) => {
            send(Reply::Progress(tr("논문 PDF를 찾는 중…").into()));
            let r = s.refind_paper_pdf(&id).map(|_| String::new());
            send(Reply::Progress(String::new()));
            send(Reply::Changed(r));
        }
        Job::Patch(id, p) => changed(s.patch(&id, &p), ""),
        Job::Batch(b, msg) => changed(s.batch(&b), &msg),
        Job::CreateFolder(name, parent) => send(Reply::FolderCreated(s.create_folder(&name, parent.as_deref()))),
        Job::UpdateFolder(id, r) => changed(s.update_folder(&id, &r), ""),
        Job::DeleteFolder(id) => changed(s.delete_folder(&id), tr("폴더를 삭제했습니다")),
        Job::EmptyTrash => changed(s.empty_trash(), tr("휴지통을 비웠습니다")),
        Job::RenameLibrary(n) => changed(s.rename_library(&n), ""),
        Job::RenameDevice(n) => changed(s.set_device(&n, None), ""),
        Job::Upload(paths, folder) => {
            let total = paths.len();
            let (mut ok, mut merged, mut errs, mut ids, mut big) = (0, 0, Vec::new(), Vec::new(), 0);
            for (i, p) in paths.iter().enumerate() {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                send(Reply::Progress(trf!("암호화해서 저장하는 중… {0}/{1} {2}", i + 1, total, name)));
                // Large files (videos) are sealed while read, never whole in memory.
                let r = s.add_path(p, folder.as_deref(), "");
                match r {
                    Ok((it, was)) => {
                        *(if was { &mut merged } else { &mut ok }) += 1;
                        big += usize::from(too_big_to_send(it.size));
                        ids.push(it.id);
                    }
                    Err(e) => errs.push(e),
                }
            }
            send(Reply::Progress(String::new()));
            send(Reply::Added(ids));
            let mut msg = added_message(ok, merged, &errs);
            if big > 0 {
                msg = format!("{msg} · {}", trf!("4GiB가 넘는 파일 {0}개는 다른 기기로 보낼 수 없어 이 기기에만 있습니다", big));
            }
            send(Reply::Changed(Ok(msg)));
        }
        Job::Copy(items) => {
            send(Reply::Progress(tr("복사할 원본 준비 중…").into()));
            let (mut files, mut texts, mut err) = (Vec::new(), Vec::new(), None);
            for it in &items {
                if it.ext == "url" {
                    if !it.url.is_empty() {
                        texts.push(it.url.clone());
                    }
                    continue;
                }
                match copies.create(s, it, crate::plaincopies::Purpose::Copy, &|m| send(Reply::Progress(m))) {
                    Ok(path) => files.push(path),
                    Err(e) => err = Some(e),
                }
            }
            let image = if items.len() == 1 && items[0].is_image() { files.first().cloned() } else { None };
            let text = (!texts.is_empty()).then(|| texts.join("\n"));
            let r = crate::clip::write(&files, image.as_deref(), text.as_deref());
            send(Reply::Progress(String::new()));
            let n = files.len() + if files.is_empty() { texts.len() } else { 0 };
            send(Reply::Changed(match (r, err) {
                (Ok(()), None) => Ok(trf!("{0}개를 복사했습니다", n)),
                (Ok(()), Some(e)) => Err(trf!("{0}개 복사, 일부 실패: {1}", n, e)),
                (Err(e), _) => Err(trf!("복사하지 못했습니다: {0}", e)),
            }));
        }
        Job::PasteImage(w, h, rgba, source, folder) => {
            send(Reply::Progress(tr("붙여넣은 그림 저장하는 중…").into()));
            // A picture copied from a web page goes in as pasted; its original file
            // replaces it afterwards if the address still has it.
            let source = source.map(|u| gleanash_core::link::tidy_url(&u)).unwrap_or_default();
            let from: Vec<String> = Some(source.clone()).filter(|u| gleanash_core::embedlink::web_url(u)).into_iter().collect();
            let r = crate::clip::png(w, h, rgba).and_then(|png| s.add_dropped(&png, &crate::clip::pasted_name(), folder.as_deref(), &source, from, true));
            send(Reply::Progress(String::new()));
            if let Ok((it, _)) = &r {
                send(Reply::Added(vec![it.id.clone()]));
            }
            send(Reply::Changed(r.map(|(it, merged)| if merged { tr("이미 스크랩북에 있어 합쳤습니다").to_string() } else { trf!("'{0}'을(를) 붙여넣었습니다", it.name) })));
        }
        Job::WebDrop { files, url, src, folder } => {
            let (url, src) = (web_address(url), web_address(src));
            if !files.is_empty() {
                web_drop(s, files, url, src, folder.as_deref(), send);
                return;
            }
            // The drag carried addresses only: download, as for a pasted address.
            let video = url.as_deref().is_some_and(|u| crate::fetch::video_page(u, src.as_deref()));
            match if video { url } else { src.or(url) } {
                Some(address) => run(s, copies, Job::ImportUrl(address, folder), send),
                None => send(Reply::Changed(Err(tr("웹 주소가 아닙니다").into()))),
            }
        }
        Job::ImportUrl(url, folder) => {
            let url = gleanash_core::link::tidy_url(&url);
            let folder = folder.as_deref();
            let link_id = crate::paper::paper_link(&url).map(|l| l.id).unwrap_or_default();
            send(Reply::Progress(tr(if link_id.is_empty() { "주소에서 가져오는 중…" } else { "논문 PDF를 찾는 중…" }).into()));
            let name_or = |name: String| if name.is_empty() { file_name_of(&url) } else { name };
            let (scope, folders) = s.add_scope(folder);
            let required_arxiv = crate::paper::address_arxiv_version(&link_id);
            let (pre_doi, pre_arxiv) = crate::paper::ids_from_link(&link_id);
            // `Added` tells a mood board which entry came in.
            let toast = |it: Item, merged: bool, no_pdf: bool| {
                send(Reply::Added(vec![it.id.clone()]));
                if merged {
                    tr("이미 스크랩북에 있어 합쳤습니다").to_string()
                } else if no_pdf {
                    tr("PDF는 받지 못해 논문 정보만 저장했습니다. 브라우저에서 PDF를 받아 끌어 놓으세요").to_string()
                } else {
                    trf!("'{0}'을(를) 추가했습니다", it.name)
                }
            };
            let existing = s.find_paper(scope.as_deref(), &pre_doi, &pre_arxiv, required_arxiv.as_deref());
            let r: Res<String> = if let Some(rep) = existing {
                s.merge_paper(&rep, &folders, &url).map(|it| toast(it, true, false))
            } else {
                let gate = |cite: &gleanash_core::cite::Cite| {
                    let (doi, arxiv) = crate::paper::ids_with_link(cite, &link_id);
                    s.find_paper(scope.as_deref(), &doi, &arxiv, required_arxiv.as_deref()).is_some()
                };
                match s.fetch_gated(&url, Some(&gate as &crate::paper::PdfGate)) {
                    // A video page: a link item.
                    Ok(Page::Link { title, thumb, final_url }) => {
                        s.add_link(&final_url, &title, thumb.as_ref().map(|t| t.0.as_slice()), folder).map(|(it, merged)| toast(it, merged, false))
                    }
                    Ok(Page::Media(b, name)) => s.add_file_ex(&b, &name_or(name), folder, &url).map(|(it, merged)| toast(it, merged, false)),
                    Ok(Page::Paper { pdf, cite, .. }) => {
                        let (doi, arxiv) = crate::paper::ids_with_link(&cite, &link_id);
                        if let Some(rep) = s.find_paper(scope.as_deref(), &doi, &arxiv, required_arxiv.as_deref()) {
                            s.merge_paper(&rep, &folders, &url).map(|it| toast(it, true, false))
                        } else if let Some((b, name)) = pdf {
                            s.add_paper_pdf(&b, &name_or(name), &cite, folder, &url).map(|(it, merged)| toast(it, merged, false))
                        } else {
                            s.add_paper_link(&url, &cite, folder).map(|(it, merged)| toast(it, merged, true))
                        }
                    }
                    Ok(Page::Image(b, name, title)) => s.add_file_named(&b, &name_or(name), &title, folder, &url).map(|(it, merged)| toast(it, merged, false)),
                    Ok(Page::NoImage(_)) => Err(crate::fetch::not_found()),
                    Err(e) if e == crate::fetch::not_found() || e == tr("웹 주소가 아닙니다") || e == crate::fetch::blocked_message() => Err(e),
                    // Offline or the site did not answer: keep the address, the picture comes later (§7).
                    Err(_) => s.add_address_once(&url, folder).map(|it| {
                        send(Reply::Added(vec![it.id]));
                        tr("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다").to_string()
                    }),
                }
            };
            send(Reply::Progress(String::new()));
            send(Reply::Changed(r));
        }
        Job::Export(items, dir) => {
            let (mut n, mut err) = (0, None);
            for (i, it) in items.iter().enumerate() {
                send(Reply::Progress(trf!("내보내는 중… {0}/{1}", i + 1, items.len())));
                if it.ext == "url" {
                    continue;
                }
                let src = s.original_source(&it.id);
                // Streamed a segment at a time (docs/FILE_FORMAT.md).
                match s.ensure_original(&src, &|m| send(Reply::Progress(trf!("내보내는 중… {0}/{1}", i + 1, items.len()) + " · " + &m))).and_then(|_| s.write_original_to(&src, &unique_path(&dir, &crate::demo::safe_file_name(&it.full_name())))) {
                    Ok(_) => n += 1,
                    Err(e) => err = Some(e),
                }
            }
            send(Reply::Progress(String::new()));
            send(Reply::Changed(match err {
                None => Ok(trf!("{0}개를 내보냈습니다", n)),
                Some(e) => Err(trf!("{0}개 내보냄, 오류: {1}", n, e)),
            }));
        }
        Job::OpenOriginal(it) => {
            if it.ext == "url" {
                // The address is a record field any device of the library can write.
                if let Err(e) = open_web(&it.url) {
                    send(Reply::Changed(Err(e)));
                }
                return;
            }
            // Checked before any copy is written: a program would be run, not opened.
            if !openable(&it.ext) {
                send(Reply::Changed(Err(tr("이 형식은 앱에서 바로 열지 않습니다. 내보내기로 꺼낸 뒤 여세요").into())));
                return;
            }
            let res = copies.create(s, &it, crate::plaincopies::Purpose::Open, &|m| send(Reply::Progress(m)));
            send(Reply::Progress(String::new()));
            match res {
                Ok(path) => open_path(&path.to_string_lossy()),
                Err(e) => send(Reply::Changed(Err(e))),
            }
        }
        Job::LockFolder(id, pw) => {
            send(Reply::Progress(tr("폴더 잠그는 중…").into()));
            let r = s.lock_folder(&id, &pw);
            send(Reply::Progress(String::new()));
            changed(r, tr("폴더에 비밀번호를 걸었습니다. 안의 그림은 이 폴더의 키로 따로 암호화됩니다"));
        }
        Job::UnlockFolder(id, pw) => {
            send(Reply::Progress(tr("폴더 여는 중…").into()));
            let r = s.unlock_folder(&id, &pw);
            send(Reply::Progress(String::new()));
            if r.is_err() {
                changed(r, "");
            }
        }
        Job::OpenOldKey(kid, pw) => {
            send(Reply::Progress(tr("폴더 여는 중…").into()));
            let r = s.open_old_key(&kid, &pw);
            send(Reply::Progress(String::new()));
            changed(r, tr("예전 비밀번호로 열어 지금 키로 다시 암호화했습니다"));
        }
        Job::Relock(id) => s.relock(&id),
        Job::RemoveLock(id) => changed(s.remove_lock(&id), tr("폴더 비밀번호를 없앴습니다")),
        Job::ChangePassword(old, new) => {
            send(Reply::Progress(tr("비밀번호 바꾸는 중…").into()));
            let r = s.change_password(&old, &new);
            send(Reply::Progress(String::new()));
            changed(r, tr("스크랩북 비밀번호를 바꿨습니다. 다른 기기도 연결되면 새 비밀번호를 쓰게 됩니다"));
        }
    }
}

/// Decode a picture (EXIF orientation applied), at most `max_side` pixels on its long side.
pub fn decode_image(bytes: &[u8], max_side: u32) -> Res<Image> {
    use image::ImageDecoder;
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut dec = reader.into_decoder().map_err(|e| e.to_string())?;
    let orient = dec.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
    if let Some(o) = orient {
        img.apply_orientation(o);
    }
    if img.width() > max_side || img.height() > max_side {
        img = img.resize(max_side, max_side, image::imageops::FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    Ok(Image { size: [rgba.width() as usize, rgba.height() as usize], rgba: rgba.into_raw() })
}

/// Open Explorer (Finder on macOS) on the folder of `path` with the file selected.
pub fn show_in_folder(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // `/select,` takes the rest of the command line as the path (quoted as one argument).
        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }
    // macOS: Finder with the item selected (NSWorkspace, src/macshell.rs; not in unit tests).
    #[cfg(target_os = "macos")]
    if !cfg!(test) {
        crate::macshell::reveal(path);
    }
    // iOS has no window of files to show.
    #[cfg(target_os = "ios")]
    let _ = path;
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "ios")))]
    open_path(&path.parent().unwrap_or(path).to_string_lossy());
}

pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let name = crate::demo::safe_name(name);
    let mut p = dir.join(&name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (name.clone(), String::new()),
    };
    let mut i = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({i}){ext}"));
        i += 1;
    }
    p
}

/// Does a `%NAME%` in `u` name an environment variable of this process? The shell puts the value in its
/// place even in a web address (`ShellExecuteExW`, without `SEE_MASK_DOENVSUBST`), which would send a local
/// value to the site. Ordinary percent-encoding (`%EA%B0%80%20`) names no variable.
fn names_a_variable(u: &str) -> bool {
    let parts: Vec<&str> = u.split('%').collect();
    parts.len() > 2 && parts[1..parts.len() - 1].iter().any(|n| !n.is_empty() && std::env::var_os(n).is_some())
}

/// Is `u` an address the shell may get? `Err`: not one (a file path, a share, another scheme, a `%NAME%`
/// the shell would fill in, ...).
pub fn check_web(u: &str) -> Result<(), String> {
    if !crate::embedlink::web_url(u) || names_a_variable(u) {
        return Err(tr("웹 주소가 아닙니다").into());
    }
    Ok(())
}

/// Open a web address that came from a record or a page in the default browser. `Err`: refused by
/// [`check_web`], and nothing was opened.
pub fn open_web(u: &str) -> Result<(), String> {
    check_web(u)?;
    open_path(u);
    Ok(())
}

/// The extensions whose `open` copy is handed to the default app: pictures, video, audio, PDF and
/// plain documents, which an app opens and nothing runs. The extension is a record field any device of the
/// library can write, and the shell *runs* a program, script or shortcut it is given (`exe`, `bat`, `lnk`,
/// `hta`, `js`, `msi`, ...): an allow list, as a deny list of Windows' runnable types would miss some.
/// Left out on purpose: documents that can carry macros (`doc`, `xls`, `ppt`, `docm`, `xlsm`, ...), pages and
/// pictures that run script in a browser (`html`, `htm`, `mht`, `svg`, `xml`), shortcuts (`url`, `lnk`),
/// archives (`zip`, ...), `rtf` and `csv`. Those go out with "export".
/// The twin is `OPENABLE_EXTS` (web/js/1-core.js), which hides the buttons; a test keeps the two equal.
pub const OPENABLE_EXTS: &[&str] = &[
    // pictures
    "jpg", "jpeg", "jpe", "jfif", "png", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif", "jxl", "ico", "psd",
    "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2",
    // video
    "mp4", "m4v", "mov", "avi", "mkv", "webm", "wmv", "mpg", "mpeg", "m2ts", "mts", "3gp", "ogv",
    // audio
    "mp3", "wav", "flac", "aac", "m4a", "ogg", "oga", "opus", "wma", "aif", "aiff",
    // documents
    "pdf", "txt", "md", "docx", "xlsx", "pptx", "odt", "ods", "odp",
];

/// May the `open` copy of an item with the record extension `ext` go to the default app? Judged on the
/// extension the copy will really have ([`crate::plaincopies::open_ext`]: dots, spaces and other characters
/// already dropped), so `"e.xe"` or `"exe "` is `exe`.
pub fn openable(ext: &str) -> bool {
    let e = crate::plaincopies::open_ext(ext);
    OPENABLE_EXTS.contains(&e.as_str())
}

/// Open a file or web address with the system's default app. It runs whatever it is given: an address
/// from outside goes through [`open_web`], a decrypted original through [`openable`].
///
/// Windows: `ShellExecuteExW` with the verb `open`, not
/// `cmd /C start`: the path goes to the shell as it is, so `&`, `^`, `%`, quotes and
/// spaces in a name are never read by a command interpreter.
/// macOS: `NSWorkspace.open(_:)` (a path as a file URL, `http(s)` as an address).
/// iOS: `UIApplication.open`, web addresses only.
pub fn open_path(target: &str) {
    // The unit tests never start a program or open a window.
    if cfg!(test) {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        let target = target.to_string();
        // Its own thread with its own COM apartment (the shell's handlers want one; the caller may be
        // any thread); `SEE_MASK_NOASYNC` keeps the call on it until the handler has been started.
        let _ = std::thread::Builder::new().name("open-path".into()).spawn(move || {
            use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
            let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
            let _ = shell_open(&target, 1 /* SW_SHOWNORMAL */);
            if init {
                unsafe { CoUninitialize() };
            }
        });
    }
    // NSWorkspace, not an `open` child process (the sandbox refuses it); src/macshell.rs.
    #[cfg(target_os = "macos")]
    let _ = crate::macshell::open(target);
    #[cfg(target_os = "ios")]
    crate::ios::open(target);
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "ios")))]
    let _ = std::process::Command::new("xdg-open").arg(target).spawn();
}

/// `ShellExecuteExW(open)` of `target` (a path or an address), shown as `show` (an `SW_*` value).
/// Needs COM initialised on the calling thread.
///
/// A path goes as an item ID list (`SEE_MASK_IDLIST`), not as `lpFile`: `lpFile` has its `%NAME%`
/// parts replaced by environment variables, which would change a name like `100%PATH%.jpg`.
/// An address (and a path the shell cannot parse) goes as `lpFile`.
#[cfg(target_os = "windows")]
fn shell_open(target: &str, show: i32) -> Result<(), String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{ShellExecuteExW, SHParseDisplayName, SEE_MASK_IDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    if target.is_empty() || target.contains('\0') {
        return Err("empty or invalid target".into());
    }
    let file: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    let b = target.as_bytes();
    let is_path = target.starts_with(r"\\") || (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'));
    unsafe {
        let mut idl: *mut ITEMIDLIST = std::ptr::null_mut();
        if is_path && SHParseDisplayName(PCWSTR(file.as_ptr()), None, &mut idl, 0, None).is_err() {
            idl = std::ptr::null_mut();
        }
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | if idl.is_null() { 0 } else { SEE_MASK_IDLIST },
            lpVerb: w!("open"),
            lpFile: if idl.is_null() { PCWSTR(file.as_ptr()) } else { PCWSTR::null() },
            lpIDList: idl as *mut _,
            nShow: show,
            ..Default::default()
        };
        let r = ShellExecuteExW(&mut info).map_err(|e| e.to_string());
        if !idl.is_null() {
            CoTaskMemFree(Some(idl as *const _));
        }
        r
    }
}

#[cfg(all(test, target_os = "windows"))]
mod open_path_tests {
    use super::*;

    /// Opening a file that is a script runs it, so a hidden one that writes a marker shows that the
    /// whole name reached the shell: `cmd /C start "" <name>` splits a name like this at `&`.
    /// (No `%` in the names: `cmd.exe`, which runs a script, expands `%NAME%` in its own command
    /// line, so a script cannot show that the shell kept one.)
    #[test]
    fn a_file_with_special_characters_in_its_name_is_opened_whole() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        let dir = std::env::temp_dir().join("gleanash-open-path-tests").join(gleanash_store::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let names = ["plain.cmd", "a & b ^ c (1) ! 한글 ' ; = , .cmd", "x&echo hacked&y.cmd"];
        for (i, name) in names.iter().enumerate() {
            let script = dir.join(name);
            let marker = dir.join(format!("ran-{i}.txt"));
            std::fs::write(&script, format!("@echo off\r\ncd. > \"{}\"\r\n", marker.display())).unwrap();
            let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
            let r = shell_open(&script.to_string_lossy(), 0 /* SW_HIDE */);
            if init {
                unsafe { CoUninitialize() };
            }
            r.unwrap();
            let t = std::time::Instant::now();
            while !marker.exists() && t.elapsed().as_secs() < 20 {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert!(marker.exists(), "{name} was not opened");
        }
        // A split name would have run something else too (a `hacked` file, a different marker count).
        let mut txt: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".txt")).collect();
        txt.sort();
        assert_eq!(txt, ["ran-0.txt", "ran-1.txt", "ran-2.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_target_is_refused() {
        assert!(shell_open("", 0).is_err());
        assert!(shell_open("a\0b", 0).is_err());
    }
}

#[cfg(test)]
mod openable_tests {
    use super::*;

    /// The add says which originals stay on this PC. The limit is the
    /// sealed size, so a plain file a little under 4 GiB is already over it;
    /// the web app's `tooBigToSend` (1-core.js) uses the same sealed length.
    #[test]
    fn originals_over_four_gib_sealed_are_too_big_to_send() {
        assert!(!too_big_to_send(0));
        assert!(!too_big_to_send(4_000_000_000));
        assert!(too_big_to_send(4 << 30));
        assert!(too_big_to_send((4 << 30) - 1024), "the seal's tags push it over");
        let edge = (0..(4u64 << 30)).rev().step_by(1 << 16).find(|&n| !too_big_to_send(n)).unwrap();
        assert!(gleanash_fileseal::sealed_len(edge) <= gleanash_sync::MAX_ORIGINAL);
    }

    /// What the default app gets is decided on the extension the copy will have.
    #[test]
    fn only_listed_extensions_are_opened_whatever_the_record_says() {
        for ok in ["jpg", "JPG", "png", "mp4", "mov", "mp3", "pdf", "docx", "txt", ".jpg", " pdf "] {
            assert!(openable(ok), "{ok}");
        }
        for bad in [
            "exe", "bat", "cmd", "com", "lnk", "url", "hta", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msp", "scr", "pif", "cpl", "ps1", "psm1", "reg", "inf", "jar", "appx", "msix",
            "appref-ms", "application", "library-ms", "search-ms", "settingcontent-ms", "diagcab", "chm", "html", "htm", "mht", "svg", "xml", "docm", "xlsm", "pptm", "doc", "xls",
            "rtf", "csv", "zip", "iso", "vhd", "",
            // a record may hold any text: the copy's extension is letters and digits only
            "e.xe", "exe ", " exe", "ex e", "exe.", ".exe", "EXE", "e\u{0}xe", "e\u{200b}xe", "e/xe", r"e\xe", "e:xe", "jpg.exe", "exe\u{3000}",
        ] {
            assert!(!openable(bad), "{bad:?}");
        }
        // (more than 10 characters are cut: no listed one plus a tail gets through)
        assert!(!openable("jpgexexexexe"));
    }

    /// The page hides the buttons with the same list (`OPENABLE_EXTS` in web/js/1-core.js).
    #[test]
    fn the_page_has_the_same_list() {
        let js = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/web/js/1-core.js")).unwrap();
        let start = js.find("const OPENABLE_EXTS = new Set([").expect("OPENABLE_EXTS in 1-core.js");
        let body = &js[start..];
        let body = &body[body.find('[').unwrap() + 1..body.find(']').unwrap()];
        let page: Vec<String> = body.split(',').map(|s| s.trim().trim_matches('"').to_string()).filter(|s| !s.is_empty()).collect();
        let mut a: Vec<&str> = page.iter().map(String::as_str).collect();
        let mut b: Vec<&str> = OPENABLE_EXTS.to_vec();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }
}
