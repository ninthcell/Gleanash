//! Downloading a web address: a file, or a page and its preview picture
//! The desktop does it itself (§7), for
//! its own links and to fill address-only and link items added or changed by
//! other devices.
//!
//! Another device of the library chooses some of these addresses, so only
//! hosts on the public internet are connected to (no SSRF).

use crate::embedlink::{embed_link, web_url};
use crate::i18n::tr;
use crate::paper::{Endpoints, Limiter, PdfGate};
use gleanash_core::cite::Cite;
use gleanash_core::link::tidy_url;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::ResponseExt;

const LIMIT: u64 = 200 * 1024 * 1024;
/// How much of a page is looked at (a YouTube watch page is over 1 MB).
const HTML_LIMIT: usize = 4_000_000;
/// The longest page title kept (characters).
const TITLE_LIMIT: usize = 200;
/// How much of an X post's text goes into its title (characters).
const X_TEXT: usize = 60;

/// Is `ip` on the public internet: not this computer, not the local network?
fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(a == 0 // unspecified, "this network"
                || a == 10
                || a == 127 // loopback
                || (a == 100 && (64..128).contains(&b)) // CGNAT
                || (a == 169 && b == 254) // link-local
                || (a == 172 && (16..32).contains(&b))
                || (a == 192 && b == 168)
                || a >= 224) // multicast, reserved, broadcast
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let inner = |hi: u16, lo: u16| public_ip(Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo)).into());
            if let Some(v4) = v6.to_ipv4_mapped() {
                public_ip(v4.into())
            } else if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                inner(s[6], s[7]) // NAT64
            } else if s[0] == 0x2002 {
                inner(s[1], s[2]) // 6to4
            } else {
                // Global unicast only: not ::, ::1, link-local, ULA, multicast, …
                s[0] & 0xe000 == 0x2000
            }
        }
    }
}

#[derive(Debug)]
struct Blocked;

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a public address")
    }
}

impl std::error::Error for Blocked {}

/// The one place addresses are checked. ureq asks it for every connection (the
/// first request and each redirect hop) and connects only to what it returns,
/// so a name cannot resolve to something else after the check (DNS rebinding).
#[derive(Debug, Default)]
struct PublicOnly {
    inner: DefaultResolver,
    /// A local test server let through: the unit tests, [`test_allow`].
    also: Option<SocketAddr>,
}

impl Resolver for PublicOnly {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut ok = self.empty();
        for a in self.inner.resolve(uri, config, timeout)?.iter() {
            if public_ip(a.ip()) || Some(*a) == self.also {
                ok.push(*a);
            }
        }
        if ok.is_empty() {
            return Err(ureq::Error::Other(Box::new(Blocked)));
        }
        Ok(ok)
    }
}

/// The error of an address that is refused.
pub fn blocked_message() -> &'static str {
    tr("이 기기나 내부 네트워크의 주소는 가져올 수 없습니다")
}

/// What is at a web address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// A picture, video or sound file: (bytes, file name).
    Media(Vec<u8>, String),
    /// A video page (YouTube, Bilibili, Vimeo, an X post with a video) or an X post
    /// whose page has no tags, only X's preview of it: its title, its
    /// thumbnail (bytes, file name) if it has one, and the address the
    /// redirects ended at.
    Link { title: String, thumb: Option<(Vec<u8>, String)>, final_url: String },
    /// Any other page with a preview picture: (bytes, file name, title).
    Image(Vec<u8>, String, String),
    /// A page with no picture: its title.
    NoImage(String),
    /// A paper link: its PDF (bytes, file name) when one was found, its
    /// metadata and the page the information came from.
    Paper { pdf: Option<(Vec<u8>, String)>, cite: Cite, page_url: String },
}

pub fn not_found() -> String {
    tr("그 주소에서 그림을 찾지 못했습니다").into()
}

fn config() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126 Safari/537.36")
}

fn agent(also: Option<SocketAddr>) -> ureq::Agent {
    // A proxy would resolve the name itself, past the check.
    let config = config().proxy(None).build();
    ureq::Agent::with_parts(config, DefaultConnector::default(), PublicOnly { also, ..Default::default() })
}

pub(crate) struct Got {
    pub body: Vec<u8>,
    pub content_type: String,
    pub content_disposition: String,
    /// Where the redirects ended (`url` itself when there were none).
    pub final_url: String,
}

/// A failed download: `status` when the server did answer (an HTTP error status).
pub(crate) struct Failed {
    pub status: Option<u16>,
    pub message: String,
}

fn failed(e: ureq::Error) -> Failed {
    Failed {
        status: match &e {
            ureq::Error::StatusCode(code) => Some(*code),
            _ => None,
        },
        message: match e {
            ureq::Error::Other(o) if o.is::<Blocked>() => blocked_message().to_string(),
            ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => tr("인터넷에 연결할 수 없습니다").to_string(),
            ureq::Error::Timeout(_) => tr("응답이 없습니다 (시간 초과)").to_string(),
            o => o.to_string(),
        },
    }
}

/// One GET through the public-only agent, with an optional Referer and Accept,
/// spaced per host by `limiter`. `max` caps the body at that many bytes (the
/// ordinary page and file limits apply when it is None).
pub(crate) fn get_in(
    agent: &ureq::Agent,
    url: &str,
    referer: Option<&str>,
    accept: Option<&str>,
    max: Option<u64>,
    limiter: &mut Limiter,
) -> Result<Got, Failed> {
    if !limiter.before(url) {
        return Err(Failed { status: None, message: "this site failed too many times".into() });
    }
    let mut req = agent.get(url);
    if let Some(r) = referer {
        req = req.header("Referer", r);
    }
    if let Some(a) = accept {
        req = req.header("Accept", a);
    }
    let resp = req.call().map_err(failed)?;
    let content_type = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let content_disposition = resp.headers().get("content-disposition").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let end = resp.get_uri();
    let moved = url.parse::<ureq::http::Uri>().map_or(true, |u| u != *end);
    let final_url = Some(end.to_string()).filter(|e| moved && web_url(e)).unwrap_or_else(|| url.to_string());
    let mut body = resp.into_body();
    let out = match max {
        Some(n) => {
            let mut buf = Vec::new();
            body.with_config().limit(n).reader().read_to_end(&mut buf).map_err(|e| Failed { status: None, message: e.to_string() })?;
            buf
        }
        None => read_body(body.with_config().limit(LIMIT).reader(), &content_type).map_err(|e| Failed { status: None, message: e.to_string() })?,
    };
    Ok(Got { body: out, content_type, content_disposition, final_url })
}

/// An answer's bytes: a picture, video, sound or PDF file whole (up to [`LIMIT`], past it the reader fails), anything
/// else (a page) only as far as it is looked at ([`HTML_LIMIT`]): a big page costs no more memory than that.
fn read_body(mut r: impl Read, content_type: &str) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    (&mut r).take(HTML_LIMIT as u64).read_to_end(&mut out)?;
    if out.len() == HTML_LIMIT && (is_media(content_type, &out) || is_pdf(content_type, &out)) {
        r.read_to_end(&mut out)?;
    }
    Ok(out)
}

/// The `<meta>` tags of a page as (key, content): the key is the tag's
/// `property`, `name`, `itemprop` or `http-equiv`, in lower case.
pub(crate) fn metas(html: &str) -> Vec<(String, String)> {
    let lower = html.to_ascii_lowercase();
    let b = html.as_bytes();
    let space = |c: u8| c.is_ascii_whitespace() || c == b'/';
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<meta") {
        let mut i = from + at + 5;
        from = i;
        if i >= b.len() || !space(b[i]) {
            continue;
        }
        let (mut key, mut content) = (None, None);
        loop {
            while i < b.len() && space(b[i]) {
                i += 1;
            }
            if i >= b.len() || b[i] == b'>' {
                break;
            }
            let start = i;
            while i < b.len() && !space(b[i]) && b[i] != b'=' && b[i] != b'>' {
                i += 1;
            }
            if i == start {
                i += 1; // a stray `=`
                continue;
            }
            let name = &lower[start..i];
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= b.len() || b[i] != b'=' {
                continue;
            }
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            // Every delimiter is ASCII, so the slices end on character boundaries.
            let value = match b.get(i) {
                Some(&q @ (b'"' | b'\'')) => {
                    let start = i + 1;
                    let end = b[start..].iter().position(|c| *c == q).map_or(b.len(), |n| start + n);
                    i = (end + 1).min(b.len());
                    &html[start..end]
                }
                _ => {
                    let start = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                        i += 1;
                    }
                    &html[start..i]
                }
            };
            match name {
                "property" | "name" | "itemprop" | "http-equiv" => key = Some(value.to_ascii_lowercase()),
                "content" => content = Some(unescape(value)),
                _ => {}
            }
        }
        if let (Some(k), Some(c)) = (key, content) {
            out.push((k, c));
        }
        from = i;
    }
    out
}

/// The content of the first of `keys` that has one.
pub(crate) fn meta<'a>(metas: &'a [(String, String)], keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| metas.iter().find(|(key, v)| key == k && !v.trim().is_empty()).map(|(_, v)| v.trim()))
}

/// HTML character references: the named ones titles and addresses use, and the numeric ones.
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|c| c == b';');
        let named = end.and_then(|e| match &rest[1..e] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            n => {
                let n = n.strip_prefix('#')?;
                let code = match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => n.parse(),
                };
                char::from_u32(code.ok()?)
            }
        });
        match (named, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// One line: runs of white space become one space.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn title_tag(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let at = lower.find("<title")?;
    let start = at + lower[at..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    Some(unescape(&html[start..end]))
}

/// The page's title: `og:title`, else `<title>`, without the site's tail. An X
/// post, whose title only names its author, is `@user: <the post's first words>`.
fn page_title(html: &str, metas: &[(String, String)], x: bool) -> String {
    let mut t = one_line(&meta(metas, &["og:title"]).map(String::from).or_else(|| title_tag(html)).unwrap_or_default());
    let user = x.then(|| t.strip_suffix(" on X")?.strip_suffix(')')?.rsplit_once("(@").map(|(_, u)| u.to_string())).flatten();
    if let Some(user) = user {
        let text: String = one_line(meta(metas, &["og:description"]).unwrap_or("")).chars().take(X_TEXT).collect();
        let text = text.trim_end();
        t = if text.is_empty() { format!("@{user}") } else { format!("@{user}: {text}") };
    }
    for tail in ["- YouTube", "_哔哩哔哩_bilibili", "on Vimeo"] {
        if let Some(head) = t.strip_suffix(tail) {
            t = head.trim_end().to_string();
        }
    }
    t.chars().take(TITLE_LIMIT).collect()
}

/// `@user` from the address of an X post; "" when it does not name one (`/i/status/…`).
fn x_author(url: &str) -> String {
    let user = url.split("://").nth(1).and_then(|r| r.split('/').nth(1)).unwrap_or("");
    if user.is_empty() || user == "i" { String::new() } else { format!("@{user}") }
}

pub(crate) fn absolute(u: &str, base: &str) -> String {
    if u.starts_with("http://") || u.starts_with("https://") {
        return u.to_string();
    }
    let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
    let host_end = base[scheme_end..].find('/').map(|i| i + scheme_end).unwrap_or(base.len());
    if let Some(s) = u.strip_prefix("//") {
        return format!("{}{}", &base[..scheme_end], s);
    }
    if u.starts_with('/') {
        return format!("{}{}", &base[..host_end], u);
    }
    let dir_end = base.rfind('/').filter(|i| *i >= host_end).unwrap_or(host_end);
    format!("{}/{}", &base[..dir_end], u)
}

pub fn file_name(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string()
}

fn is_picture(content_type: &str, h: &[u8]) -> bool {
    content_type.starts_with("image/")
        || h.starts_with(&[0xFF, 0xD8, 0xFF])
        || h.starts_with(b"\x89PNG")
        || h.starts_with(b"GIF8")
        || h.starts_with(b"BM")
        || (h.len() > 11 && &h[..4] == b"RIFF" && &h[8..12] == b"WEBP")
}

fn is_media(content_type: &str, h: &[u8]) -> bool {
    content_type.starts_with("video/") || content_type.starts_with("audio/") || is_picture(content_type, h)
}

/// How far into the body a PDF header may appear.
const PDF_HEAD: usize = 1024;

/// Is the answer a PDF? The body must carry the `%PDF-` mark near its start, whatever
/// the server calls it (a bot-check page may come with `Content-Type: application/pdf`).
pub(crate) fn is_pdf(content_type: &str, h: &[u8]) -> bool {
    let ct = content_type.split(';').next().unwrap_or("").trim();
    let named = ct.is_empty()
        || ct.eq_ignore_ascii_case("application/pdf")
        || ct.eq_ignore_ascii_case("application/x-pdf")
        || ct.eq_ignore_ascii_case("application/octet-stream");
    let head = &h[..h.len().min(PDF_HEAD)];
    named && head.windows(5).any(|w| w == b"%PDF-")
}

/// The parameters of a `Content-Disposition` header as (lower-case name, value).
fn disposition_params(header: &str) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = header.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            '\\' if quoted => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let mut out = Vec::new();
    for part in parts.into_iter().skip(1) {
        let Some((k, v)) = part.split_once('=') else { continue };
        let text = unquote(v.trim());
        out.push((k.trim().to_ascii_lowercase(), text));
    }
    out
}

fn unquote(v: &str) -> String {
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let mut out = String::new();
        let mut esc = false;
        for c in v[1..v.len() - 1].chars() {
            if esc {
                out.push(c);
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else {
                out.push(c);
            }
        }
        out
    } else {
        v.to_string()
    }
}

fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// An RFC 5987 value (`UTF-8''%EA%B8%80.pdf`).
fn decode_rfc5987(v: &str) -> Option<String> {
    let mut parts = v.splitn(3, '\'');
    let charset = parts.next()?;
    parts.next()?;
    let value = parts.next()?;
    if !charset.eq_ignore_ascii_case("utf-8") {
        return None;
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_digit(*bytes.get(i + 1)?)?;
            let lo = hex_digit(*bytes.get(i + 2)?)?;
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// No path separators or control characters.
fn clean_file_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control() && *c != '/' && *c != '\\').collect::<String>().trim().to_string()
}

/// The file name of a PDF: `Content-Disposition` (`filename*`, else `filename`), else the
/// address's last piece; always with a `.pdf` extension.
pub(crate) fn pdf_file_name(disposition: &str, url: &str) -> String {
    let params = disposition_params(disposition);
    let extended = params.iter().find(|(k, _)| k == "filename*").and_then(|(_, v)| decode_rfc5987(v));
    let plain = params.into_iter().find(|(k, _)| k == "filename").map(|(_, v)| v);
    let raw = extended.or(plain).unwrap_or_else(|| file_name(url));
    let clean = clean_file_name(&raw);
    if clean.to_ascii_lowercase().ends_with(".pdf") {
        clean
    } else {
        format!("{clean}.pdf")
    }
}

/// Where a `t.co` page sends a browser: it answers one with a page, not a redirect.
fn refresh_target(metas: &[(String, String)]) -> Option<String> {
    let content = meta(metas, &["refresh"])?;
    let at = content.to_ascii_lowercase().find("url=")?;
    Some(content[at + 4..].trim().trim_matches(['"', '\'']).to_string()).filter(|u| web_url(u))
}

/// Is a page of `site` with the picture at `image` a video page (a link item)?
/// An X post with only pictures is not: its picture is what the person collects.
fn is_video(site: Option<&str>, image: Option<&str>) -> bool {
    match site {
        Some("youtube" | "bilibili" | "vimeo") => true,
        Some("x") => image.is_some_and(|i| i.contains("_video_thumb/")),
        _ => false,
    }
}

/// The same for a picture dropped from a browser: its link goes to `url`, the
/// picture itself is from `image` (nothing is downloaded to tell).
pub fn video_page(url: &str, image: Option<&str>) -> bool {
    is_video(embed_link(url).map(|l| l.site), image)
}

#[cfg(test)]
fn fetch_with(agent: &ureq::Agent, url: &str) -> Result<Page, String> {
    fetch_with_in(agent, url, &mut Limiter::none(), &Endpoints::default(), None)
}

pub(crate) fn fetch_with_in(
    agent: &ureq::Agent,
    raw_url: &str,
    limiter: &mut Limiter,
    endpoints: &Endpoints,
    gate: Option<&PdfGate<'_>>,
) -> Result<Page, String> {
    let url = tidy_url(raw_url);
    let link = crate::paper::paper_link(&url);
    let web = url.starts_with("http://") || url.starts_with("https://");
    if link.is_none() && !web {
        return Err(tr("웹 주소가 아닙니다").into());
    }
    // A `doi:` address has no scheme of its own: its information page is the address to fetch.
    let target = match &link {
        Some(l) if !web => l.page.clone(),
        _ => url.clone(),
    };
    let deadline = Instant::now() + crate::paper::TOTAL_LIMIT;
    let first = get_in(agent, &target, None, None, None, limiter);
    limiter.note(&target, first.is_ok());
    let mut got = match crate::paper::resolve(agent, &url, link, &target, first, limiter, endpoints, deadline, gate)? {
        crate::paper::Outcome::Page(page) => return Ok(page),
        crate::paper::Outcome::Other(got) => got,
    };
    if is_media(&got.content_type, &got.body) {
        return Ok(Page::Media(got.body, file_name(&url)));
    }
    if is_pdf(&got.content_type, &got.body) {
        let name = pdf_file_name(&got.content_disposition, &url);
        return Ok(Page::Media(got.body, name));
    }
    if !got.content_type.contains("html") {
        return Err(not_found());
    }
    let text = |g: &Got| String::from_utf8_lossy(&g.body).into_owned(); // read_body kept HTML_LIMIT of it
    let mut html = text(&got);
    let mut tags = metas(&html);
    if got.final_url.split("://").nth(1).is_some_and(|r| r.starts_with("t.co/")) {
        if let Some(next) = refresh_target(&tags) {
            let r = get_in(agent, &next, None, None, None, limiter);
            limiter.note(&next, r.is_ok());
            got = r.map_err(|e| e.message)?;
            html = text(&got);
            tags = metas(&html);
        }
    }
    let embed = embed_link(&got.final_url);
    let site = embed.as_ref().map(|l| l.site);
    let mut image = meta(&tags, &["og:image:secure_url", "og:image", "twitter:image"]).map(|i| absolute(i, &got.final_url));
    // An X post with only pictures is not a video page: its picture is what the person collects.
    let video = is_video(site, image.as_deref());
    // X gives most clients a page without tags. Its preview of the post is a reduced
    // picture (with a play sign on a video), so it is never an original: any such post is a link.
    let untagged = embed.filter(|l| l.site == "x" && image.is_none());
    if let Some(post) = &untagged {
        image = Some(format!("{}{}", endpoints.x_preview, post.id));
    }
    let title = if site == Some("x") && meta(&tags, &["og:title"]).is_none() {
        x_author(&got.final_url)
    } else {
        page_title(&html, &tags, site == Some("x"))
    };
    // No answer is a failure of the whole fetch (it is tried again later); an
    // answer without a picture is a page without one.
    let thumb = match image {
        None => None,
        Some(i) => {
            let r = get_in(agent, &i, None, None, None, limiter);
            // X answers 404 for a post without a picture: the host works, so that is no
            // failure to count. Any other refusal is, and the post is tried again later.
            let no_preview = untagged.is_some() && matches!(&r, Err(e) if e.status == Some(404));
            limiter.note(&i, r.is_ok() || no_preview);
            match r {
                Ok(g) => is_picture(&g.content_type, &g.body).then(|| (g.body, file_name(&i))),
                Err(e) if no_preview || (untagged.is_none() && e.status.is_some()) => None,
                Err(e) => return Err(e.message),
            }
        }
    };
    Ok(match thumb {
        // No preview: a post with only text, or one that is gone.
        None if untagged.is_some() => Page::NoImage(title),
        thumb if video || untagged.is_some() => Page::Link { title, thumb, final_url: got.final_url },
        Some((bytes, name)) => Page::Image(bytes, name, title),
        None => Page::NoImage(title),
    })
}

/// Debug builds in test mode only (`GLEANASH_TEST_CONTROL=1` and a separate profile):
/// `GLEANASH_TEST_FETCH_ALLOW=ip:port` lets that one local server through, which stands
/// in for a web site in `web/tests/desktop_e2e.mjs`. Release builds never read it.
fn test_allow() -> Option<SocketAddr> {
    // Not even a `test-hooks` build: this one opens the address filter.
    let on = cfg!(debug_assertions) && crate::test_mode();
    on.then(|| std::env::var("GLEANASH_TEST_FETCH_ALLOW").ok()?.parse().ok()).flatten()
}

/// What is at `url`; `open_copy` is the "find an open copy" setting (when off,
/// a paper's DOI is never sent to OpenAlex), and `gate` can stop a paper's PDF
/// download once its metadata is known.
pub(crate) fn fetch_page_with(url: &str, open_copy: bool, gate: Option<&PdfGate<'_>>) -> Result<Page, String> {
    let agent = agent(test_allow());
    crate::paper::with_round(|limiter| {
        fetch_with_in(&agent, url, limiter, &Endpoints { open_copy, ..Default::default() }, gate)
    })
}

/// What is at `url`.
pub fn fetch_page(url: &str) -> Result<Page, String> {
    fetch_page_with(url, true, None)
}

impl Page {
    /// The picture or file it gives, a video page's thumbnail included: (bytes, file name).
    /// Not an X post's preview: it may be reduced or carry a play sign, so it must not
    /// replace a picture that came from the post itself.
    pub fn picture(self) -> Option<(Vec<u8>, String)> {
        match self {
            Page::Link { final_url, .. } if embed_link(&final_url).is_some_and(|l| l.site == "x") => None,
            Page::Media(b, name) | Page::Image(b, name, _) => Some((b, name)),
            Page::Link { thumb, .. } => thumb,
            Page::NoImage(_) | Page::Paper { .. } => None,
        }
    }

    /// The page's title; "" for a file.
    pub fn title(&self) -> &str {
        match self {
            Page::Link { title, .. } | Page::Image(_, _, title) | Page::NoImage(title) => title,
            Page::Media(..) | Page::Paper { .. } => "",
        }
    }
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
