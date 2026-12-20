//! A picture dropped from a browser or pasted is added at once from the bytes
//! that came; its address is downloaded afterwards, and what is there replaces
//! those bytes only when it is the same picture and a better one
//! One thread, one queue, this session only:
//! nothing of it is in a record, nothing is tried twice, and a failure is not
//! told to anyone.

use super::*;
use crate::backend::{make_preview, same_picture, Reply};
use image::AnimationDecoder;
use std::collections::VecDeque;
use std::io::Cursor;

/// What an added item holds now.
enum Held {
    /// The file that came, as the original. `rendered`: not a file of anyone's
    /// but our PNG of a clipboard bitmap, so the file at the address is also
    /// taken at the same size.
    Original { rendered: bool },
    /// A link item: the picture that came, as its preview.
    Preview(Vec<u8>),
}

/// One item to look for something better for.
pub(super) struct Upgrade {
    /// The record, and what it must still have when written: the file key and
    /// the address it was added with.
    id: String,
    fk: String,
    url: String,
    /// The name it got by itself: while it has this one, nobody renamed it.
    name: String,
    /// The addresses to try, in this order.
    from: Vec<String>,
    held: Held,
}

#[derive(Default)]
pub(super) struct Upgrades {
    todo: VecDeque<Upgrade>,
    running: bool,
}

/// What a download found that is worth writing.
enum Found {
    File(Vec<u8>, String),
    /// The page's title, and its picture if it is a better preview.
    Page(String, Option<Vec<u8>>),
}

fn pixels(bytes: &[u8]) -> u64 {
    let r = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok();
    r.and_then(|r| r.into_dimensions().ok()).map_or(0, |(w, h)| u64::from(w) * u64::from(h))
}

/// The frames of an animation (GIF, animated WebP, APNG), decoded one at a
/// time; None for any other file.
fn frames(bytes: &[u8]) -> Option<image::Frames<'_>> {
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
    let r = Cursor::new(bytes);
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Gif => GifDecoder::new(r).ok().map(|d| d.into_frames()),
        image::ImageFormat::WebP => WebPDecoder::new(r).ok().filter(|d| d.has_animation()).map(|d| d.into_frames()),
        image::ImageFormat::Png => PngDecoder::new(r).ok().filter(|d| d.is_apng().unwrap_or(false)).and_then(|d| d.apng().ok()).map(|d| d.into_frames()),
        _ => None,
    }
}

/// More than one frame (GIF, WebP, APNG).
fn moving(bytes: &[u8]) -> bool {
    frames(bytes).is_some_and(|f| f.take(2).filter(Result::is_ok).count() > 1)
}

/// How many frames of an animation are compared with a still.
const FRAMES_LOOKED_AT: usize = 1000;

/// Is the still `held` one of the frames of the animation `got`? A browser's
/// "Copy image" of a GIF copies the frame on screen at that moment.
fn a_frame_of(held: &[u8], got: &[u8]) -> bool {
    let (Some(still), Some(frames)) = (crate::backend::Look::of_file(held), frames(got)) else { return false };
    frames.take(FRAMES_LOOKED_AT).map_while(Result::ok).any(|f| crate::backend::Look::of(&image::DynamicImage::ImageRgba8(f.into_buffer())).same(&still))
}

/// Is `got` the picture `held`, and better: more pixels, or as many and
/// lossless where `held` is not (`rendered`: just as many is enough)? A still
/// is never better than the animation it is the first frame of; an animation
/// is better than a still of any of its frames that has no more pixels.
fn better(held: &[u8], got: &[u8], rendered: bool) -> bool {
    if got == held {
        return false;
    }
    match (moving(held), moving(got)) {
        (true, false) => return false,
        (false, true) => return pixels(got) >= pixels(held) && a_frame_of(held, got),
        _ => {}
    }
    let (a, b) = (pixels(held), pixels(got));
    let png = |x: &[u8]| matches!(image::guess_format(x), Ok(image::ImageFormat::Png));
    (b > a || (b == a && (rendered || (png(got) && !png(held))))) && same_picture(held, got)
}

/// The name a downloaded file gives an item; None when it says nothing.
fn name_of(file_name: &str, address: &str) -> Option<String> {
    let name = if file_name.is_empty() { crate::fetch::file_name(address) } else { file_name.to_string() };
    let stem = match name.rsplit_once('.') {
        Some((s, e)) if e.len() <= 5 => s,
        _ => &name,
    };
    let stem = stem.trim();
    (!stem.is_empty() && !stem.eq_ignore_ascii_case("image")).then(|| stem.to_string())
}

impl Upgrade {
    /// Download and judge. Nothing of the session is held meanwhile: closing
    /// the library does not wait for a slow site.
    fn download(&self, fetch: &session_link::Fetcher, held: &[u8]) -> Option<Found> {
        match &self.held {
            Held::Original { rendered } => self.from.iter().find_map(|address| {
                let (bytes, name) = fetch(address, None).ok()?.picture()?;
                better(held, &bytes, *rendered).then(|| Found::File(bytes, name_of(&name, address).unwrap_or_default()))
            }),
            Held::Preview(_) => self.from.iter().find_map(|address| {
                let page = fetch(address, None).ok()?;
                let title = page.title().to_string();
                let picture = page.picture().map(|p| p.0).filter(|b| better(held, b, false));
                (!title.is_empty() || picture.is_some()).then(|| Found::Page(title, picture))
            }),
        }
    }
}

impl Session {
    /// A picture (or file) that was dropped or pasted: the item at once, and
    /// the addresses `from` looked at afterwards. Not for a file that was
    /// already in the library: that entry is left as it is.
    pub(crate) fn add_dropped(&self, bytes: &[u8], file_name: &str, folder: Option<&str>, url: &str, from: Vec<String>, rendered: bool) -> Res<(Item, bool)> {
        let (it, merged) = self.add_file_ex(bytes, file_name, folder, url)?;
        if !merged && it.has_thumb && !from.is_empty() {
            self.queue_upgrade(Upgrade { id: it.id.clone(), fk: it.fk.clone(), url: url.to_string(), name: it.name.clone(), from, held: Held::Original { rendered } });
        }
        Ok((it, merged))
    }

    /// A video page that was dropped with its picture: a link item with that
    /// picture as its preview at once, the page's title afterwards.
    pub(crate) fn add_dropped_link(&self, url: &str, thumb: &[u8], folder: Option<&str>) -> Res<(Item, bool)> {
        let (it, merged) = self.add_link(url, "", Some(thumb), folder)?;
        if !merged {
            self.queue_upgrade(Upgrade { id: it.id.clone(), fk: it.fk.clone(), url: url.to_string(), name: it.name.clone(), from: vec![url.to_string()], held: Held::Preview(thumb.to_vec()) });
        }
        Ok((it, merged))
    }

    fn queue_upgrade(&self, u: Upgrade) {
        lock(&self.upgrades).todo.push_back(u);
        self.upgrade_in_background();
    }

    fn upgrade_in_background(&self) {
        // Off in tests, like the other downloads: they call `run_upgrades`.
        if !self.auto_fill.load(Ordering::Relaxed) {
            return;
        }
        {
            let mut q = lock(&self.upgrades);
            if q.running || q.todo.is_empty() {
                return;
            }
            q.running = true;
        }
        let me = self.me.clone();
        std::thread::spawn(move || loop {
            let next = {
                let Some(s) = me.upgrade() else { return };
                s.next_upgrade().map(|(u, held)| (u, held, lock(&s.fetcher).clone()))
            };
            let Some((u, held, fetch)) = next else { return };
            let found = u.download(&fetch, &held);
            let Some(s) = me.upgrade() else { return };
            if let Some(f) = found {
                s.apply_upgrade(&u, &held, f);
            }
        });
    }

    /// The next in the queue that is still as it was added, with the bytes it
    /// holds. None: the queue is empty (and no thread runs it any more).
    fn next_upgrade(&self) -> Option<(Upgrade, Vec<u8>)> {
        loop {
            let u = {
                let mut q = lock(&self.upgrades);
                let u = q.todo.pop_front();
                q.running &= u.is_some();
                u?
            };
            if self.record_view(&u.id).is_none_or(|v| v.deleted != 0 || v.file.fk != u.fk || v.url != u.url) {
                continue;
            }
            let held = match &u.held {
                Held::Original { .. } => self.read_file(&u.id, "original").ok(),
                Held::Preview(b) => Some(b.clone()),
            };
            if let Some(held) = held {
                return Some((u, held));
            }
        }
    }

    /// Run the queue on this thread (tests); how many items were written.
    pub fn run_upgrades(&self) -> usize {
        let mut n = 0;
        while let Some((u, held)) = self.next_upgrade() {
            let fetch = lock(&self.fetcher).clone();
            if u.download(&fetch, &held).is_some_and(|f| self.apply_upgrade(&u, &held, f)) {
                n += 1;
            }
        }
        n
    }

    fn apply_upgrade(&self, u: &Upgrade, held: &[u8], found: Found) -> bool {
        // One writer at a time, as for the downloads for address-only items.
        let _writing = lock(&self.fill_writing);
        // Merged with other records meanwhile: writing one would split the entry.
        if self.entry_records(&u.id).len() != 1 {
            return false;
        }
        let wrote = match found {
            Found::File(bytes, name) => self.replace_original(u, held, &bytes, &name),
            Found::Page(title, picture) => self.refresh_link(u, held, &title, picture.as_deref()),
        };
        let wrote = wrote.unwrap_or(false);
        if wrote {
            // The same id with another file: drop what was opened, read the preview again.
            self.emit(Reply::BlobArrived(u.id.clone()));
        }
        wrote
    }

    /// The record's file replaced by `bytes`, if it still has the one it was
    /// added with and the same address. The id, folders, tags and the time it
    /// was added stay; the name too, unless it is still the one it got by itself.
    fn replace_original(&self, u: &Upgrade, held: &[u8], bytes: &[u8], name: &str) -> Res<bool> {
        let keys = self.keys();
        let as_added = |rep: &Replica| -> Option<ItemDoc> {
            rep.record(&u.id).filter(|r| r.is_live() && r.kind == kind::ITEM)?;
            self.item_doc(&keys, rep, &u.id).ok().filter(|d| d.deleted == 0 && d.file.fk == u.fk && d.url == u.url)
        };
        // Asked first: the files of a record that changed must not be overwritten.
        if self.store.with(as_added).is_none() {
            return Ok(false);
        }
        let Some(old) = crypto::b64d(&u.fk).and_then(|b| <Key>::try_from(b).ok()) else { return Ok(false) };
        let ext = image::guess_format(bytes).ok().and_then(|g| g.extensions_str().first().copied()).unwrap_or("");
        let (_, file, fk, thumb) = self.describe_file(bytes, &format!("picture.{ext}"), crypto::content_hash(bytes));
        let put = |bytes: &[u8], thumb: Option<&[u8]>, fk: &Key| -> Res<()> {
            self.seal_original_from(&u.id, fk, &mut &bytes[..])?;
            match thumb {
                Some(t) => self.store.put_preview(&u.id, &crypto::seal_file(fk, &u.id, "thumb", t)).map_err(|e| e.to_string()),
                None => Ok(()),
            }
        };
        let now = now_ms();
        let wrote = AtomicBool::new(false);
        // The files first: nothing advertises a file that is not durable yet.
        let committed = put(bytes, thumb.as_deref(), &fk).and_then(|_| {
            self.commit_with(|rep| -> Res<Vec<Op>> {
                let Some(mut d) = as_added(rep) else { return Ok(vec![]) };
                let mut f = file.clone();
                f.added = d.file.added;
                let tree = Tree::build(&self.folder_docs(&keys, rep));
                {
                    let mut c = lock(&self.clock);
                    d.set_file(f, &mut c, now);
                    if d.name == u.name && !name.is_empty() && d.name != name {
                        d.set_name(name, &mut c, now);
                    }
                }
                wrote.store(true, Ordering::Relaxed);
                Ok(vec![item_op(&keys, &u.id, &d, key_for(&tree, &d).as_deref())?])
            })
            .map_err(store_err)?
        });
        if committed.is_err() || !wrote.load(Ordering::Relaxed) {
            // The record stays as it was (changed in between, or the write failed): so must its files.
            let _ = put(held, make_preview(held).as_ref().map(|p| p.0.as_slice()), &old);
            return committed.map(|_| false);
        }
        self.refresh();
        Ok(true)
    }

    /// A link item's title and, if `picture` is given, preview.
    fn refresh_link(&self, u: &Upgrade, held: &[u8], title: &str, picture: Option<&[u8]>) -> Res<bool> {
        let Some(v) = self.record_view(&u.id).filter(|v| v.deleted == 0 && v.file.link) else { return Ok(false) };
        let preview = make_preview(picture.unwrap_or(held));
        let (name, title) = self.link_names(std::slice::from_ref(&v), &u.url, &u.url, title);
        self.write_link(&u.id, LinkWrite { url: &u.url, name: &name, title: &title, preview, expect: Some(&u.url), expect_fk: Some(&u.fk), ..Default::default() })
    }
}
