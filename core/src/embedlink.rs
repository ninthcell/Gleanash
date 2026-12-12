//! Which addresses may be opened, and which have an official embed
//! The twin of `webUrl` and `embedLink`
//! in `web/js/1-core.js`: the same rules and results; the table
//! `web/tests/embed_links.json` tests both.

use serde::Serialize;

/// A video or post address with an official embed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EmbedLink {
    /// `"youtube"`, `"bilibili"`, `"vimeo"` or `"x"`.
    pub site: &'static str,
    pub id: String,
    /// Start time in seconds.
    pub start: u32,
    /// The part number of a Bilibili video (1 elsewhere).
    pub page: u32,
    /// The player's address, built from the checked id and numbers only.
    pub embed: String,
    /// Names the content (the start time is not part of it).
    pub canonical: String,
    /// A YouTube Shorts address (shown 9:16).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shorts: bool,
}

/// An address the app may open: `http://` or `https://`, no space or control
/// character, at most 2,000 characters.
pub fn web_url(u: &str) -> bool {
    // U+FEFF counts as a space in the web's `\s`, not in `char::is_whitespace`.
    (u.starts_with("http://") || u.starts_with("https://"))
        && !u.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\u{feff}')
        && u.chars().count() <= 2000
}

// A host must be one of these exactly (ASCII case aside): a port, a `user@` or a `\` in it matches nothing.
const YOUTUBE_HOSTS: [&str; 4] = ["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com"];
const BILIBILI_HOSTS: [&str; 3] = ["bilibili.com", "www.bilibili.com", "m.bilibili.com"];
const VIMEO_HOSTS: [&str; 2] = ["vimeo.com", "www.vimeo.com"];
const X_HOSTS: [&str; 6] = ["x.com", "www.x.com", "mobile.x.com", "twitter.com", "www.twitter.com", "mobile.twitter.com"];

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// One to six digits.
fn number(s: &str) -> Option<u32> {
    if s.len() <= 6 && digits(s) {
        s.parse().ok()
    } else {
        None
    }
}

/// A start time: `90`, `90s`, `1m30s`, `1h2m3s` (`90.5`: whole seconds); anything else is 0.
fn start_seconds(v: &str) -> u32 {
    fn parse(mut rest: &str) -> Option<u32> {
        let mut total = 0;
        for (unit, seconds) in [('h', 3600), ('m', 60)] {
            if let Some((n, after)) = rest.split_once(unit) {
                total += number(n)? * seconds;
                rest = after;
            }
        }
        if rest.is_empty() {
            return Some(total);
        }
        let n = match (rest.strip_suffix('s'), rest.split_once('.')) {
            (Some(n), _) => n,
            (None, Some((n, fraction))) if fraction.bytes().all(|b| b.is_ascii_digit()) => n,
            _ => rest,
        };
        Some(total + number(n)?)
    }
    parse(v).unwrap_or(0)
}

/// What `u` shows, or `None` when it is not a web address of a video or post this app can embed.
pub fn embed_link(u: &str) -> Option<EmbedLink> {
    if !web_url(u) {
        return None;
    }
    let rest = u.split_once("://")?.1;
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (rest, search) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.to_ascii_lowercase();
    let mut seg: Vec<&str> = path.split('/').collect();
    if seg.last() == Some(&"") {
        seg.pop();
    }
    // The first `name=` of the query, as written.
    let query = |name: &str| search.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('='));
    // The same in the fragment (Vimeo's start time is `#t=`).
    let hash_part = |name: &str| fragment.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('='));

    if host == "youtu.be" || YOUTUBE_HOSTS.contains(&host.as_str()) {
        let (id, shorts) = if host == "youtu.be" {
            match seg[..] {
                [id] => (id, false),
                _ => return None,
            }
        } else {
            match seg[..] {
                ["watch"] => (query("v")?, false),
                [kind @ ("shorts" | "live" | "embed"), id] => (id, kind == "shorts"),
                _ => return None,
            }
        };
        // `videoseries` (a playlist) and `live_stream` (a channel) are 11 characters but name no video.
        let id_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        if id.len() != 11 || !id.bytes().all(id_char) || id == "videoseries" || id == "live_stream" {
            return None;
        }
        let start = start_seconds(query("t").or_else(|| query("start")).unwrap_or(""));
        let from = if start > 0 { format!("start={start}&") } else { String::new() };
        return Some(EmbedLink {
            site: "youtube",
            id: id.to_string(),
            start,
            page: 1,
            embed: format!("https://www.youtube-nocookie.com/embed/{id}?{from}playsinline=1&rel=0"),
            canonical: format!("youtube:{id}"),
            shorts,
        });
    }
    if BILIBILI_HOSTS.contains(&host.as_str()) {
        let ["video", id] = seg[..] else { return None };
        let video = match (id.strip_prefix("BV"), id.strip_prefix("av")) {
            (Some(b), _) if b.len() == 10 && b.bytes().all(|b| b.is_ascii_alphanumeric()) => format!("bvid={id}"),
            (_, Some(n)) if digits(n) => format!("aid={n}"),
            _ => return None,
        };
        let page = query("p").and_then(number).filter(|p| *p > 0).unwrap_or(1);
        let start = start_seconds(query("t").unwrap_or(""));
        return Some(EmbedLink {
            site: "bilibili",
            id: id.to_string(),
            start,
            page,
            embed: format!("https://player.bilibili.com/player.html?{video}&p={page}&t={start}&high_quality=1&autoplay=0"),
            canonical: format!("bilibili:{id}:{page}"),
            shorts: false,
        });
    }
    if host == "player.vimeo.com" || VIMEO_HOSTS.contains(&host.as_str()) {
        // An unlisted video needs its key (`h`) as well as its number.
        let (id, key) = if host == "player.vimeo.com" {
            match seg[..] {
                ["video", id] => (id, query("h")),
                _ => return None,
            }
        } else {
            match seg[..] {
                [id] => (id, None),
                [id, key] if digits(id) => (id, Some(key)),
                ["channels", name, id] if !name.is_empty() => (id, None),
                ["groups", name, "videos", id] | ["showcase" | "album", name, "video", id] if !name.is_empty() => (id, None),
                _ => return None,
            }
        };
        let key_char = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if id.len() > 20 || !digits(id) || key.is_some_and(|k| k.is_empty() || k.len() > 20 || !k.bytes().all(key_char)) {
            return None;
        }
        let start = start_seconds(hash_part("t").unwrap_or(""));
        let key = key.map(|k| format!("h={k}&")).unwrap_or_default();
        let at = if start > 0 { format!("#t={start}s") } else { String::new() };
        return Some(EmbedLink {
            site: "vimeo",
            id: id.to_string(),
            start,
            page: 1,
            embed: format!("https://player.vimeo.com/video/{id}?{key}dnt=1{at}"),
            canonical: format!("vimeo:{id}"),
            shorts: false,
        });
    }
    if X_HOSTS.contains(&host.as_str()) {
        // <user>/status/<id>, and after it nothing or one photo / video of the post.
        let id = match seg[..] {
            [user, "status", id] if !user.is_empty() => id,
            [user, "status", id, "photo" | "video", n] if !user.is_empty() && digits(n) => id,
            _ => return None,
        };
        if id.len() > 20 || !digits(id) {
            return None;
        }
        // The viewer adds the theme and the language.
        return Some(EmbedLink {
            site: "x",
            id: id.to_string(),
            start: 0,
            page: 1,
            embed: format!("https://platform.twitter.com/embed/Tweet.html?id={id}&dnt=true"),
            canonical: format!("x:{id}"),
            shorts: false,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// The table shared with `web/tests/embed_links.mjs`.
    #[test]
    fn shared_table() {
        let table: Value = serde_json::from_str(include_str!("../../web/tests/embed_links.json")).unwrap();
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() >= 60, "{} cases", cases.len());
        for c in cases {
            let mut url = c["url"].as_str().unwrap().to_string();
            // `pad_to`: the address filled up with "a" to this many characters (the length limit).
            if let Some(n) = c["pad_to"].as_u64() {
                let have = url.chars().count();
                url.extend(std::iter::repeat_n('a', n as usize - have));
            }
            let name = c["url"].as_str().unwrap();
            assert_eq!(web_url(&url), c["web"].as_bool().unwrap(), "web_url({name:?}) {}", c["pad_to"]);
            let got = serde_json::to_value(embed_link(&url)).unwrap();
            assert_eq!(got, c["link"], "embed_link({name:?}) {}", c["pad_to"]);
        }
    }
}
