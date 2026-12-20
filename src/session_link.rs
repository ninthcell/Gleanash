//! Link items on the desktop:
//! adding one, and downloading for address-only items and for link items whose
//! address changed, in the background or because a connected device asked
//! (`fetch_url`, §7).

use super::*;
use crate::fetch::Page;
use crate::paper::PdfGate;
use gleanash_core::cite::Cite;
use std::time::Instant;

/// How an address is downloaded ([`crate::fetch::fetch_page`]; replaceable in tests).
pub type Fetcher = Arc<dyn for<'a> Fn(&str, Option<&'a PdfGate<'a>>) -> Res<Page> + Send + Sync>;

/// A preview made here: its bytes, and the picture's width, height, colours and their shares.
pub(crate) type MadePreview = crate::backend::MadePreview;

/// What [`Session::write_link`] writes.
#[derive(Default)]
pub(crate) struct LinkWrite<'a> {
    pub url: &'a str,
    /// "" keeps the record's name (a new one: the title, else the address).
    pub name: &'a str,
    /// The page's title.
    pub title: &'a str,
    pub preview: Option<MadePreview>,
    /// The folders of a new item.
    pub folders: &'a [String],
    /// Write only while the record still has this address (what was downloaded).
    pub expect: Option<&'a str>,
    /// Write only while the record still has this file key.
    pub expect_fk: Option<&'a str>,
    /// Paper metadata to store with the link item.
    pub cite: Option<&'a Cite>,
}

/// Does the record hold an original of its own (not an address-only item, a
/// link, a clip or a board)?
fn has_original(f: &merge::FileInfo) -> bool {
    !f.fk.is_empty() && f.clip.is_none() && !f.link && f.board.is_none()
}

/// A paper link item: paper metadata and no original yet. Background fill
/// leaves it alone (a blocked site would be asked again and again); only the
/// explicit "PDF 다시 찾기" command and a peer's `fetch_url` retry it.
fn is_paper_link(v: &merge::ItemView) -> bool {
    v.cite.is_some() && !has_original(&v.file)
}

/// Is there something to download for this record: an address-only item, or a
/// link item whose preview is of another address? A paper link that already
/// has its metadata and no original is not retried automatically (a blocked
/// site would be asked again and again).
fn wants_fill(v: &merge::ItemView) -> bool {
    if v.url.is_empty() {
        false
    } else if v.cite.is_some() && !has_original(&v.file) {
        false
    } else if v.file.link {
        v.file.ch != link::link_hash(&v.url)
    } else {
        v.file.fk.is_empty() && v.file.clip.is_none()
    }
}

/// The name an address-only item gets from its address on this desktop.
pub(super) fn address_name(url: &str) -> String {
    let name = crate::fetch::file_name(url);
    let name = name.rsplit_once('.').map(|(s, _)| s.to_string()).filter(|s| !s.is_empty()).unwrap_or(name);
    if name.is_empty() {
        url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url).to_string()
    } else {
        name
    }
}

/// The same in the web app (`addAddress` in web/js/1b-session.js).
fn web_address_name(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url).split(['?', '#']).next().unwrap_or("");
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let last = path.rsplit('/').find(|s| !s.is_empty()).unwrap_or("");
    let last = urlencoding::decode(last).map(|c| c.into_owned()).unwrap_or_else(|_| last.to_string());
    let stem = match last.rsplit_once('.') {
        Some((s, e)) if (1..=5).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()) => s,
        _ => &last,
    };
    if stem.is_empty() {
        host.to_ascii_lowercase()
    } else {
        stem.to_string()
    }
}

/// Claim a record for downloading its address on this computer. The automatic
/// fill and a peer's `fetch_url` must not both do it: they would write the same
/// file names with different file keys, and the losing key's files would then
/// be deleted as damaged with no other copy anywhere. False: this address of
/// the record is being downloaded, or was tried and gave nothing.
fn claim_fill(s: &Session, id: &str, url: &str) -> bool {
    lock(&s.fill_tried).insert(id.to_string(), url.to_string()).is_none_or(|before| before != url)
}

impl Session {
    pub(crate) fn fetch(&self, url: &str) -> Res<Page> {
        self.fetch_gated(url, None)
    }

    pub(crate) fn fetch_gated(&self, url: &str, gate: Option<&PdfGate<'_>>) -> Res<Page> {
        // Not under the lock while downloading: an import must not wait for the background fill.
        let f = lock(&self.fetcher).clone();
        f(url, gate)
    }

    /// The lock scope and the existing folder list for adding to `folder`.
    pub(crate) fn add_scope(&self, folder: Option<&str>) -> (Option<String>, Vec<String>) {
        let tree = self.tree().0;
        let folder = folder.filter(|f| tree.folders.contains_key(*f));
        let scope = folder.and_then(|f| tree.scope_of(&[f.to_string()]));
        let folders: Vec<String> = folder.map(String::from).into_iter().collect();
        (scope, folders)
    }

    /// An item in the same lock scope that is the same paper (same DOI, or
    /// same arXiv number unless the inserted address names a version).
    pub(crate) fn find_paper(&self, scope: Option<&str>, doi: &str, arxiv: &str, required_arxiv: Option<&str>) -> Option<String> {
        if doi.is_empty() && arxiv.is_empty() && required_arxiv.is_none() {
            return None;
        }
        let m = lock(&self.merger);
        let view = m.view();
        for v in view.items.values() {
            if v.scope.as_deref() != scope {
                continue;
            }
            let (old_doi, old_arxiv) = crate::paper::ids_of_item(v.cite.as_ref(), &v.url);
            if crate::paper::same_paper(doi, arxiv, required_arxiv, &old_doi, &old_arxiv) {
                return Some(view.shown_as(&v.id).unwrap_or(&v.id).to_string());
            }
        }
        None
    }

    /// Put the folders on an item already in the library and take it out of
    /// the trash (as for an add of the same content).
    pub(crate) fn merge_paper(&self, rep: &str, folders: &[String], url: &str) -> Res<Item> {
        self.edit_items(std::slice::from_ref(&rep.to_string()), &|d, c, now| {
            dedupe::apply_add(d, folders, &[], url, c, now);
            Ok(())
        })?;
        let id = lock(&self.merger).view().shown_as(rep).unwrap_or(rep).to_string();
        self.item_of(&id).ok_or_else(|| tr("항목이 없습니다").to_string())
    }

    /// A paper link (no PDF found): a link item with the paper's metadata and
    /// no preview, in `folder`. The same link already there gets the folder
    /// instead.
    pub(crate) fn add_paper_link(&self, url: &str, cite: &Cite, folder: Option<&str>) -> Res<(Item, bool)> {
        let shown = |id: &str| {
            let id = lock(&self.merger).view().shown_as(id).unwrap_or(id).to_string();
            self.item_of(&id).ok_or_else(|| tr("항목이 없습니다").to_string())
        };
        let (scope, folders) = self.add_scope(folder);
        let existing = lock(&self.merger).find(scope.as_deref(), &link::link_hash(url)).map(String::from);
        if let Some(rep) = existing {
            self.edit_items(std::slice::from_ref(&rep), &|d, c, now| {
                dedupe::apply_add(d, &folders, &[], url, c, now);
                Ok(())
            })?;
            return Ok((shown(&rep)?, true));
        }
        let id = gleanash_store::new_id();
        let title = cite.title.trim();
        let name = if title.is_empty() { url } else { title };
        self.write_link(&id, LinkWrite { url, name, title, preview: None, folders: &folders, cite: Some(cite), ..Default::default() })?;
        Ok((shown(&id)?, false))
    }

    /// The record `id` as merged (not the entry it may be shown in).
    pub(super) fn record_view(&self, id: &str) -> Option<merge::ItemView> {
        lock(&self.merger).view().items.get(id).cloned()
    }

    /// The page title a link item holds (`FileInfo::title`).
    pub(crate) fn link_title(&self, id: &str) -> String {
        lock(&self.merger).view().items.get(id).map(|v| v.file.title.clone()).unwrap_or_default()
    }

    /// A link item for the video page at `url`, in `folder`; and whether the
    /// same link was already in the library (no new record: the folder goes to
    /// the entry that is there, which leaves the trash), as for a file.
    pub fn add_link(&self, url: &str, title: &str, thumb: Option<&[u8]>, folder: Option<&str>) -> Res<(Item, bool)> {
        let tree = self.tree().0;
        let folder = folder.filter(|f| tree.folders.contains_key(*f));
        let scope = folder.and_then(|f| tree.scope_of(&[f.to_string()]));
        let folders: Vec<String> = folder.map(String::from).into_iter().collect();
        let shown = |id: &str| {
            let id = lock(&self.merger).view().shown_as(id).unwrap_or(id).to_string();
            self.item_of(&id).ok_or_else(|| tr("항목이 없습니다").to_string())
        };
        let existing = lock(&self.merger).find(scope.as_deref(), &link::link_hash(url)).map(String::from);
        if let Some(rep) = existing {
            self.edit_items(std::slice::from_ref(&rep), &|d, c, now| {
                dedupe::apply_add(d, &folders, &[], url, c, now);
                Ok(())
            })?;
            return Ok((shown(&rep)?, true));
        }
        let id = gleanash_store::new_id();
        // Without a title the address is the name the item gets by itself.
        let title = if title.trim().is_empty() { url } else { title };
        let preview = thumb.and_then(crate::backend::make_preview);
        self.write_link(&id, LinkWrite { url, title, preview, folders: &folders, ..Default::default() })?;
        Ok((shown(&id)?, false))
    }

    /// The records to download for, by (entry, address): one download serves
    /// every record of a merged entry. Not the ones in the trash.
    fn fill_wanted(&self) -> BTreeMap<(String, String), Vec<String>> {
        let tried = lock(&self.fill_tried);
        let m = lock(&self.merger);
        let view = m.view();
        let mut out: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
        for v in view.items.values().filter(|v| v.deleted == 0 && wants_fill(v) && tried.get(&v.id) != Some(&v.url)) {
            let entry = view.shown_as(&v.id).unwrap_or(&v.id).to_string();
            out.entry((entry, v.url.clone())).or_default().push(v.id.clone());
        }
        out
    }

    /// Download for address-only items (§7) and for link items whose address
    /// changed. Returns how many records were filled.
    pub fn fill_address_items(&self) -> usize {
        // One round: host spacing and the failed-host skip start fresh here.
        let _round = crate::paper::Round::begin();
        let mut n = 0;
        for ((_, url), ids) in self.fill_wanted() {
            let ids: Vec<String> = ids.into_iter().filter(|id| claim_fill(self, id, &url)).collect();
            if ids.is_empty() {
                continue; // a peer asked this computer to fill it (fetch_for_peer)
            }
            let Ok(page) = self.fetch(&url) else { continue };
            n += self.fill_records(&ids, &url, &page);
        }
        n
    }

    pub(super) fn fill_in_background(&self) {
        let pending = |s: &Session| !s.fill_wanted().is_empty();
        if !pending(self) || self.filling.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        std::thread::spawn(move || {
            let Some(s) = me.upgrade() else { return };
            loop {
                s.fill_address_items();
                s.filling.store(false, Ordering::SeqCst);
                // An address may have changed while the others were downloaded.
                if !pending(&s) || s.filling.swap(true, Ordering::SeqCst) {
                    break;
                }
            }
        });
    }

    /// Write what was found at `url` into the records `ids` that still ask for
    /// it. A link item stays a link item whatever the address holds now; an
    /// address-only item becomes a link item (a video page) or a picture item.
    fn fill_records(&self, ids: &[String], url: &str, page: &Page) -> usize {
        // One writer at a time: two would overwrite each other's preview files.
        let _writing = lock(&self.fill_writing);
        // Asked again: another device may have filled them, or the address changed while downloading.
        let records: Vec<merge::ItemView> = ids.iter().filter_map(|id| self.record_view(id)).filter(|v| v.url == url && wants_fill(v)).collect();
        let (links, bare): (Vec<_>, Vec<_>) = records.into_iter().partition(|v| v.file.link || matches!(page, Page::Link { .. }));
        let mut n = if links.is_empty() { 0 } else { self.fill_links(&links, url, page) };
        match page {
            Page::Media(bytes, name) | Page::Image(bytes, name, _) => {
                let name = if name.is_empty() { crate::fetch::file_name(url) } else { name.clone() };
                for v in &bare {
                    let Ok((_, file)) = self.store_blobs(&v.id, bytes, &name) else { continue };
                    let r = self.edit_items(std::slice::from_ref(&v.id), &|d, c, now| {
                        if d.file.fk.is_empty() && d.url == url {
                            d.set_file(file.clone(), c, now);
                        }
                        Ok(())
                    });
                    if r.is_ok() {
                        n += 1;
                    }
                    // Another device may have filled it meanwhile with its own file key.
                    self.check_blobs(&v.id);
                }
            }
            Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
                let name = if name.is_empty() { crate::fetch::file_name(url) } else { name.clone() };
                let title = cite.title.trim().to_string();
                for v in &bare {
                    let Ok((_, file)) = self.store_blobs(&v.id, bytes, &name) else { continue };
                    let r = self.edit_items(std::slice::from_ref(&v.id), &|d, c, now| {
                        if d.file.fk.is_empty() && d.url == url {
                            d.set_file(file.clone(), c, now);
                            d.set_cite(Some(cite.clone()), c, now);
                            // Only a name the item got from its address is replaced by the paper title.
                            if !title.is_empty()
                                && d.name != title
                                && (d.name == url || d.name == address_name(url) || d.name == web_address_name(url))
                            {
                                d.set_name(&title, c, now);
                            }
                        }
                        Ok(())
                    });
                    if r.is_ok() {
                        n += 1;
                    }
                    // Another device may have filled it meanwhile with its own file key.
                    self.check_blobs(&v.id);
                }
            }
            Page::Paper { pdf: None, cite, .. } => {
                let title = cite.title.trim().to_string();
                for v in &bare {
                    let (name, stored_title) = self.link_names(std::slice::from_ref(v), url, url, &title);
                    let w = LinkWrite {
                        url,
                        name: &name,
                        title: &stored_title,
                        preview: None,
                        cite: Some(cite),
                        expect: Some(url),
                        ..Default::default()
                    };
                    if self.write_link(&v.id, w).unwrap_or(false) {
                        n += 1;
                    }
                }
            }
            _ => {}
        }
        for v in ids.iter().filter_map(|id| self.record_view(id)) {
            if !wants_fill(&v) {
                lock(&self.fill_tried).remove(&v.id); // the same address may be asked for again later
            }
        }
        n
    }

    /// Link items from what was found at `url`: the new preview, the page's
    /// title and, for a video page, the address the redirects ended at.
    fn fill_links(&self, records: &[merge::ItemView], url: &str, page: &Page) -> usize {
        let (to, title, picture, cite): (&str, String, Option<&[u8]>, Option<&Cite>) = match page {
            Page::Link { title, thumb, final_url } => (final_url.as_str(), title.clone(), thumb.as_ref().map(|t| t.0.as_slice()), None),
            Page::Image(bytes, _, title) => (url, title.clone(), Some(bytes.as_slice()), None),
            Page::Media(bytes, name) => (url, name.rsplit_once('.').map_or(name.as_str(), |x| x.0).to_string(), Some(bytes.as_slice()), None),
            Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
                let title = if cite.title.is_empty() {
                    name.rsplit_once('.').map_or(name.as_str(), |x| x.0).to_string()
                } else {
                    cite.title.clone()
                };
                (url, title, Some(bytes.as_slice()), Some(cite))
            }
            Page::NoImage(title) => (url, title.clone(), None, None),
            Page::Paper { pdf: None, cite, .. } => (url, cite.title.clone(), None, Some(cite)),
        };
        let preview = picture.and_then(|b| crate::backend::make_preview(b));
        let (name, title) = self.link_names(records, url, to, &title);
        let mut n = 0;
        for v in records {
            let w = LinkWrite { url: to, name: &name, title: &title, preview: preview.clone(), expect: Some(url), cite, ..Default::default() };
            if self.write_link(&v.id, w).unwrap_or(false) {
                n += 1;
            }
        }
        n
    }

    /// The name to give link items filled from `url` (now at `to`) with the
    /// page title `title` ("" = keep theirs), and the title to store. A name a
    /// person gave stays: only one the item got by itself is replaced, which is
    /// the title of the last download, or the one made from the address.
    pub(super) fn link_names(&self, records: &[merge::ItemView], url: &str, to: &str, title: &str) -> (String, String) {
        let Some(first) = records.first() else { return Default::default() };
        let m = lock(&self.merger);
        let view = m.view();
        let entry = view.shown_as(&first.id).and_then(|id| view.entry(id)).unwrap_or(first);
        let by_itself = records.iter().any(|v| !v.file.title.is_empty() && v.file.title == entry.name)
            || [url, to].iter().any(|u| entry.name == *u)
            || (!first.file.link && (entry.name == address_name(url) || entry.name == web_address_name(url)));
        if !by_itself {
            return (String::new(), title.to_string());
        }
        // The same link is already here (added again on a phone, say): its name stays.
        let other = m.find(entry.scope.as_deref(), &link::link_hash(to)).filter(|id| *id != entry.id).and_then(|id| view.entry(id));
        match other {
            Some(o) => (o.name.clone(), title.to_string()),
            None if title.is_empty() => (String::new(), entry.name.clone()),
            None => (title.to_string(), title.to_string()),
        }
    }

    /// The PDF of the paper link record `id`, asked for again explicitly ("PDF
    /// 다시 찾기" and a peer's `fetch_url` for a paper link): run the resolver on
    /// its address again and, when a PDF comes, write it as the record's original
    /// in one commit (its `cite`, name, address, tags and folders stay; it is no
    /// longer a link item).
    pub(crate) fn refind_paper_pdf(&self, id: &str) -> Res<()> {
        let Some(v) = self.record_view(id) else {
            return Err(tr("항목이 없습니다").to_string());
        };
        if !is_paper_link(&v) {
            return Err(tr("PDF를 찾지 못했습니다").to_string());
        }
        let url = v.url.clone();
        let page = self.fetch(&url).map_err(|_| tr("PDF를 찾지 못했습니다").to_string())?;
        self.write_paper_pdf(&v.id, &url, &v.file.fk, &page)
    }

    /// Put the PDF in `page` on the paper link record `id`: its original and new
    /// file group in one commit; `cite`, name, address, tags and folders stay.
    fn write_paper_pdf(&self, id: &str, url: &str, old_fk: &str, page: &Page) -> Res<()> {
        let Page::Paper { pdf: Some((bytes, name)), .. } = page else {
            return Err(tr("PDF를 찾지 못했습니다").to_string());
        };
        let name = if name.is_empty() { crate::fetch::file_name(url) } else { name.clone() };
        let (_, file) = self.store_blobs(id, bytes, &name)?;
        let wrote = AtomicBool::new(false);
        self.edit_items(std::slice::from_ref(&id.to_string()), &|d, c, now| {
            if d.url == url && d.cite.is_some() && !has_original(&d.file) && d.file.fk == old_fk {
                d.set_file(file.clone(), c, now);
                wrote.store(true, Ordering::Relaxed);
            }
            Ok(())
        })?;
        if wrote.load(Ordering::Relaxed) {
            self.check_blobs(id);
            Ok(())
        } else if self.record_view(id).is_some_and(|v| has_original(&v.file)) {
            Ok(())
        } else {
            Err(tr("PDF를 찾지 못했습니다").to_string())
        }
    }

    /// A connected device asks this desktop to fetch `url` as item `id`:
    /// download, write the blobs, then commit the record.
    pub fn fetch_for_peer(&self, url: &str, id: &str) -> Result<(), String> {
        const FAILED: &str = "this computer could not download it";
        if !gleanash_store::valid_id(id) {
            return Err("bad item id".into());
        }
        let ready = |v: &merge::ItemView| !wants_fill(v) && !is_paper_link(v);
        let filled = || self.record_view(id).is_some_and(|v| ready(&v));
        if filled() {
            return Ok(());
        }
        if !claim_fill(self, id, url) {
            // Being filled here already (the automatic fill or another explicit
            // retry): wait for it.
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(60) {
                if filled() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            return Err(FAILED.into());
        }
        let r = (|| -> Result<(), String> {
            let page = self.fetch(url)?;
            // The record (address only) usually comes with the same sync burst.
            let t0 = Instant::now();
            while self.record_view(id).is_none() && t0.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(100));
            }
            if let Some(v) = self.record_view(id) {
                if v.url != url {
                    // Another address by now: the automatic fill takes that one.
                    return Ok(());
                }
                if wants_fill(&v) {
                    if self.fill_records(&[id.to_string()], url, &page) == 0 && !filled() {
                        return Err(if matches!(page, Page::NoImage(_)) { crate::fetch::not_found() } else { FAILED.into() });
                    }
                    return Ok(());
                }
                if is_paper_link(&v) {
                    return self.write_paper_pdf(&v.id, url, &v.file.fk, &page);
                }
                return Ok(());
            }
            match &page {
                Page::Link { title, thumb, final_url } => {
                    let preview = thumb.as_ref().and_then(|t| crate::backend::make_preview(&t.0));
                    let title = if title.is_empty() { final_url } else { title };
                    self.write_link(id, LinkWrite { url: final_url, title, preview, ..Default::default() }).map(|_| ())
                }
                Page::Media(bytes, name) | Page::Image(bytes, name, _) => {
                    let name = if name.is_empty() { crate::fetch::file_name(url) } else { name.clone() };
                    self.add_file_as(id, bytes, &name, url).map(|_| ())
                }
                Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
                    let name = if name.is_empty() { crate::fetch::file_name(url) } else { name.clone() };
                    self.add_paper_file_as(id, bytes, &name, cite, url).map(|_| ())
                }
                Page::Paper { pdf: None, cite, .. } => {
                    let title = cite.title.trim();
                    let name = if title.is_empty() { url } else { title };
                    self.write_link(id, LinkWrite { url, name, title, preview: None, cite: Some(cite), ..Default::default() }).map(|_| ())
                }
                Page::NoImage(_) => Err(crate::fetch::not_found()),
            }
        })();
        // An explicit retry that found no PDF may be asked for again: do not keep
        // it in the automatic fill's tried set.
        if self.record_view(id).is_some_and(|v| v.url == url && is_paper_link(&v)) {
            lock(&self.fill_tried).remove(id);
        }
        r
    }
}
