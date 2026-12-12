//! The `gl://` protocol (on Windows the page sees it as `http://gl.localhost/`, on macOS as `gl://localhost/`).
//!
//! | request | answer |
//! |---|---|
//! | `GET /p/<id>` | the decrypted preview (JPEG/PNG), `Range` honoured |
//! | `GET /o/<id>` | the decrypted original, `Range` → 206 (at most `MAX_CHUNK` per answer) |
//! | `POST /ipc` | body: one v1 envelope; answer: the v1 answer (same as `invoke("gl")`). Only with `Origin:` [`APP_ORIGIN`], else 403 |
//! | `HEAD` | the headers of the GET, no body |
//!
//! An original that is still arriving: a range
//! inside its verified front is answered as usual (short when it reaches past
//! the front); one that starts past it is **held**: the request leaves its
//! worker and waits in a list (`MAX_PENDING`), and the pool asks again when
//! the download publishes a change (more verified bytes, a new generation, the
//! original placed). Previews keep flowing meanwhile.
//!
//! Every URL may carry `?c=<tag>`: `shell {op: "cancel", tags}` answers the
//! requests with those tags that are still queued or held at once (204,
//! nothing decrypted). WebView2 tells a custom-scheme handler nothing when the page
//! drops a request (an `<img>` scrolled away, a video seek), so the page says
//! it; requests of a destroyed webview are dropped the same way (`epoch`).
//!
//! The bytes of an original are the file's but for one thing: the type of an
//! MV-HEVC `lhvC` box reads `free`, or the player does not decode the video
//!
//! Bytes are decrypted in memory and copied into the answer; nothing is
//! written to disk. Answers carry `Cache-Control: no-store`, `nosniff` and a
//! sandboxing CSP (a navigated-to SVG or HTML original runs no script).
//! Memory: the dispatcher's opened originals (a segment each; legacy files
//! within `ORIGINAL_CACHE`) plus at most
//! `WORKERS` answers in flight, each ≤ `MAX_CHUNK` when ranged (a whole
//! original when an `<img>` asks without a range).

use crate::{lock, Shell};
use gleanash::control::{self, Which};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use gleanash_store::PartPub;
use tauri::http::{header, Method, Request, Response, StatusCode};

/// Threads answering protocol requests (decrypting previews is ~0.3 ms;
/// one original is decrypted at a time inside the dispatcher).
pub const WORKERS: usize = 4;

/// Where the page is served from: the protocol's CORS answer names it, `/ipc`
/// asks for it as the `Origin`, and the window navigates nowhere else.
/// WebView2 serves custom protocols as `http://<scheme>.localhost`, WKWebView as `<scheme>://localhost`.
#[cfg(windows)]
pub const APP_ORIGIN: &str = "http://tauri.localhost";
#[cfg(not(windows))]
pub const APP_ORIGIN: &str = "tauri://localhost";
/// The scheme and host of [`APP_ORIGIN`] (the origin of a non-`http` scheme is opaque to `url`, so the window's
/// navigation check compares the two parts).
#[cfg(windows)]
pub const APP_SCHEME: &str = "http";
#[cfg(not(windows))]
pub const APP_SCHEME: &str = "tauri";
#[cfg(windows)]
pub const APP_HOST: &str = "tauri.localhost";
#[cfg(not(windows))]
pub const APP_HOST: &str = "localhost";
/// How the page names the protocol (previews `/p/<id>`, originals `/o/<id>`, `/ipc`); the shell hands this to the page
/// (`window.__GL_BASE__`, [`crate::app::init_script`]).
#[cfg(windows)]
pub const BASE: &str = "http://gl.localhost";
#[cfg(not(windows))]
pub const BASE: &str = "gl://localhost";

/// Requests held for an original that is still arriving, at most; one more
/// is answered 503 (`not_yet`) at once.
pub const MAX_PENDING: usize = 32;

/// How often the waiter looks at the published states of what it holds.
const PENDING_TICK: Duration = Duration::from_millis(50);
/// A held request is tried again at least this often even if nothing was
/// published (a change cannot be missed for long; a closed library answers).
const PENDING_RECHECK: Duration = Duration::from_secs(2);

type Respond = Box<dyn FnOnce(Response<Vec<u8>>) + Send>;

/// What serving one request came to.
pub enum Served {
    /// The answer.
    Done(Response<Vec<u8>>),
    /// Not answerable yet: ask again once `part`'s state is not `seen` any
    /// more (its [`PartPub::version`](gleanash_store::PartState::version)).
    Wait { part: Arc<PartPub>, seen: u64 },
}

/// Serves one request (the real one is [`serve_or_wait`]; tests give their own).
pub type Server = Arc<dyn Fn(&Request<Vec<u8>>) -> Served + Send + Sync>;

struct Job {
    epoch: u64,
    tag: Option<String>,
    req: Request<Vec<u8>>,
    respond: Respond,
}

/// A request that waits for its original's download to publish a change.
struct Held {
    job: Job,
    part: Arc<PartPub>,
    /// The version of `part` the request was last served against.
    seen: u64,
    /// When it was last tried.
    at: Instant,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    held: Vec<Held>,
    stop: bool,
}

/// The worker pool: newest request first (the rows on screen now), queued
/// requests can be cancelled. A request for an original that is still
/// arriving does not keep its worker: it is held aside and queued again when
/// the download changes.
pub struct Pool {
    q: Mutex<Queue>,
    cv: Condvar,
    /// Wakes the waiter thread (same mutex as `q`).
    wcv: Condvar,
    epoch: AtomicU64,
    pub served: AtomicU64,
    pub cancelled: AtomicU64,
}

impl Pool {
    pub fn start(shell: Arc<Shell>) -> Arc<Pool> {
        Pool::with_workers(shell, WORKERS)
    }

    /// A pool of `n` workers (tests: 0, so requests stay queued until cancelled).
    pub fn with_workers(shell: Arc<Shell>, n: usize) -> Arc<Pool> {
        Pool::with_server(Arc::new(move |req| serve_or_wait(&shell, req)), n)
    }

    /// A pool of `n` workers answering with `server`.
    pub fn with_server(server: Server, n: usize) -> Arc<Pool> {
        let p = Arc::new(Pool { q: Mutex::new(Queue::default()), cv: Condvar::new(), wcv: Condvar::new(), epoch: AtomicU64::new(0), served: AtomicU64::new(0), cancelled: AtomicU64::new(0) });
        for i in 0..n {
            let (p, server) = (p.clone(), server.clone());
            std::thread::Builder::new()
                .name(format!("gl-proto-{i}"))
                .spawn(move || loop {
                    let job = {
                        let mut q = lock(&p.q);
                        loop {
                            if q.stop {
                                return;
                            }
                            if let Some(j) = q.jobs.pop_back() {
                                break j;
                            }
                            q = p.cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    if job.epoch != p.epoch.load(Ordering::SeqCst) {
                        p.cancelled.fetch_add(1, Ordering::Relaxed);
                        (job.respond)(cancelled());
                        continue;
                    }
                    match server(&job.req) {
                        Served::Done(r) => {
                            p.served.fetch_add(1, Ordering::Relaxed);
                            (job.respond)(r);
                        }
                        Served::Wait { part, seen } => p.hold(job, part, seen),
                    }
                })
                .expect("protocol thread");
        }
        let w = p.clone();
        std::thread::Builder::new().name("gl-proto-wait".into()).spawn(move || w.waiter()).expect("protocol waiter thread");
        p
    }

    /// Put a request aside until `part` changes; the worker is free again.
    fn hold(&self, job: Job, part: Arc<PartPub>, seen: u64) {
        let refuse = {
            let mut q = lock(&self.q);
            // Under the lock: `drop_all` raises the epoch first and then takes
            // it to drain, so a request held with the old epoch is drained.
            if job.epoch != self.epoch.load(Ordering::SeqCst) {
                Some((job, cancelled(), true))
            } else if q.held.len() >= MAX_PENDING || q.stop {
                let busy = error(&control::Error::not_yet(part.state().generation));
                Some((job, busy, false))
            } else {
                q.held.push(Held { job, part, seen, at: Instant::now() });
                None
            }
        };
        match refuse {
            None => self.wcv.notify_one(),
            Some((job, r, was_cancelled)) => {
                let counter = if was_cancelled { &self.cancelled } else { &self.served };
                counter.fetch_add(1, Ordering::Relaxed);
                (job.respond)(r);
            }
        }
    }

    /// The waiter thread: held requests whose original's download published
    /// something (or that waited `PENDING_RECHECK`) go back to the queue.
    fn waiter(&self) {
        let mut q = lock(&self.q);
        loop {
            if q.stop {
                return;
            }
            q = if q.held.is_empty() {
                self.wcv.wait(q).unwrap_or_else(|e| e.into_inner())
            } else {
                self.wcv.wait_timeout(q, PENDING_TICK).unwrap_or_else(|e| e.into_inner()).0
            };
            if q.stop {
                return;
            }
            let now = Instant::now();
            let mut woke = false;
            let mut i = 0;
            while i < q.held.len() {
                let h = &q.held[i];
                if h.part.state().version != h.seen || now.duration_since(h.at) >= PENDING_RECHECK {
                    let h = q.held.swap_remove(i);
                    q.jobs.push_back(h.job);
                    woke = true;
                } else {
                    i += 1;
                }
            }
            if woke {
                self.cv.notify_all();
            }
        }
    }

    /// Queue one request; `respond` is called exactly once, from a worker.
    pub fn submit(&self, req: Request<Vec<u8>>, respond: Respond) {
        let tag = tag_of(&req);
        let mut q = lock(&self.q);
        q.jobs.push_back(Job { epoch: self.epoch.load(Ordering::SeqCst), tag, req, respond });
        drop(q);
        self.cv.notify_one();
    }

    /// Answer the queued and held requests with these tags now (204), without
    /// work. Returns how many there were.
    pub fn cancel(&self, tags: &[String]) -> usize {
        let is_gone = |j: &Job| j.tag.as_ref().is_some_and(|t| tags.contains(t));
        let gone: Vec<Job> = {
            let mut q = lock(&self.q);
            let (mut gone, keep): (Vec<Job>, Vec<Job>) = q.jobs.drain(..).partition(|j| is_gone(j));
            q.jobs = keep.into();
            let (held_gone, held_keep): (Vec<Held>, Vec<Held>) = q.held.drain(..).partition(|h| is_gone(&h.job));
            q.held = held_keep;
            gone.extend(held_gone.into_iter().map(|h| h.job));
            gone
        };
        let n = gone.len();
        for j in gone {
            self.cancelled.fetch_add(1, Ordering::Relaxed);
            (j.respond)(cancelled());
        }
        n
    }

    /// The webview went away: everything it asked for and is still queued or
    /// held is answered at once without work.
    pub fn drop_all(&self) -> usize {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let gone: Vec<Job> = {
            let mut q = lock(&self.q);
            let mut gone: Vec<Job> = q.jobs.drain(..).collect();
            gone.extend(q.held.drain(..).map(|h| h.job));
            gone
        };
        let n = gone.len();
        for j in gone {
            self.cancelled.fetch_add(1, Ordering::Relaxed);
            (j.respond)(cancelled());
        }
        n
    }

    pub fn queued(&self) -> usize {
        lock(&self.q).jobs.len()
    }

    /// Requests held for an original that is still arriving.
    pub fn held(&self) -> usize {
        lock(&self.q).held.len()
    }

    pub fn stop(&self) {
        let gone: Vec<Job> = {
            let mut q = lock(&self.q);
            q.stop = true;
            q.held.drain(..).map(|h| h.job).collect()
        };
        self.cv.notify_all();
        self.wcv.notify_all();
        for j in gone {
            self.cancelled.fetch_add(1, Ordering::Relaxed);
            (j.respond)(cancelled());
        }
    }
}

fn tag_of(req: &Request<Vec<u8>>) -> Option<String> {
    req.uri().query()?.split('&').find_map(|kv| kv.strip_prefix("c=")).map(|t| t.to_string())
}

fn base_headers(b: tauri::http::response::Builder) -> tauri::http::response::Builder {
    b.header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, APP_ORIGIN)
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "Content-Range, Content-Length, X-Hm-Code")
        // Opened as a page (it never should be), an original shows but runs nothing.
        .header("Content-Security-Policy", "default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; sandbox")
}

fn cancelled() -> Response<Vec<u8>> {
    base_headers(Response::builder().status(StatusCode::NO_CONTENT)).header("X-Hm-Code", "cancelled").body(vec![]).unwrap_or_default()
}

fn error(e: &control::Error) -> Response<Vec<u8>> {
    let status = match e.code {
        "not_here" | "not_found" => StatusCode::NOT_FOUND,
        "no_library" => StatusCode::SERVICE_UNAVAILABLE,
        "range" => StatusCode::RANGE_NOT_SATISFIABLE,
        "bad_request" => StatusCode::BAD_REQUEST,
        "forbidden" => StatusCode::FORBIDDEN,
        // Not there yet and not held (too many held already, nothing to wait
        // on): try again later.
        "not_yet" => StatusCode::SERVICE_UNAVAILABLE,
        // The partial file was discarded or restarted: this URL's bytes are
        // gone with it; ask again (`generation` in the body names the new one).
        "part_changed" => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let body = serde_json::to_vec(&control::answer(&serde_json::Value::Null, Err(e.clone()))).unwrap_or_default();
    let mut b = base_headers(Response::builder().status(status)).header("X-Hm-Code", e.code).header(header::CONTENT_TYPE, "application/json");
    if e.code == "not_yet" {
        b = b.header(header::RETRY_AFTER, "1");
    }
    b.body(body).unwrap_or_default()
}

/// `Range: bytes=a-b | a- | -n` (one range; more are answered as the first).
pub fn parse_range(h: &str, total: u64) -> Option<Result<(u64, Option<u64>), ()>> {
    let spec = h.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return Some(Err(()));
        }
        return Some(Ok((total.saturating_sub(n), None)));
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() { None } else { Some(b.parse::<u64>().ok()?) };
    if end.is_some_and(|e| e < start) {
        return Some(Err(()));
    }
    Some(Ok((start, end)))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Answer one protocol request (blocking). A request that would have to be
/// held (an original still arriving, the asked bytes not verified yet) is
/// answered 503 `not_yet` here; the pool holds it instead ([`serve_or_wait`]).
pub fn serve(shell: &Shell, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    match serve_or_wait(shell, req) {
        Served::Done(r) => r,
        Served::Wait { part, .. } => error(&control::Error::not_yet(part.state().generation)),
    }
}

/// The range to serve: what the request asked, and for an original that is
/// still arriving (no whole file to hand out) a request without a range as
/// `bytes=0-`, so the first `MAX_CHUNK` is answered as a 206.
fn effective_range(asked: Option<Result<(u64, Option<u64>), ()>>, partial: bool) -> Option<Result<(u64, Option<u64>), ()>> {
    match asked {
        None if partial => Some(Ok((0, None))),
        r => r,
    }
}

/// What one try of a request came to: its answer, or `not_yet`.
enum Try {
    Answer(Response<Vec<u8>>),
    NotYet(control::Error),
}

/// Answer one protocol request, or say what it waits for (the pool calls it).
pub fn serve_or_wait(shell: &Shell, req: &Request<Vec<u8>>) -> Served {
    let (which, id) = match route(shell, req) {
        Ok(r) => r,
        Err(r) => return Served::Done(r),
    };
    match try_original_or_preview(shell, req, which, &id) {
        Try::Answer(r) => Served::Done(r),
        Try::NotYet(e) => {
            if which != Which::Original {
                return Served::Done(error(&e));
            }
            // Where to wait: the download's publication, and its version read
            // *before* the second try so a change in between is not missed.
            let Some(part) = part_of(shell, &id) else { return Served::Done(error(&e)) };
            let seen = part.state().version;
            match try_original_or_preview(shell, req, which, &id) {
                Try::Answer(r) => Served::Done(r),
                Try::NotYet(_) => Served::Wait { part, seen },
            }
        }
    }
}

/// The publication of the download of the original of entry `id`, if one runs.
fn part_of(shell: &Shell, id: &str) -> Option<Arc<PartPub>> {
    let s = shell.control.session()?;
    let record = s.part_source(id)?;
    s.store().part_pub(&record)
}

/// Routing and the requests that never wait (`/ipc`, OPTIONS, bad ones):
/// `Ok` is a preview or original to serve, `Err` the answer.
fn route(shell: &Shell, req: &Request<Vec<u8>>) -> Result<(Which, String), Response<Vec<u8>>> {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    if method == Method::OPTIONS {
        return Err(base_headers(Response::builder().status(StatusCode::NO_CONTENT))
            .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, POST")
            .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range, Content-Type")
            .body(vec![])
            .unwrap_or_default());
    }
    if path == "/ipc" {
        // The app's page only. CORS only keeps another origin from reading the
        // answer; the command would have run (a `Content-Type: text/plain`
        // request needs no preflight, so a link item's embedded player could
        // send one). A request without `Origin` is refused too.
        let origin = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok());
        if origin != Some(APP_ORIGIN) {
            if shell.test {
                shell.mark("ipc_refused", serde_json::json!({"origin": origin}));
            }
            return Err(error(&control::Error::new("forbidden", "not the app's origin")));
        }
        if method != Method::POST {
            return Err(error(&control::Error::new("bad_request", "POST an envelope")));
        }
        let (body, after) = shell.call(req.body());
        if after != crate::After::Nothing {
            crate::app::after_call(after);
        }
        return Err(base_headers(Response::builder().status(StatusCode::OK)).header(header::CONTENT_TYPE, "application/json").body(body).unwrap_or_default());
    }
    let (which, id) = match path.trim_start_matches('/').split_once('/') {
        Some(("p", id)) => (Which::Preview, percent_decode(id)),
        Some(("o", id)) => (Which::Original, percent_decode(id)),
        _ => return Err(error(&control::Error::new("not_found", format!("no such path: {path}")))),
    };
    if !gleanash_store::valid_id(&id) {
        return Err(error(&control::Error::new("bad_request", "not an item id")));
    }
    if method != Method::GET && method != Method::HEAD {
        return Err(error(&control::Error::new("bad_request", "GET or HEAD")));
    }
    Ok((which, id))
}

fn try_original_or_preview(shell: &Shell, req: &Request<Vec<u8>>, which: Which, id: &str) -> Try {
    let method = req.method();
    let tag = tag_of(req);
    let blob = match shell.control.blob_tagged(id, which, tag.as_deref()) {
        Ok(b) => b,
        Err(e) if e.code == "not_yet" => return Try::NotYet(e),
        Err(e) => return Try::Answer(error(&e)),
    };
    let total = blob.len();
    let asked = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|h| parse_range(h, total));
    let range = effective_range(asked, blob.is_partial());
    let chunk = match range {
        None => blob.all(),
        Some(Err(())) => Err(control::Error::new("range", "bad range")),
        Some(Ok((start, end))) => blob.range(start, end),
    };
    let chunk = match chunk {
        Ok(c) => c,
        Err(e) if e.code == "not_yet" => return Try::NotYet(e),
        Err(e) => {
            let mut r = error(&e);
            if e.code == "range" {
                if let Ok(v) = format!("bytes */{total}").parse() {
                    r.headers_mut().insert(header::CONTENT_RANGE, v);
                }
            }
            return Try::Answer(r);
        }
    };
    let partial = range.is_some();
    let mut b = base_headers(Response::builder().status(if partial { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK }))
        .header(header::CONTENT_TYPE, chunk.mime.as_str())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, chunk.end - chunk.start);
    if partial {
        b = b.header(header::CONTENT_RANGE, format!("bytes {}-{}/{}", chunk.start, chunk.end - 1, chunk.total));
    }
    let mut body = if *method == Method::HEAD { vec![] } else { chunk.bytes().to_vec() };
    // The player is not shown the MV-HEVC box (the file itself is not touched).
    if which == Which::Original && !body.is_empty() {
        match shell.control.lhvc_patches(&blob, &chunk) {
            Ok(patches) => gleanash::moov::mask(&mut body, chunk.start, &patches),
            Err(e) if e.code == "not_yet" => return Try::NotYet(e),
            Err(e) => return Try::Answer(error(&e)),
        }
    }
    Try::Answer(b.body(body).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(r: &Response<Vec<u8>>) -> String {
        r.headers().get("X-Hm-Code").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
    }

    #[test]
    fn arriving_originals_map_to_http_statuses() {
        // Not held (limit reached, nothing to wait on): 503, try again.
        let r = error(&control::Error::not_yet(7));
        assert_eq!((r.status(), code(&r).as_str()), (StatusCode::SERVICE_UNAVAILABLE, "not_yet"));
        assert_eq!(r.headers().get(header::RETRY_AFTER).unwrap(), "1");
        let body: serde_json::Value = serde_json::from_slice(r.body()).unwrap();
        assert_eq!((body["code"].as_str(), body["generation"].as_u64()), (Some("not_yet"), Some(7)));
        // The partial file was discarded or restarted: an error state naming the new generation.
        let r = error(&control::Error::part_changed(9));
        assert_eq!((r.status(), code(&r).as_str()), (StatusCode::CONFLICT, "part_changed"));
        assert!(r.headers().get(header::RETRY_AFTER).is_none());
        let body: serde_json::Value = serde_json::from_slice(r.body()).unwrap();
        assert_eq!(body["generation"].as_u64(), Some(9));
        // The others are as before.
        assert_eq!(error(&control::Error::new("range", "x")).status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(error(&control::Error::new("not_here", "x")).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn a_request_without_a_range_for_an_arriving_original_is_the_first_chunk() {
        assert_eq!(effective_range(None, true), Some(Ok((0, None))));
        assert_eq!(effective_range(None, false), None);
        assert_eq!(effective_range(Some(Ok((5, Some(9)))), true), Some(Ok((5, Some(9)))));
        assert_eq!(effective_range(Some(Err(())), true), Some(Err(())));
    }
}
