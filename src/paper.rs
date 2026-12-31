//! Paper links: what a paper address names, the metadata of its page, and
//! finding a PDF for it.
//!
//! The address rules ([`paper_link`]) are a small table shared with
//! `src/paper_links.json`; page metadata is read from Highwire `citation_*`
//! tags (with Dublin Core and PRISM as fallbacks), DOI content negotiation
//! gives CSL-JSON, and the PDF is the first of a few candidate addresses that
//! answers with `%PDF-`.

use crate::embedlink::web_url;
use crate::fetch::{self, Failed, Got, Page};
use gleanash_core::cite::{Cite, Name};
use gleanash_core::link::tidy_url;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// At least this long between two requests to the same host.
pub(crate) const HOST_INTERVAL: Duration = Duration::from_secs(1);
/// One import looks for a paper PDF for at most this long.
pub(crate) const TOTAL_LIMIT: Duration = Duration::from_secs(90);
/// The most PDF candidate addresses tried for one import.
const MAX_CANDIDATES: usize = 6;
/// At least this many answered HTTP errors (and other failures) in a row
/// stop requests to the host for the rest of the round.
const MAX_HOST_FAILURES: u32 = 5;
/// The size limit of a DOI content negotiation (CSL-JSON) response.
const CSL_LIMIT: u64 = 1024 * 1024;
const CSL_ACCEPT: &str = "application/vnd.citationstyles.csl+json";
/// The size limit of an OpenAlex response.
const OPENALEX_LIMIT: u64 = 1024 * 1024;

/// Where the resolver sends requests. Production uses the defaults; tests
/// point the DOI resolver and OpenAlex at their local stand-in.
#[derive(Clone, Copy)]
pub(crate) struct Endpoints {
    /// The base address of DOI content negotiation (`https://doi.org/`).
    pub doi: &'static str,
    /// The base address of OpenAlex (`https://api.openalex.org/`).
    pub openalex: &'static str,
    /// Where X keeps the preview picture of a post, by the post's id.
    pub x_preview: &'static str,
    /// The "find an open copy" setting: when off, OpenAlex is never asked.
    pub open_copy: bool,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            doi: "https://doi.org/",
            openalex: "https://api.openalex.org/",
            x_preview: "https://jf.x.com/images/media-preview/",
            open_copy: true,
        }
    }
}

/// Called once the metadata of a paper is known and before its PDF
/// candidates are downloaded; true stops the search (the caller already has
/// the paper and does not need the file).
pub(crate) type PdfGate<'a> = dyn Fn(&Cite) -> bool + 'a;

/// Identifiers of a paper: `(doi, arxiv)` in the forms [`Cite`] stores them
/// (lower-case DOI, arXiv id with or without `vN`).
pub(crate) fn ids_from_link(id: &str) -> (String, String) {
    if let Some(doi) = id.strip_prefix("doi:") {
        (doi.to_string(), String::new())
    } else if let Some(arxiv) = id.strip_prefix("arxiv:") {
        (String::new(), arxiv.to_string())
    } else {
        (String::new(), String::new())
    }
}

/// The identifiers of a `Cite`, with the ones its address gives filled in when
/// the metadata has none.
pub(crate) fn ids_with_link(cite: &Cite, link_id: &str) -> (String, String) {
    let (mut doi, mut arxiv) = (cite.doi.clone(), cite.arxiv.clone());
    if doi.is_empty() || arxiv.is_empty() {
        let (from_link_doi, from_link_arxiv) = ids_from_link(link_id);
        if doi.is_empty() {
            doi = from_link_doi;
        }
        if arxiv.is_empty() {
            arxiv = from_link_arxiv;
        }
    }
    (doi, arxiv)
}

/// The identifiers of an item already in the library: its `cite`, else the
/// address it was added from.
pub(crate) fn ids_of_item(cite: Option<&Cite>, url: &str) -> (String, String) {
    let (mut doi, mut arxiv) = cite.map_or_else(|| (String::new(), String::new()), |c| (c.doi.clone(), c.arxiv.clone()));
    if doi.is_empty() || arxiv.is_empty() {
        let id = paper_link(url).map(|l| l.id).unwrap_or_default();
        let (from_link_doi, from_link_arxiv) = ids_from_link(&id);
        if doi.is_empty() {
            doi = from_link_doi;
        }
        if arxiv.is_empty() {
            arxiv = from_link_arxiv;
        }
    }
    (doi, arxiv)
}

/// The arXiv identifier of an address when that address names a version (`vN`).
pub(crate) fn address_arxiv_version(link_id: &str) -> Option<String> {
    let arxiv = link_id.strip_prefix("arxiv:")?;
    has_arxiv_version(arxiv).then(|| arxiv.to_string())
}

/// Is the paper `(doi, arxiv)` (inserted at an address whose arXiv identifier,
/// if any, is `required_arxiv`) the same as an item with `old_doi`,
/// `old_arxiv`? A versioned arXiv address only matches that version; otherwise
/// an equal DOI or an equal arXiv number without its version matches.
pub(crate) fn same_paper(doi: &str, arxiv: &str, required_arxiv: Option<&str>, old_doi: &str, old_arxiv: &str) -> bool {
    if let Some(required) = required_arxiv {
        return old_arxiv == required;
    }
    (!doi.is_empty() && doi == old_doi)
        || (!arxiv.is_empty() && !old_arxiv.is_empty() && arxiv_base(arxiv) == arxiv_base(old_arxiv))
}

/// What the address rules say about a paper address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperLink {
    /// `arxiv:<ID>[vN]`, `doi:<lower-case DOI>`, `pmc:PMC<n>`, or empty when
    /// the address is an ordinary web page.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// The information page: the abs page of an arXiv paper, the doi.org
    /// address of a DOI, a PMC article page, or the address itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub page: String,
    /// PDF addresses the rules give, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pdf: Vec<String>,
}

/// The address rules of the design: arXiv, DOI and PMC forms, and any other
/// web address as itself.
pub fn paper_link(url: &str) -> Option<PaperLink> {
    if let Some(rest) = strip_prefix_ci(url, "doi:") {
        let doi = tidy_doi(rest)?;
        let page = format!("https://doi.org/{doi}");
        return Some(doi_link(doi, page));
    }
    let (scheme, rest) = split_scheme(url)?;
    if rest.is_empty()
        || url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\u{feff}')
        || url.chars().count() > 2000
    {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return None;
    }
    let host = authority.to_ascii_lowercase();
    let after = &rest[authority_end..];
    let path = after.strip_prefix('/').unwrap_or("").split(['?', '#']).next().unwrap_or("");
    // The address as stored for an ordinary page: the scheme in lower case.
    let page_self = format!("{scheme}://{rest}");

    if matches!(host.as_str(), "arxiv.org" | "www.arxiv.org" | "export.arxiv.org") {
        if let Some(link) = arxiv_link(path) {
            return Some(link);
        }
        return Some(other_link(page_self));
    }
    if matches!(host.as_str(), "doi.org" | "www.doi.org" | "dx.doi.org" | "www.dx.doi.org") {
        return tidy_doi(path).map(|doi| {
            let page = format!("https://doi.org/{doi}");
            doi_link(doi, page)
        });
    }
    if matches!(host.as_str(), "pmc.ncbi.nlm.nih.gov" | "ncbi.nlm.nih.gov" | "www.ncbi.nlm.nih.gov") {
        if let Some(link) = pmc_link(&host, path) {
            return Some(link);
        }
        return Some(other_link(page_self));
    }
    if matches!(host.as_str(), "link.springer.com" | "www.link.springer.com") {
        if let Some(doi) = springer_doi(path) {
            return Some(doi_link(doi, page_self));
        }
    }
    if let Some(doi) = publisher_doi(path) {
        return Some(doi_link(doi, page_self));
    }
    Some(other_link(page_self))
}

fn other_link(page: String) -> PaperLink {
    PaperLink { page, ..Default::default() }
}

fn doi_link(doi: String, page: String) -> PaperLink {
    PaperLink { id: format!("doi:{doi}"), page, ..Default::default() }
}

fn arxiv_link(path: &str) -> Option<PaperLink> {
    let path = path.trim_end_matches('/');
    let (kind, rest) = path.split_once('/')?;
    if !matches!(kind, "abs" | "pdf" | "html") {
        return None;
    }
    let rest = rest.trim_end_matches('/');
    let rest = if kind == "pdf" && rest.get(rest.len().saturating_sub(4)..).is_some_and(|s| s.eq_ignore_ascii_case(".pdf")) {
        &rest[..rest.len() - 4]
    } else {
        rest
    };
    let id = clean_arxiv(rest)?;
    Some(PaperLink {
        id: format!("arxiv:{id}"),
        page: format!("https://arxiv.org/abs/{id}"),
        pdf: vec![format!("https://arxiv.org/pdf/{id}")],
    })
}

fn pmc_link(host: &str, path: &str) -> Option<PaperLink> {
    let path = path.trim_end_matches('/');
    let rest = if host == "pmc.ncbi.nlm.nih.gov" {
        path.strip_prefix("articles/")?
    } else {
        path.strip_prefix("pmc/articles/")?
    };
    let id_part = rest.split('/').next()?;
    let digits = strip_prefix_ci(id_part, "pmc")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let pmcid = format!("PMC{digits}");
    Some(PaperLink {
        id: format!("pmc:{pmcid}"),
        page: format!("https://pmc.ncbi.nlm.nih.gov/articles/{pmcid}/"),
        ..Default::default()
    })
}

fn springer_doi(path: &str) -> Option<String> {
    let rest = path.strip_prefix("article/")?.trim_end_matches('/');
    if !rest.starts_with("10.") {
        return None;
    }
    tidy_doi(rest)
}

/// A DOI in a publisher's `/doi/...` path (ACM, Wiley, Taylor & Francis, SAGE, ACS, ...).
fn publisher_doi(path: &str) -> Option<String> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let pos = segs.iter().position(|s| s.eq_ignore_ascii_case("doi"))?;
    let mut i = pos + 1;
    while i < segs.len()
        && matches!(
            segs[i].to_ascii_lowercase().as_str(),
            "full" | "abs" | "pdf" | "epdf" | "html" | "reader"
        )
    {
        i += 1;
    }
    if i >= segs.len() || !segs[i].starts_with("10.") {
        return None;
    }
    tidy_doi(&segs[i..].join("/"))
}

/// Clean and check a DOI: lower case, with trailing `.`, `,`, `)`, `.pdf`,
/// `/full`, `/abstract` and `/` removed. Returns `None` unless it starts with
/// `10.` and has a 4–9 digit prefix and a non-empty suffix.
fn tidy_doi(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some(rest) = strip_prefix_ci(s, "doi:") {
        s = rest.trim();
    }
    for prefix in ["https://doi.org/", "http://doi.org/", "https://dx.doi.org/", "http://dx.doi.org/"] {
        if let Some(rest) = strip_prefix_ci(s, prefix) {
            s = rest.trim();
            break;
        }
    }
    if !s.starts_with("10.") {
        s = find_doi_start(s)?;
    }
    if let Some(end) = s.find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>')) {
        s = &s[..end];
    }
    let mut s = s.to_string();
    loop {
        let before = s.len();
        let lower = s.to_ascii_lowercase();
        for suffix in [".pdf", "/full", "/abstract", "/", ".", ",", ")"] {
            if lower.ends_with(suffix) {
                s.truncate(s.len() - suffix.len());
                break;
            }
        }
        if s.len() == before {
            break;
        }
    }
    let s = s.to_ascii_lowercase();
    valid_doi(&s).then_some(s)
}

fn find_doi_start(s: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(at) = s[from..].find("10.") {
        let i = from + at;
        let rest = &s[i + 3..];
        let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if (4..=9).contains(&digits) && rest.as_bytes().get(digits) == Some(&b'/') {
            return Some(&s[i..]);
        }
        from = i + 3;
    }
    None
}

fn valid_doi(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("10.") else { return false };
    let Some((prefix, suffix)) = rest.split_once('/') else { return false };
    (4..=9).contains(&prefix.len())
        && prefix.bytes().all(|b| b.is_ascii_digit())
        && !suffix.is_empty()
        && !suffix.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>'))
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &s[prefix.len()..])
}

/// The scheme (lower case) and the rest of an `http://` or `https://` address.
fn split_scheme(u: &str) -> Option<(&'static str, &str)> {
    let b = u.as_bytes();
    if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        Some(("https", &u[8..]))
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        Some(("http", &u[7..]))
    } else {
        None
    }
}

/// A clean arXiv identifier (old `hep-th/9901001` or new `1706.03762` form),
/// with an optional `vN` suffix. Accepts a bare id, `arXiv:` and arxiv.org
/// addresses.
fn clean_arxiv(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some(rest) = strip_prefix_ci(s, "arxiv:") {
        s = rest.trim();
    }
    if let Some(pos) = s.find("arxiv.org/") {
        s = &s[pos + "arxiv.org/".len()..];
        for kind in ["abs/", "pdf/", "html/"] {
            if let Some(rest) = s.strip_prefix(kind) {
                s = rest;
                break;
            }
        }
    }
    s = s.trim_end_matches('/');
    if s.get(s.len().saturating_sub(4)..).is_some_and(|t| t.eq_ignore_ascii_case(".pdf")) {
        s = &s[..s.len() - 4];
    }
    is_arxiv_id(s).then(|| s.to_string())
}

fn arxiv_base(id: &str) -> &str {
    match id.rfind('v') {
        Some(i) if i > 0 && id[i + 1..].bytes().all(|b| b.is_ascii_digit()) && !id[i + 1..].is_empty() => &id[..i],
        _ => id,
    }
}

fn has_arxiv_version(id: &str) -> bool {
    arxiv_base(id).len() < id.len()
}

fn is_arxiv_id(s: &str) -> bool {
    let base = arxiv_base(s);
    if let Some((left, right)) = base.split_once('/') {
        if right.contains('/') || right.len() != 7 || !right.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        // Old archive (maybe with subject class): letters, digits and hyphens, one dot.
        !left.is_empty()
            && left.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    } else {
        let Some((yy, n)) = base.split_once('.') else { return false };
        yy.len() == 4
            && yy.bytes().all(|b| b.is_ascii_digit())
            && (n.len() == 4 || n.len() == 5)
            && n.bytes().all(|b| b.is_ascii_digit())
    }
}

/// A resolved candidate address: `http(s)`, at most 2,000 characters, and no
/// credentials in the authority.
fn candidate_ok(u: &str) -> bool {
    if !web_url(u) {
        return false;
    }
    let rest = u.split_once("://").map(|(_, r)| r).unwrap_or(u);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@') && !authority.contains('\\')
}

/// The last request times and consecutive failures per host.
pub(crate) struct Limiter {
    interval: Duration,
    hosts: HashMap<String, HostState>,
}

#[derive(Default)]
struct HostState {
    last: Option<Instant>,
    fails: u32,
}

impl Limiter {
    pub(crate) fn new(interval: Duration) -> Self {
        Self { interval, hosts: HashMap::new() }
    }

    /// No spacing between requests (tests).
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self::new(Duration::ZERO)
    }

    fn host(url: &str) -> String {
        let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        authority.to_ascii_lowercase()
    }

    /// Wait for the host's interval. False when the host has failed too many
    /// times in a row in this round: the request is skipped.
    pub(crate) fn before(&mut self, url: &str) -> bool {
        let h = self.hosts.entry(Self::host(url)).or_default();
        if h.fails >= MAX_HOST_FAILURES {
            return false;
        }
        if let Some(last) = h.last {
            let wait = self.interval.saturating_sub(last.elapsed());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
        h.last = Some(Instant::now());
        true
    }

    /// Note whether one request (or candidate) of this host succeeded.
    pub(crate) fn note(&mut self, url: &str, ok: bool) {
        let h = self.hosts.entry(Self::host(url)).or_default();
        if ok {
            h.fails = 0;
        } else {
            h.fails = h.fails.saturating_add(1);
        }
    }
}

thread_local! {
    static ROUND: RefCell<Option<Limiter>> = RefCell::new(None);
}

/// A background fill round: one limiter shared by every fetch of the round,
/// fresh each time.
pub(crate) struct Round;

impl Round {
    pub(crate) fn begin() -> Self {
        ROUND.with(|cell| *cell.borrow_mut() = Some(Limiter::new(HOST_INTERVAL)));
        Round
    }
}

impl Drop for Round {
    fn drop(&mut self) {
        ROUND.with(|cell| *cell.borrow_mut() = None);
    }
}

/// Run `f` with the current fill round's limiter, or a fresh one.
pub(crate) fn with_round<R>(f: impl FnOnce(&mut Limiter) -> R) -> R {
    ROUND.with(|cell| {
        let mut slot = cell.borrow_mut();
        let mut own;
        let limiter = match slot.as_mut() {
            Some(l) => l,
            None => {
                own = Limiter::new(HOST_INTERVAL);
                &mut own
            }
        };
        f(limiter)
    })
}

/// What the paper path decided for the first answer.
pub(crate) enum Outcome {
    /// A paper.
    Page(Page),
    /// Not a paper: the ordinary page path takes this same answer.
    Other(Got),
}

enum Kind {
    Arxiv(String),
    Doi(String),
    Pmc(String),
    None,
}

fn parse_kind(id: &str) -> Kind {
    if let Some(v) = id.strip_prefix("arxiv:") {
        Kind::Arxiv(v.to_string())
    } else if let Some(v) = id.strip_prefix("doi:") {
        Kind::Doi(v.to_string())
    } else if let Some(v) = id.strip_prefix("pmc:") {
        Kind::Pmc(v.to_string())
    } else {
        Kind::None
    }
}

/// The paper path (§4.1): given the answer of the inserted address, decide
/// whether this is a paper, find its PDF and metadata.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve(
    agent: &ureq::Agent,
    input_url: &str,
    link: Option<PaperLink>,
    target: &str,
    first: Result<Got, Failed>,
    limiter: &mut Limiter,
    endpoints: &Endpoints,
    deadline: Instant,
    gate: Option<&PdfGate<'_>>,
) -> Result<Outcome, String> {
    let link = link.unwrap_or_else(|| PaperLink { page: input_url.to_string(), ..Default::default() });
    let known = !link.id.is_empty();
    let mut got = match first {
        Ok(g) => Some(g),
        Err(f) => {
            // A known paper (DOI, arXiv, PMC) is still a paper when its page
            // refuses or blocks us: the metadata can come from the identifier.
            if known && f.status.is_some() {
                None
            } else {
                return Err(f.message);
            }
        }
    };
    let mut pdf_hit: Option<(Vec<u8>, String, String)> = None;
    let mut html: Option<(String, String)> = None;
    let mut info_url = link.page.clone();
    let mut tried: HashSet<String> = HashSet::new();
    tried.insert(url_key(target));

    if let Some(g) = got.as_mut() {
        if fetch::is_pdf(&g.content_type, &g.body) {
            let name = fetch::pdf_file_name(&g.content_disposition, target);
            let bytes = std::mem::take(&mut g.body);
            let address = if web_url(&g.final_url) { g.final_url.clone() } else { target.to_string() };
            pdf_hit = Some((bytes, name, address));
        } else if g.content_type.contains("html") {
            let text = String::from_utf8_lossy(&g.body).into_owned();
            let base = g.final_url.clone();
            info_url = base.clone();
            html = Some((text, base));
        } else if !known {
            return Ok(Outcome::Other(got.unwrap()));
        }
    }

    let page_meta = html.as_ref().map(|(text, base)| parse_page(text, base));
    let is_paper_page = page_meta.as_ref().is_some_and(|m| m.is_paper);
    if !known && pdf_hit.is_none() && !is_paper_page {
        return Ok(Outcome::Other(got.unwrap()));
    }
    let mut page_meta = page_meta;

    let (kind, link) = match parse_kind(&link.id) {
        Kind::Doi(doi) if doi.starts_with("10.48550/arxiv.") => {
            let id = clean_arxiv(&doi["10.48550/arxiv.".len()..])
                .unwrap_or_else(|| doi["10.48550/arxiv.".len()..].to_string());
            let link = PaperLink {
                id: format!("arxiv:{id}"),
                page: format!("https://arxiv.org/abs/{id}"),
                pdf: vec![format!("https://arxiv.org/pdf/{id}")],
            };
            (Kind::Arxiv(id), link)
        }
        other => (other, link),
    };

    // arXiv uses the abs page metadata first (§4.4).
    if let Kind::Arxiv(_) = &kind {
        let first_is_abs = html.as_ref().is_some_and(|(_, base)| is_arxiv_abs_url(base));
        if !first_is_abs {
            let abs_url = link.page.clone();
            if let Some((text, base)) = fetch_meta_page(agent, &abs_url, limiter, deadline) {
                let meta = parse_page(&text, &base);
                if meta.is_paper || !meta.cite.title.is_empty() {
                    info_url = base;
                    page_meta = Some(meta);
                }
            }
        }
    }

    let page_cite = page_meta.as_ref().map(|m| m.cite.clone()).unwrap_or_default();
    let mut cite;
    let mut src = "";

    match &kind {
        Kind::Arxiv(arxiv_id) => {
            cite = page_cite.clone();
            if !cite.doi.is_empty() && !cite.doi.starts_with("10.48550/arxiv.") {
                if let Some(csl) = fetch_csl(agent, &cite.doi, limiter, deadline, endpoints) {
                    fill_missing(&mut cite, &csl);
                }
            }
            let asked = clean_arxiv(arxiv_id).unwrap_or_else(|| arxiv_id.clone());
            if has_arxiv_version(&asked) {
                cite.arxiv = asked;
            } else if cite.arxiv.is_empty() {
                cite.arxiv = asked;
            }
            src = "arxiv";
        }
        Kind::Doi(doi) => {
            match fetch_csl(agent, doi, limiter, deadline, endpoints) {
                Some(csl) => {
                    cite = csl;
                    fill_missing(&mut cite, &page_cite);
                    src = "doi";
                }
                None => {
                    cite = page_cite.clone();
                    if any_meta(&cite) {
                        src = "page";
                    }
                }
            }
            if cite.doi.is_empty() {
                cite.doi = doi.clone();
            }
            if src.is_empty() {
                src = "doi";
            }
        }
        Kind::Pmc(pmcid) => {
            let doi = page_cite.doi.clone();
            let csl = if doi.is_empty() { None } else { fetch_csl(agent, &doi, limiter, deadline, endpoints) };
            match csl {
                Some(csl) => {
                    cite = csl;
                    fill_missing(&mut cite, &page_cite);
                    src = "doi";
                }
                None => {
                    cite = page_cite.clone();
                    if any_meta(&cite) {
                        src = "page";
                    }
                }
            }
            cite.pmcid = pmcid.clone();
        }
        Kind::None => {
            let doi = page_cite.doi.clone();
            let csl = if doi.is_empty() { None } else { fetch_csl(agent, &doi, limiter, deadline, endpoints) };
            match csl {
                Some(csl) => {
                    cite = csl;
                    fill_missing(&mut cite, &page_cite);
                    src = "doi";
                }
                None => {
                    cite = page_cite.clone();
                    if any_meta(&cite) {
                        src = "page";
                    }
                }
            }
            if cite.doi.is_empty() && !doi.is_empty() {
                cite.doi = doi;
            }
        }
    }

    let arxiv_before_pdf = cite.arxiv.clone();
    cite.tidy();
    let page_url = if web_url(&info_url) { info_url.clone() } else { link.page.clone() };
    let stop_pdf = gate.is_some_and(|g| g(&cite));

    // The PDF candidate chain: the page's citation_pdf_url and alternate links,
    // then the address rules. The inserted address was already tried above.
    let mut pdf_result: Option<(Vec<u8>, String)> = None;
    let mut pdf_url = String::new();
    if let Some((bytes, name, address)) = pdf_hit {
        pdf_result = Some((bytes, name));
        pdf_url = address;
    }
    if pdf_result.is_none() && !stop_pdf && Instant::now() < deadline {
        let mut candidates: Vec<String> = Vec::new();
        if let Some(m) = &page_meta {
            for u in &m.pdf_urls {
                push_candidate(&mut candidates, u.clone());
            }
        }
        for u in &link.pdf {
            push_candidate(&mut candidates, u.clone());
        }
        let mut attempts = 0;
        let mut next = 0;
        let mut asked_openalex = false;
        while attempts < MAX_CANDIDATES && Instant::now() < deadline {
            if next >= candidates.len() {
                // The open copy is tried last, after the page and address
                // rules; a failure there is quietly skipped.
                if asked_openalex || !endpoints.open_copy {
                    break;
                }
                asked_openalex = true;
                let Some(doi) = tidy_doi(&cite.doi) else { break };
                for u in fetch_openalex(agent, &doi, limiter, deadline, endpoints) {
                    push_candidate(&mut candidates, u);
                }
                if next >= candidates.len() {
                    break;
                }
            }
            let candidate = tidy_url(&candidates[next]);
            next += 1;
            if !candidate_ok(&candidate) {
                continue;
            }
            let variants = scheme_variants(&candidate);
            if variants.iter().all(|v| tried.contains(&url_key(v))) {
                continue;
            }
            attempts += 1;
            let mut hit: Option<(Vec<u8>, String, String)> = None;
            for variant in variants {
                if Instant::now() >= deadline {
                    break;
                }
                if !tried.insert(url_key(&variant)) {
                    continue;
                }
                let referer = referer_of(&info_url);
                let r = fetch::get_in(agent, &variant, referer, None, None, limiter);
                if let Ok(g) = r {
                    if fetch::is_pdf(&g.content_type, &g.body) {
                        let name = fetch::pdf_file_name(&g.content_disposition, &variant);
                        let address = if web_url(&g.final_url) { g.final_url } else { variant.clone() };
                        hit = Some((g.body, name, address));
                        break;
                    }
                }
            }
            limiter.note(&candidate, hit.is_some());
            if let Some((bytes, name, address)) = hit {
                pdf_result = Some((bytes, name));
                pdf_url = address;
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
        }
    }

    if !pdf_url.is_empty() {
        cite.pdf = pdf_url.clone();
    }
    if let Kind::Arxiv(asked_raw) = &kind {
        let asked = clean_arxiv(asked_raw).unwrap_or_else(|| asked_raw.clone());
        if has_arxiv_version(&asked) {
            cite.arxiv = asked;
        } else {
            // Without a version in the address, the actual one comes from the
            // PDF's redirect address or file name, else from the abs page.
            let from_pdf = if pdf_result.is_some() {
                let from_address = paper_link(&pdf_url).and_then(|l| l.id.strip_prefix("arxiv:").map(str::to_string));
                let from_name = pdf_result.as_ref().and_then(|(_, name)| clean_arxiv(name));
                [from_address, from_name]
                    .into_iter()
                    .flatten()
                    .find(|id| arxiv_base(id) == asked && has_arxiv_version(id))
            } else {
                None
            };
            let from_page = (arxiv_base(&arxiv_before_pdf) == asked && has_arxiv_version(&arxiv_before_pdf))
                .then_some(arxiv_before_pdf.clone());
            cite.arxiv = from_pdf.or(from_page).unwrap_or(asked);
        }
    }
    if !src.is_empty() {
        cite.src = src.to_string();
    }
    cite.tidy();
    Ok(Outcome::Page(Page::Paper { pdf: pdf_result, cite, page_url }))
}

fn referer_of(info_url: &str) -> Option<&str> {
    (web_url(info_url) && info_url.is_ascii() && !info_url.chars().any(|c| c.is_control())).then_some(info_url)
}

fn scheme_variants(u: &str) -> Vec<String> {
    if let Some(rest) = strip_prefix_ci(u, "http://") {
        vec![format!("https://{rest}"), u.to_string()]
    } else {
        vec![u.to_string()]
    }
}

/// The address without its query string or fragment, with a lower-case host,
/// for remembering what was already tried.
fn url_key(url: &str) -> String {
    let u = tidy_url(url);
    let (scheme, rest) = match split_scheme(&u) {
        Some((s, r)) => (s, r),
        None => ("", u.as_str()),
    };
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.to_ascii_lowercase();
    let path = path.trim_end_matches('/');
    if scheme.is_empty() {
        format!("{host}/{path}")
    } else if path.is_empty() {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}/{path}")
    }
}

fn is_arxiv_abs_url(url: &str) -> bool {
    let Some((_, rest)) = split_scheme(url) else { return false };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..authority_end].to_ascii_lowercase();
    if !matches!(host.as_str(), "arxiv.org" | "www.arxiv.org" | "export.arxiv.org") {
        return false;
    }
    rest[authority_end..].strip_prefix('/').unwrap_or("").starts_with("abs/")
}

fn fetch_meta_page(agent: &ureq::Agent, url: &str, limiter: &mut Limiter, deadline: Instant) -> Option<(String, String)> {
    if Instant::now() >= deadline {
        return None;
    }
    let r = fetch::get_in(agent, url, None, None, None, limiter);
    let page = match r {
        Ok(g) if g.content_type.contains("html") => Some((String::from_utf8_lossy(&g.body).into_owned(), g.final_url)),
        _ => None,
    };
    limiter.note(url, page.is_some());
    page
}

fn fetch_csl(
    agent: &ureq::Agent,
    doi: &str,
    limiter: &mut Limiter,
    deadline: Instant,
    endpoints: &Endpoints,
) -> Option<Cite> {
    if Instant::now() >= deadline {
        return None;
    }
    let url = format!("{}{}", endpoints.doi, doi);
    let r = fetch::get_in(agent, &url, None, Some(CSL_ACCEPT), Some(CSL_LIMIT), limiter);
    let cite = match r {
        Ok(g) => serde_json::from_slice::<serde_json::Value>(&g.body).ok().and_then(|v| cite_from_csl(&v)),
        Err(_) => None,
    };
    limiter.note(&url, cite.is_some());
    cite
}

fn push_candidate(candidates: &mut Vec<String>, url: String) {
    if !candidates.contains(&url) {
        candidates.push(url);
    }
}

/// OpenAlex's open-copy PDF addresses for `doi`, in order: the best open
/// location's `pdf_url`, then each location's `pdf_url`. Only the DOI is sent.
/// Any failure (an HTTP error, a body over the size limit, a changed format)
/// gives nothing; the caller skips it.
fn fetch_openalex(
    agent: &ureq::Agent,
    doi: &str,
    limiter: &mut Limiter,
    deadline: Instant,
    endpoints: &Endpoints,
) -> Vec<String> {
    if Instant::now() >= deadline {
        return Vec::new();
    }
    let url = format!("{}works/doi:{doi}?select=best_oa_location,locations", endpoints.openalex);
    let r = fetch::get_in(agent, &url, None, None, Some(OPENALEX_LIMIT), limiter);
    let (urls, ok) = match r {
        Ok(g) => match serde_json::from_slice::<serde_json::Value>(&g.body) {
            Ok(v) => (openalex_pdf_urls(&v), true),
            Err(_) => (Vec::new(), false),
        },
        Err(_) => (Vec::new(), false),
    };
    limiter.note(&url, ok);
    urls
}

fn openalex_pdf_urls(v: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    push_pdf_url(&mut out, v.get("best_oa_location").and_then(|l| l.get("pdf_url")));
    if let Some(locations) = v.get("locations").and_then(|l| l.as_array()) {
        for location in locations {
            push_pdf_url(&mut out, location.get("pdf_url"));
        }
    }
    out
}

fn push_pdf_url(out: &mut Vec<String>, raw: Option<&serde_json::Value>) {
    let Some(u) = raw.and_then(|x| x.as_str()).map(str::trim).filter(|u| !u.is_empty()) else { return };
    if !out.iter().any(|x| x == u) {
        out.push(u.to_string());
    }
}

fn fill_missing(dst: &mut Cite, src: &Cite) {
    if dst.r#type.is_empty() {
        dst.r#type = src.r#type.clone();
    }
    if dst.title.is_empty() {
        dst.title = src.title.clone();
    }
    if dst.author.is_empty() && !src.author.is_empty() {
        dst.author = src.author.clone();
        dst.more = src.more;
    }
    if dst.issued.is_empty() {
        dst.issued = src.issued.clone();
    }
    if dst.container.is_empty() {
        dst.container = src.container.clone();
    }
    if dst.volume.is_empty() {
        dst.volume = src.volume.clone();
    }
    if dst.issue.is_empty() {
        dst.issue = src.issue.clone();
    }
    if dst.page.is_empty() {
        dst.page = src.page.clone();
    }
    if dst.publisher.is_empty() {
        dst.publisher = src.publisher.clone();
    }
    if dst.doi.is_empty() {
        dst.doi = src.doi.clone();
    }
    if dst.arxiv.is_empty() {
        dst.arxiv = src.arxiv.clone();
    }
    if dst.pmcid.is_empty() {
        dst.pmcid = src.pmcid.clone();
    }
    if dst.r#abstract.is_empty() {
        dst.r#abstract = src.r#abstract.clone();
    }
    if dst.pdf.is_empty() {
        dst.pdf = src.pdf.clone();
    }
}

fn any_meta(c: &Cite) -> bool {
    !c.title.is_empty()
        || !c.author.is_empty()
        || !c.issued.is_empty()
        || !c.container.is_empty()
        || !c.volume.is_empty()
        || !c.issue.is_empty()
        || !c.page.is_empty()
        || !c.publisher.is_empty()
        || !c.doi.is_empty()
        || !c.arxiv.is_empty()
        || !c.pmcid.is_empty()
        || !c.r#abstract.is_empty()
}

// ---------------------------------------------------------------- page metadata

struct PageMeta {
    cite: Cite,
    /// `citation_title` and one of `citation_pdf_url`, a DOI or an arXiv number.
    is_paper: bool,
    pdf_urls: Vec<String>,
}

fn all_meta<'a>(metas: &'a [(String, String)], key: &str) -> Vec<&'a str> {
    metas.iter().filter(|(k, _)| k == key).map(|(_, v)| v.trim()).filter(|v| !v.is_empty()).collect()
}

fn parse_page(html: &str, base: &str) -> PageMeta {
    let tags = fetch::metas(html);
    let one = |keys: &[&str]| fetch::meta(&tags, keys).map(String::from);
    let journal = fetch::meta(&tags, &["citation_journal_title"]).map(String::from);
    let conference = fetch::meta(&tags, &["citation_conference_title"]).map(String::from);
    let inbook = fetch::meta(&tags, &["citation_inbook_title"]).map(String::from);
    let (kind, container) = if let Some(j) = journal.as_deref() {
        ("article-journal", j)
    } else if let Some(c) = conference.as_deref() {
        ("paper-conference", c)
    } else if let Some(i) = inbook.as_deref() {
        ("chapter", i)
    } else {
        ("", "")
    };
    let title = fetch::meta(&tags, &["citation_title"])
        .or_else(|| fetch::meta(&tags, &["dc.title"]))
        .unwrap_or("");
    let mut author_names = all_meta(&tags, "citation_author");
    if author_names.is_empty() {
        author_names = all_meta(&tags, "dc.creator");
    }
    let author: Vec<Name> = author_names.into_iter().map(parse_name).collect();
    let issued = parse_date(
        fetch::meta(&tags, &["citation_publication_date", "citation_date", "citation_online_date", "dc.date"]).unwrap_or(""),
    );
    let first = fetch::meta(&tags, &["citation_firstpage"]);
    let last = fetch::meta(&tags, &["citation_lastpage"]);
    let page = match (first, last) {
        (Some(f), Some(l)) if !l.is_empty() && l != f => format!("{f}-{l}"),
        (Some(f), _) => f.to_string(),
        (None, Some(l)) => l.to_string(),
        _ => String::new(),
    };

    let mut doi = fetch::meta(&tags, &["citation_doi"])
        .and_then(tidy_doi)
        .or_else(|| fetch::meta(&tags, &["prism.doi"]).and_then(tidy_doi));
    let mut arxiv = fetch::meta(&tags, &["citation_arxiv_id"]).and_then(clean_arxiv);
    if doi.is_none() || arxiv.is_none() {
        for id in all_meta(&tags, "dc.identifier") {
            if doi.is_none() {
                if let Some(d) = tidy_doi(id) {
                    doi = Some(d);
                    continue;
                }
            }
            if arxiv.is_none() {
                if let Some(a) = clean_arxiv(id) {
                    arxiv = Some(a);
                }
            }
        }
    }

    let alternates = pdf_link_hrefs(html);
    let mut pdf_urls: Vec<String> = Vec::new();
    let mut push_pdf = |raw: &str| {
        let norm = tidy_url(raw.trim());
        let abs = tidy_url(&fetch::absolute(&norm, base));
        if candidate_ok(&abs) && !pdf_urls.contains(&abs) {
            pdf_urls.push(abs);
        }
    };
    for v in all_meta(&tags, "citation_pdf_url") {
        push_pdf(v);
    }
    for href in &alternates {
        push_pdf(href);
    }

    let has_title = fetch::meta(&tags, &["citation_title"]).is_some();
    let has_pdf = fetch::meta(&tags, &["citation_pdf_url"]).is_some() || !alternates.is_empty();
    let is_paper = has_title && (has_pdf || doi.is_some() || arxiv.is_some());

    let cite = Cite {
        r#type: kind.to_string(),
        title: title.to_string(),
        author,
        issued,
        container: container.to_string(),
        volume: one(&["citation_volume"]).unwrap_or_default(),
        issue: one(&["citation_issue"]).unwrap_or_default(),
        page,
        publisher: one(&["citation_publisher"]).unwrap_or_default(),
        doi: doi.unwrap_or_default(),
        arxiv: arxiv.unwrap_or_default(),
        r#abstract: one(&["citation_abstract"]).unwrap_or_default(),
        ..Default::default()
    };
    PageMeta { cite, is_paper, pdf_urls }
}

fn parse_name(raw: &str) -> Name {
    let s = raw.trim();
    if let Some((family, given)) = s.split_once(',') {
        return Name { family: family.trim().to_string(), given: given.trim().to_string(), literal: String::new() };
    }
    let parts: Vec<&str> = s.split_whitespace().collect();
    match parts.as_slice() {
        [] => Name::default(),
        [only] => Name { literal: (*only).to_string(), ..Default::default() },
        [.., family] => Name {
            family: (*family).to_string(),
            given: parts[..parts.len() - 1].join(" "),
            literal: String::new(),
        },
    }
}

/// A date as `YYYY`, `YYYY-MM` or `YYYY-MM-DD` from forms like `2017/06/12`,
/// `2017-6`, `2017` or `June 12, 2017`.
fn parse_date(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    let nums: Vec<&str> = raw.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).collect();
    let fmt = |y: u32, m: Option<u32>, d: Option<u32>| -> String {
        match (m, d) {
            (Some(m), Some(d)) if (1..=12).contains(&m) && (1..=31).contains(&d) => format!("{y:04}-{m:02}-{d:02}"),
            (Some(m), _) if (1..=12).contains(&m) => format!("{y:04}-{m:02}"),
            _ => format!("{y:04}"),
        }
    };
    if let Some(first) = nums.first() {
        if first.len() == 4 {
            if let Ok(y) = first.parse::<u32>() {
                let m = nums.get(1).filter(|s| s.len() <= 2).and_then(|s| s.parse::<u32>().ok());
                let d = nums.get(2).filter(|s| s.len() <= 2).and_then(|s| s.parse::<u32>().ok());
                return fmt(y, m, d);
            }
        }
    }
    if let Some(y) = nums.iter().find(|s| s.len() == 4).and_then(|s| s.parse::<u32>().ok()) {
        return format!("{y:04}");
    }
    String::new()
}

/// `href` values of `<link rel="alternate" type="application/pdf" ...>` tags.
fn pdf_link_hrefs(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let b = html.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<link") {
        let start = from + at + 5;
        from = start;
        if start >= b.len() || !(b[start].is_ascii_whitespace() || b[start] == b'/') {
            continue;
        }
        let Some(rel_end) = lower[start..].find('>') else { break };
        let end = start + rel_end;
        let attrs = parse_attrs(&html[start..end]);
        from = end + 1;
        let get = |name: &str| attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let rel_ok = get("rel").is_some_and(|r| r.split_whitespace().any(|t| t.eq_ignore_ascii_case("alternate")));
        let type_ok = get("type").is_some_and(|t| {
            t.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/pdf")
        });
        if rel_ok && type_ok {
            if let Some(href) = get("href").map(str::trim).filter(|h| !h.is_empty()) {
                out.push(href.to_string());
            }
        }
    }
    out
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'>' && b[i] != b'/' {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let name = s[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            let value = if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vstart = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                let v = &s[vstart..i];
                if i < b.len() {
                    i += 1;
                }
                v
            } else {
                let vstart = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                &s[vstart..i]
            };
            out.push((name, fetch::unescape(value)));
        } else {
            out.push((name, String::new()));
        }
    }
    out
}

// ---------------------------------------------------------------- CSL-JSON

fn cite_from_csl(v: &serde_json::Value) -> Option<Cite> {
    let obj = v.as_object()?;
    let mut c = Cite {
        r#type: obj.get("type").and_then(|x| x.as_str()).map(csl_type).unwrap_or("").to_string(),
        title: text_field(obj.get("title")),
        issued: ["issued", "published-print", "published-online", "published"]
            .iter()
            .find_map(|k| obj.get(*k).and_then(csl_date))
            .unwrap_or_default(),
        container: text_field(obj.get("container-title")),
        volume: scalar(obj.get("volume")),
        issue: scalar(obj.get("issue")),
        page: scalar(obj.get("page")),
        publisher: text_field(obj.get("publisher")),
        doi: obj
            .get("DOI")
            .or_else(|| obj.get("doi"))
            .and_then(|x| x.as_str())
            .and_then(tidy_doi)
            .unwrap_or_default(),
        r#abstract: obj.get("abstract").and_then(|x| x.as_str()).map(strip_tags).unwrap_or_default(),
        ..Default::default()
    };
    if c.container.is_empty() {
        c.container = text_field(obj.get("collection-title"));
    }
    if let Some(authors) = obj.get("author").and_then(|x| x.as_array()) {
        for a in authors {
            let Some(a) = a.as_object() else { continue };
            let literal = a.get("literal").and_then(|x| x.as_str()).unwrap_or("");
            let family = a.get("family").and_then(|x| x.as_str()).unwrap_or("");
            let given = a.get("given").and_then(|x| x.as_str()).unwrap_or("");
            let name = if !literal.is_empty() {
                Name { literal: literal.to_string(), ..Default::default() }
            } else if !family.is_empty() || !given.is_empty() {
                Name { family: family.to_string(), given: given.to_string(), literal: String::new() }
            } else if let Some(n) = a.get("name").and_then(|x| x.as_str()).filter(|n| !n.is_empty()) {
                Name { literal: n.to_string(), ..Default::default() }
            } else {
                continue;
            };
            c.author.push(name);
        }
    }
    Some(c)
}

fn csl_type(t: &str) -> &'static str {
    match t.to_ascii_lowercase().as_str() {
        "journal-article" | "article-journal" => "article-journal",
        "proceedings-article" | "paper-conference" => "paper-conference",
        "book-chapter" | "chapter" => "chapter",
        "book" | "monograph" => "book",
        "report" | "report-series" => "report",
        "thesis" | "dissertation" => "thesis",
        _ => "article",
    }
}

fn text_field(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::String(s)) => s.trim().to_string(),
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .find_map(|x| x.as_str().filter(|s| !s.trim().is_empty()))
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn scalar(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::String(s)) => s.trim().to_string(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .find_map(|x| match x {
                serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn csl_date(v: &serde_json::Value) -> Option<String> {
    if let Some(parts) = v.get("date-parts").and_then(|d| d.as_array()).and_then(|a| a.first()).and_then(|p| p.as_array()) {
        let num = |i: usize| -> Option<u32> {
            let x = parts.get(i)?;
            x.as_u64().map(|n| n as u32).or_else(|| x.as_str().and_then(|s| s.parse().ok()))
        };
        if let Some(y) = num(0) {
            let m = num(1).filter(|m| (1..=12).contains(m));
            let d = num(2).filter(|d| (1..=31).contains(d));
            return Some(match (m, d) {
                (Some(m), Some(d)) => format!("{y:04}-{m:02}-{d:02}"),
                (Some(m), None) => format!("{y:04}-{m:02}"),
                _ => format!("{y:04}"),
            });
        }
    }
    for key in ["raw", "literal"] {
        if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
            let d = parse_date(s);
            if !d.is_empty() {
                return Some(d);
            }
        }
    }
    None
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    fetch::unescape(out.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// The address table in `src/paper_links.json`.
    #[test]
    fn shared_address_table() {
        let table: Value = serde_json::from_str(include_str!("paper_links.json")).unwrap();
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() >= 40, "{} cases", cases.len());
        for c in cases {
            let mut url = c["url"].as_str().unwrap().to_string();
            if let Some(n) = c["pad_to"].as_u64() {
                let have = url.chars().count();
                assert!(have < n as usize, "pad_to smaller than the url");
                url.extend(std::iter::repeat_n('a', n as usize - have));
            }
            let name = c["url"].as_str().unwrap();
            assert_eq!(
                serde_json::to_value(paper_link(&url)).unwrap(),
                c["link"],
                "paper_link({name:?}) {}",
                c["pad_to"]
            );
        }
    }

    #[test]
    fn doi_is_lower_case_and_trimmed() {
        for (raw, want) in [
            ("10.18653/V1/N19-1423", "10.18653/v1/n19-1423"),
            ("10.1145/3292500.3330701.", "10.1145/3292500.3330701"),
            ("10.1145/3292500.3330701,", "10.1145/3292500.3330701"),
            ("10.1145/3292500.3330701)", "10.1145/3292500.3330701"),
            ("10.1000/xyz.pdf", "10.1000/xyz"),
            ("10.1000/xyz/full", "10.1000/xyz"),
            ("10.1000/xyz/abstract", "10.1000/xyz"),
            ("doi:10.1000/ABC", "10.1000/abc"),
            ("https://doi.org/10.1000/AbC", "10.1000/abc"),
            ("10.1234/abc", "10.1234/abc"),
            ("10.12/abc", ""),
            ("10.1234/", ""),
            ("not a doi", ""),
        ] {
            assert_eq!(tidy_doi(raw).unwrap_or_default(), want, "{raw:?}");
        }
    }

    #[test]
    fn arxiv_ids_and_versions() {
        for id in ["1706.03762", "1706.03762v7", "hep-th/9901001", "hep-th/9901001v2", "math.GT/0309136", "2301.12345"] {
            assert!(is_arxiv_id(id), "{id}");
            assert!(clean_arxiv(id).is_some(), "{id}");
        }
        for id in ["1706.0376x", "1706.03762x", "1706.03762v", "hep-th/990100", "math.GT/0309136/1", ""] {
            assert!(!is_arxiv_id(id), "{id}");
        }
        assert_eq!(clean_arxiv("arXiv:1706.03762v7"), Some("1706.03762v7".into()));
        assert_eq!(clean_arxiv("https://arxiv.org/abs/hep-th/9901001v2"), Some("hep-th/9901001v2".into()));
        assert_eq!(arxiv_base("1706.03762v7"), "1706.03762");
        assert_eq!(arxiv_base("1706.03762"), "1706.03762");
        assert!(has_arxiv_version("1706.03762v7"));
        assert!(!has_arxiv_version("1706.03762"));
    }

    #[test]
    fn metadata_tags_become_a_cite() {
        let html = r#"<html><head>
            <meta name="citation_title" content="Attention Is All You Need">
            <meta name="citation_author" content="Vaswani, Ashish">
            <meta name="citation_author" content="Shazeer, Noam">
            <meta name="citation_author" content="OpenAI">
            <meta name="citation_date" content="2017/06/12">
            <meta name="citation_conference_title" content="NeurIPS">
            <meta name="citation_volume" content="30">
            <meta name="citation_firstpage" content="5998">
            <meta name="citation_lastpage" content="6008">
            <meta name="citation_publisher" content="Curran">
            <meta name="citation_doi" content="10.5555/3295222.3295349">
            <meta name="citation_arxiv_id" content="1706.03762v7">
            <meta name="citation_abstract" content="The dominant &amp; sequence model.">
            <meta name="citation_pdf_url" content="/pdf/1706.03762">
            <link rel="alternate" type="application/pdf" href="https://mirror.example/paper.pdf">
        </head></html>"#;
        let m = parse_page(html, "https://example.org/abs/1706.03762");
        assert!(m.is_paper);
        assert_eq!(m.cite.r#type, "paper-conference");
        assert_eq!(m.cite.title, "Attention Is All You Need");
        assert_eq!(
            m.cite.author,
            vec![
                Name { family: "Vaswani".into(), given: "Ashish".into(), literal: String::new() },
                Name { family: "Shazeer".into(), given: "Noam".into(), literal: String::new() },
                Name { literal: "OpenAI".into(), ..Default::default() },
            ]
        );
        assert_eq!(m.cite.issued, "2017-06-12");
        assert_eq!(m.cite.container, "NeurIPS");
        assert_eq!(m.cite.volume, "30");
        assert_eq!(m.cite.page, "5998-6008");
        assert_eq!(m.cite.publisher, "Curran");
        assert_eq!(m.cite.doi, "10.5555/3295222.3295349");
        assert_eq!(m.cite.arxiv, "1706.03762v7");
        assert_eq!(m.cite.r#abstract, "The dominant & sequence model.");
        assert_eq!(m.pdf_urls, ["https://example.org/pdf/1706.03762", "https://mirror.example/paper.pdf"]);
    }

    #[test]
    fn dublin_core_and_prism_fall_back() {
        let html = r#"<html><head>
            <meta name="citation_title" content="A Paper">
            <meta name="dc.creator" content="Kim, Mina">
            <meta name="dc.creator" content="Lee, Joon">
            <meta name="dc.date" content="2019/7">
            <meta name="dc.identifier" content="https://doi.org/10.1145/ABC">
            <meta name="prism.doi" content="10.1145/abc">
            <link rel="alternate" type="application/pdf" href="/p.pdf">
        </head></html>"#;
        let m = parse_page(html, "https://ex.org/a");
        assert!(m.is_paper);
        assert_eq!(m.cite.author.len(), 2);
        assert_eq!(m.cite.issued, "2019-07");
        assert_eq!(m.cite.doi, "10.1145/abc");
        assert_eq!(m.pdf_urls, ["https://ex.org/p.pdf"]);
    }

    #[test]
    fn a_page_without_the_paper_marks_is_not_a_paper() {
        for html in [
            r#"<meta name="citation_title" content="Only a title">"#,
            r#"<meta property="og:image" content="logo.png">"#,
            r#"<meta name="citation_pdf_url" content="https://ex.org/a.pdf">"#,
            r#"<meta name="citation_title" content="T"><meta name="citation_doi" content="not-a-doi">"#,
        ] {
            assert!(!parse_page(html, "https://ex.org/").is_paper, "{html}");
        }
    }

    #[test]
    fn csl_json_becomes_a_cite() {
        let body = r#"{
            "type": "journal-article",
            "title": "BERT: Pre-training of Deep Bidirectional Transformers",
            "author": [
                {"given": "Jacob", "family": "Devlin"},
                {"literal": "Google AI Language"}
            ],
            "issued": {"date-parts": [[2019, 6, 1]]},
            "container-title": ["NAACL-HLT"],
            "volume": "1",
            "page": "4171-4186",
            "publisher": "Association for Computational Linguistics",
            "DOI": "10.18653/V1/N19-1423",
            "abstract": "<jats:p>We introduce BERT.</jats:p>"
        }"#;
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let mut c = cite_from_csl(&v).unwrap();
        c.tidy();
        assert_eq!(c.r#type, "article-journal");
        assert_eq!(c.title, "BERT: Pre-training of Deep Bidirectional Transformers");
        assert_eq!(
            c.author,
            vec![
                Name { family: "Devlin".into(), given: "Jacob".into(), literal: String::new() },
                Name { literal: "Google AI Language".into(), ..Default::default() },
            ]
        );
        assert_eq!(c.issued, "2019-06-01");
        assert_eq!(c.container, "NAACL-HLT");
        assert_eq!(c.volume, "1");
        assert_eq!(c.page, "4171-4186");
        assert_eq!(c.publisher, "Association for Computational Linguistics");
        assert_eq!(c.doi, "10.18653/v1/n19-1423");
        assert_eq!(c.r#abstract, "We introduce BERT.");
    }

    #[test]
    fn dates_are_normalized() {
        for (raw, want) in [
            ("2017/06/12", "2017-06-12"),
            ("2017-6-2", "2017-06-02"),
            ("2017/06", "2017-06"),
            ("2017", "2017"),
            ("June 12, 2017", "2017"),
            ("", ""),
            ("no date", ""),
        ] {
            assert_eq!(parse_date(raw), want, "{raw:?}");
        }
    }

    #[test]
    fn candidates_must_be_plain_web_addresses() {
        assert!(candidate_ok("https://ex.org/a.pdf"));
        assert!(candidate_ok("http://ex.org/a.pdf?x=1"));
        assert!(!candidate_ok("javascript:alert(1)"));
        assert!(!candidate_ok("ftp://ex.org/a.pdf"));
        assert!(!candidate_ok("https://user@ex.org/a.pdf"));
        assert!(!candidate_ok(&format!("https://ex.org/{}", "a".repeat(2000))));
    }

    #[test]
    fn the_limiter_spaces_requests_and_skips_a_failing_host() {
        let mut l = Limiter::new(Duration::from_millis(40));
        assert!(l.before("https://ex.org/a"));
        l.note("https://ex.org/a", true);
        let t = Instant::now();
        assert!(l.before("https://ex.org/b"));
        assert!(t.elapsed() >= Duration::from_millis(30), "not spaced: {:?}", t.elapsed());
        l.note("https://ex.org/b", true);

        let mut l = Limiter::none();
        for i in 0..MAX_HOST_FAILURES {
            assert!(l.before("https://bad.example/"), "attempt {i}");
            l.note("https://bad.example/", false);
        }
        assert!(!l.before("https://bad.example/again"), "five failures should skip the host");
        assert!(l.before("https://other.example/"), "another host is not skipped");
        // A success clears the failure count.
        let mut l = Limiter::none();
        for _ in 0..MAX_HOST_FAILURES - 1 {
            l.note("https://flaky.example/", false);
        }
        assert!(l.before("https://flaky.example/"));
        l.note("https://flaky.example/", true);
        for _ in 0..MAX_HOST_FAILURES - 1 {
            l.note("https://flaky.example/", false);
        }
        assert!(l.before("https://flaky.example/"));
    }

    #[test]
    fn openalex_pdf_urls_keep_the_best_then_the_locations() {
        let v: serde_json::Value = serde_json::from_str(r#"{
            "best_oa_location": {"pdf_url": "https://a.example/p.pdf"},
            "locations": [
                {"pdf_url": "https://a.example/p.pdf"},
                {"pdf_url": null},
                {"landing_page_url": "https://b.example/"},
                {"pdf_url": "  "},
                {"pdf_url": "https://c.example/p.pdf"}
            ]
        }"#).unwrap();
        assert_eq!(openalex_pdf_urls(&v), ["https://a.example/p.pdf", "https://c.example/p.pdf"]);
        assert!(openalex_pdf_urls(&serde_json::json!({"results": []})).is_empty());
        assert!(openalex_pdf_urls(&serde_json::json!([1, 2])).is_empty());
    }

    #[test]
    fn tried_addresses_drop_the_query_and_normalize_the_host() {
        assert_eq!(url_key("https://Ex.Org/a/b?x=1#frag"), "https://ex.org/a/b");
        assert_eq!(url_key("https://ex.org/a/b/"), "https://ex.org/a/b");
        assert_eq!(url_key("http://ex.org/a?q"), "http://ex.org/a");
        assert_ne!(url_key("http://ex.org/a"), url_key("https://ex.org/a"));
    }
}
