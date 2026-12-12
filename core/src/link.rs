//! Link items: the web page at the item's `url` is the content
//!
//! A link item is an ordinary item (kind `i`) whose file group carries
//! `FileInfo.link`. It holds the page's thumbnail as its preview (sealed under
//! its own `fk`) and no original ([`FileInfo::has_original`]).
//!
//! This module is the one place that decides what a link record looks like, so
//! the desktop (`Session::set_link`) and the browser (`merge.set_link`) write
//! the same document.

use crate::clip::Preview;
use crate::embedlink::embed_link;
use crate::hlc::Clock;
use crate::merge::{FileInfo, ItemDoc};

/// The `ch` of a link item: standard base64 (padded) of the SHA-256 of
/// `"gleanash:link:" ‖ canonical`, where `canonical` is [`embed_link`]'s name of
/// the content, or the address itself when it is not one it knows. So equal
/// links group like equal files.
pub fn link_hash(url: &str) -> String {
    let canonical = embed_link(url).map_or_else(|| url.to_string(), |l| l.canonical);
    crate::sha256::b64e(&crate::sha256::sha256(format!("gleanash:link:{canonical}").as_bytes()))
}

/// Whether `d` is a link item or an address-only item (an item with an address
/// and no file yet): its address is its content.
pub fn is_link(d: &ItemDoc) -> bool {
    d.file.link || (d.file.fk.is_empty() && d.file.clip.is_none() && !d.url.is_empty())
}

/// The address as it is stored for a link: trimmed, an `HTTP://` or `HTTPS://`
/// scheme in lower case ([`crate::embedlink::web_url`] takes only that).
pub fn tidy_url(url: &str) -> String {
    let url = url.trim();
    for scheme in ["http://", "https://"] {
        if url.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme)) {
            return format!("{scheme}{}", &url[scheme.len()..]);
        }
    }
    url.to_string()
}

/// What a record is written to as a link item.
#[derive(Clone, Debug)]
pub struct NewLink<'a> {
    pub url: &'a str,
    /// The name to give the record; "" keeps it (a new one: the title, else
    /// the address). The caller decides whether a person's name stays.
    pub name: &'a str,
    /// The page's title, kept in the file group ([`FileInfo::title`]).
    pub title: &'a str,
    /// The file key the preview is sealed with (new, random, base64).
    pub fk: &'a str,
    /// The preview's size and colours, when one is sealed with the commit (`has_thumb`).
    pub preview: Option<Preview>,
    pub now: u64,
}

/// The document of `old` (None: a new record) as a link item: the whole file
/// group, the address and the name, stamped by the device's clock. `added`
/// stays that of `old`. None, nothing to write: no address or no key is given,
/// or `old` is neither a link item nor an address-only item (it holds a file,
/// perhaps one another device filled in meanwhile).
pub fn write(old: Option<ItemDoc>, n: &NewLink, c: &mut Clock) -> Option<ItemDoc> {
    let url = n.url.trim();
    if url.is_empty() || n.fk.is_empty() || old.as_ref().is_some_and(|d| !is_link(d)) {
        return None;
    }
    let p = n.preview.as_ref();
    let mut file = FileInfo {
        ext: "url".into(),
        width: p.map_or(0, |p| p.width.min(16384)),
        height: p.map_or(0, |p| p.height.min(16384)),
        added: old.as_ref().map(|d| d.file.added).filter(|a| *a > 0).unwrap_or(n.now as i64),
        fk: n.fk.to_string(),
        has_thumb: p.is_some(),
        ch: link_hash(url),
        link: true,
        title: n.title.trim().to_string(),
        ..Default::default()
    };
    if let Some(p) = p {
        // At most 8 colours; shares that do not fit the colours are left out.
        file.set_palette(p.palette.clone(), p.palette_w.clone());
    }
    let name = n.name.trim();
    Some(match old {
        None => {
            let first = [name, n.title.trim(), url].into_iter().find(|s| !s.is_empty()).unwrap_or(url);
            let mut d = ItemDoc::new(first, file, c, n.now);
            d.set_url(url, c, n.now);
            d
        }
        Some(mut d) => {
            d.set_file(file, c, n.now);
            if d.url != url {
                d.set_url(url, c, n.now);
            }
            if !name.is_empty() && d.name != name {
                d.set_name(name, c, n.now);
            }
            d
        }
    })
}

#[cfg(test)]
mod tests;
