//! Test driver for the interop suite (net/tests/interop.mjs): a peer
//! controlled by JSON lines on stdin, reporting JSON lines on stdout. The
//! browser counterpart is web/tests/net_page.js; both speak the same
//! commands and events.
//!
//! Commands: connect, restart, close, send_many, blob_expect, blob_reask,
//! set_direct, block_udp, relay_reconnect, pair_offer, pair_join, exit.

use gleanash_net::pairing::{self, Bundle, PairConfig};
use gleanash_net::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::BufRead;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

fn out(v: Value) {
    println!("{v}");
}

/// Deterministic test bytes, by position (also in web/tests/net_page.js).
fn fill(seed: u32, offset: u64, buf: &mut [u8]) {
    for (k, b) in buf.iter_mut().enumerate() {
        let i = offset + k as u64;
        let w = (i >> 2) as u32;
        let mut x = w.wrapping_add(seed).wrapping_mul(2654435761);
        x ^= x >> 15;
        x = x.wrapping_mul(2246822519);
        x ^= x >> 13;
        *b = (x >> ((i & 3) * 8)) as u8;
    }
}

/// Inverse of the word mix in `fill`: the `w + seed` a 4-byte word came from.
fn unmix(mut x: u32) -> u32 {
    fn inv(a: u32) -> u32 {
        let mut y = a;
        for _ in 0..5 {
            y = y.wrapping_mul(2u32.wrapping_sub(a.wrapping_mul(y)));
        }
        y
    }
    x ^= (x >> 13) ^ (x >> 26);
    x = x.wrapping_mul(inv(2246822519));
    x ^= (x >> 15) ^ (x >> 30);
    x.wrapping_mul(inv(2654435761))
}

/// Diagnosis of a chunk that is not what the receiver expected: which known
/// (stream, seed) and offset its bytes were filled from, if any.
fn locate(data: &[u8], streams: &[(u32, u32)]) -> Value {
    if data.len() < 4 {
        return Value::Null;
    }
    let v = unmix(u32::from_le_bytes(data[..4].try_into().unwrap()));
    for &(stream, seed) in streams {
        let off = v.wrapping_sub(seed) as u64 * 4;
        if off > 1 << 31 {
            continue;
        }
        let mut exp = vec![0u8; data.len()];
        fill(seed, off, &mut exp);
        if exp == data {
            return json!({"stream":stream,"seed":seed,"offset":off});
        }
    }
    json!("unknown")
}

struct Recv {
    peer: String,
    size: u64,
    seed: u32,
    got: u64,
    bad: u64,
    /// Chunks at an offset other than the next expected one, and chunks at the
    /// right offset with other content; the first few are reported in detail.
    gaps: u64,
    mismatches: u64,
    t_first: Option<Instant>,
    next_report: u64,
    done: bool,
    /// Sender's pause after each 64 KiB chunk (ms), so a test can act mid-transfer.
    pace_ms: u64,
    /// Transport stream id of the latest request ("want") for this blob.
    /// Every request gets a new one, like a repeated request in the sync
    /// layer: two requests can be in flight for one blob (a want sent on a
    /// session whose peer_up we had not read yet, then the resume on that
    /// peer_up), and chunks of the superseded one must not count as this one's.
    tag: u32,
    /// Chunks that arrived for a superseded request (dropped, as the sync layer does).
    stale: u64,
}

/// Incoming blobs by the test's stream number, and their request tags.
#[derive(Default)]
struct Inbox {
    recv: HashMap<u32, Recv>,
    /// Transport stream id (tag) -> the test's stream number.
    tags: HashMap<u32, u32>,
    next_tag: u32,
}

impl Inbox {
    /// Ask the sender for `stream` from what we have, under a new tag.
    fn ask(&mut self, n: &Net<Value>, stream: u32) {
        self.next_tag += 1;
        let tag = self.next_tag;
        self.tags.insert(tag, stream);
        let r = self.recv.get_mut(&stream).unwrap();
        r.tag = tag;
        let _ = n.send(&r.peer, &json!({"t":"want","stream":stream,"tag":tag,"offset":r.got,"size":r.size,"seed":r.seed,"pace_ms":r.pace_ms}));
    }
}

type Shared = Arc<RwLock<Option<Arc<Net<Value>>>>>;

fn ms(v: &Value, k: &str) -> Option<Duration> {
    v[k].as_u64().map(Duration::from_millis)
}

/// Ask for the missing part of every incomplete incoming blob that the
/// current path may carry. Over-cap streams wait for the direct path: the
/// relay would close the connection if we put them on the tunnel.
fn resume_recv(n: &Net<Value>, peer: &str, path: Path, inbox: &mut Inbox, over_cap_only: bool) {
    let mut streams: Vec<u32> = inbox
        .recv
        .iter()
        .filter(|(_, r)| r.peer == peer && !r.done)
        .filter(|(_, r)| {
            let over = r.size > frame::RELAY_BLOB_CAP;
            !((over_cap_only && !over) || (over && path != Path::Direct))
        })
        .map(|(s, _)| *s)
        .collect();
    streams.sort();
    for stream in streams {
        inbox.ask(n, stream);
        let r = &inbox.recv[&stream];
        out(json!({"ev":"blob_resume","stream":stream,"offset":r.got,"tag":r.tag}));
    }
}

fn config(c: &Value) -> Config {
    let dk: [u8; 32] = keys::unhex(c["dk"].as_str().unwrap()).unwrap().try_into().unwrap();
    let mut secrets = RoomSecrets::from_dk(&dk);
    if let Some(p) = c["psk_dk"].as_str() {
        // Test: right room, wrong key.
        let k: [u8; 32] = keys::unhex(p).unwrap().try_into().unwrap();
        secrets.psk = RoomSecrets::from_dk(&k).psk;
    }
    let mut cfg = Config::new(c["relay"].as_str().unwrap(), secrets, c["device"].as_str().unwrap(), "desktop");
    cfg.stun = c["stun"].as_str().map(str::to_string);
    cfg.direct = c["direct"].as_bool().unwrap_or(true);
    if let Some(i) = c["inst"].as_str() {
        cfg.instance = i.to_string();
    }
    let t = &c["timeouts"];
    let tt = &mut cfg.timeouts;
    for (k, f) in [
        ("peer_timeout", &mut tt.peer_timeout as &mut Duration),
        ("leave_grace", &mut tt.leave_grace),
        ("rto", &mut tt.rto),
        ("ice", &mut tt.ice),
        ("direct_retry", &mut tt.direct_retry),
        ("direct_stall", &mut tt.direct_stall),
        ("handshake", &mut tt.handshake),
        ("reconnect_max", &mut tt.reconnect_max),
        ("peer_keepalive", &mut tt.peer_keepalive),
    ] {
        if let Some(d) = ms(t, k) {
            *f = d;
        }
    }
    cfg
}

fn main() {
    let (ctx, crx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(l) = line else { break };
            if let Ok(v) = serde_json::from_str(&l) {
                if ctx.send(v).is_err() {
                    break;
                }
            }
        }
        let _ = ctx.send(json!({"cmd":"exit"}));
    });
    let net: Shared = Arc::new(RwLock::new(None));
    let mut cfg: Option<Config> = None;
    let mut inbox = Inbox::default();
    let mut seq_expect: HashMap<String, (u64, Instant, bool)> = HashMap::new();
    let senders: Arc<Mutex<HashMap<u32, u64>>> = Arc::new(Mutex::new(HashMap::new()));
    // Sender threads are detached from the command loop; keep their handles so
    // a restart can stop them before the old Net is dropped. Otherwise an old
    // sender keeps transmitting from its old offset on the old session while
    // the receiver has already asked the new session to resume.
    let mut sender_threads: Vec<std::thread::JoinHandle<()>> = Vec::new();
    let gen = Arc::new(AtomicU64::new(0));
    let mut up: HashMap<String, Path> = HashMap::new();
    // Diagnosis knob: wait this long before taking queued commands, so a
    // command can run before events the engine already emitted (e.g. a
    // blob_expect before an unread peer_up). Unset in the suite.
    let lag = std::env::var("NETPEER_LAG_MS").ok().and_then(|v| v.parse().ok()).map(Duration::from_millis);
    loop {
        if let Some(l) = lag {
            std::thread::sleep(l);
        }
        // commands
        while let Ok(c) = crx.try_recv() {
            let cur = net.read().unwrap().clone();
            match c["cmd"].as_str().unwrap_or("") {
                "connect" => {
                    let c2 = config(&c);
                    let n = Net::connect(c2.clone()).expect("connect");
                    out(json!({"ev":"connected","id":n.id()}));
                    *net.write().unwrap() = Some(Arc::new(n));
                    cfg = Some(c2);
                }
                "restart" | "close" => {
                    // Stop old sender threads first: they hold the old Net and
                    // would otherwise keep sending from stale offsets after the
                    // receiver has resumed the stream on the new session.
                    senders.lock().unwrap().clear();
                    for h in sender_threads.drain(..) {
                        let _ = h.join();
                    }
                    let old = net.write().unwrap().take();
                    if let Some(n) = old {
                        match Arc::try_unwrap(n) {
                            Ok(n) => n.shutdown(),
                            Err(n) => drop(n), // another clone is alive; Net's Drop stops it with the last one
                        }
                    }
                    up.clear();
                    out(json!({"ev":"closed"}));
                    if c["cmd"] == "restart" {
                        std::thread::sleep(ms(&c, "down_ms").unwrap_or_default());
                        let n = Net::connect(cfg.clone().unwrap()).expect("connect");
                        out(json!({"ev":"connected","id":n.id()}));
                        *net.write().unwrap() = Some(Arc::new(n));
                    }
                }
                "send_many" => {
                    let n = cur.expect("connected");
                    let peer = c["peer"].as_str().unwrap().to_string();
                    let count = c["n"].as_u64().unwrap();
                    for i in 0..count {
                        n.send(&peer, &json!({"t":"seq","i":i,"pad":"x".repeat((i % 50) as usize)})).unwrap();
                    }
                    n.send(&peer, &json!({"t":"seq_end","n":count})).unwrap();
                    out(json!({"ev":"sent_many","n":count}));
                }
                "blob_expect" => {
                    let peer = c["peer"].as_str().unwrap().to_string();
                    let stream = c["stream"].as_u64().unwrap() as u32;
                    let size = c["size"].as_u64().unwrap();
                    let seed = c["seed"].as_u64().unwrap() as u32;
                    let pace_ms = c["pace_ms"].as_u64().unwrap_or(0);
                    inbox.recv.insert(stream, Recv { peer: peer.clone(), size, seed, got: 0, bad: 0, gaps: 0, mismatches: 0, t_first: None, next_report: 0, done: false, pace_ms, tag: 0, stale: 0 });
                    if let Some(n) = cur {
                        let over = size > frame::RELAY_BLOB_CAP;
                        if !over || up.get(&peer) == Some(&Path::Direct) {
                            inbox.ask(&n, stream);
                        }
                    }
                }
                "blob_reask" => {
                    // Ask again while the first request is in flight (test:
                    // what a resume on a late-read peer_up does).
                    let stream = c["stream"].as_u64().unwrap() as u32;
                    if let (Some(n), Some(r)) = (cur, inbox.recv.get(&stream)) {
                        if !r.done {
                            inbox.ask(&n, stream);
                            let r = &inbox.recv[&stream];
                            out(json!({"ev":"blob_resume","stream":stream,"offset":r.got,"tag":r.tag}));
                        }
                    }
                }
                "set_direct" => {
                    if let Some(n) = cur {
                        n.set_direct(c["on"].as_bool().unwrap_or(true));
                    }
                }
                "block_udp" => {
                    if let Some(n) = cur {
                        n.test_block_udp(c["on"].as_bool().unwrap_or(true));
                    }
                }
                "relay_reconnect" => {
                    if let Some(n) = cur {
                        n.test_relay_reconnect();
                    }
                }
                "pair_offer" => {
                    let mut pc = PairConfig::new(c["relay"].as_str().unwrap(), "desktop", "rust-desk");
                    if let Some(d) = ms(&c, "expiry_ms") {
                        pc.expiry = d;
                    }
                    let bundle: Bundle = serde_json::from_value(c["bundle"].clone()).unwrap();
                    let code = c["code"].as_str().map(str::to_string).unwrap_or_else(new_code);
                    std::thread::spawn(move || match pairing::offer_with_code(pc, bundle, &code) {
                        Ok(o) => {
                            out(json!({"ev":"pair_code","code":o.code()}));
                            match o.wait(Duration::from_secs(900)) {
                                Some(Ok(j)) => out(json!({"ev":"pair_result","role":"offer","ok":true,"kind":j.kind,"name":j.name})),
                                Some(Err(e)) => out(json!({"ev":"pair_result","role":"offer","ok":false,"error":format!("{e:?}")})),
                                None => out(json!({"ev":"pair_result","role":"offer","ok":false,"error":"timeout"})),
                            }
                        }
                        Err(e) => out(json!({"ev":"pair_result","role":"offer","ok":false,"error":format!("{e:?}")})),
                    });
                }
                "pair_join" => {
                    let mut pc = PairConfig::new(c["relay"].as_str().unwrap(), "desktop", "rust-new");
                    if let Some(d) = ms(&c, "timeout_ms") {
                        pc.join_timeout = d;
                    }
                    let code = c["code"].as_str().unwrap().to_string();
                    std::thread::spawn(move || match pairing::join(pc, &code) {
                        Ok(b) => out(json!({"ev":"pair_result","role":"join","ok":true,"bundle":b})),
                        Err(e) => out(json!({"ev":"pair_result","role":"join","ok":false,"error":format!("{e:?}")})),
                    });
                }
                "exit" => {
                    senders.lock().unwrap().clear();
                    for h in sender_threads.drain(..) {
                        let _ = h.join();
                    }
                    let old = net.write().unwrap().take();
                    if let Some(n) = old {
                        if let Ok(n) = Arc::try_unwrap(n) {
                            n.shutdown();
                        }
                    }
                    out(json!({"ev":"exit"}));
                    return;
                }
                _ => {}
            }
        }
        // events
        let cur = net.read().unwrap().clone();
        let Some(n) = cur else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let deadline = Instant::now() + Duration::from_millis(20);
        while let Some(ev) = n.recv(deadline.saturating_duration_since(Instant::now())) {
            match ev {
                Event::Message { peer, msg } => match msg["t"].as_str() {
                    Some("seq") => {
                        let i = msg["i"].as_u64().unwrap();
                        let e = seq_expect.entry(peer.clone()).or_insert((0, Instant::now(), true));
                        if i != e.0 {
                            e.2 = false;
                            out(json!({"ev":"seq_error","peer":peer,"want":e.0,"got":i}));
                        }
                        e.0 = i + 1;
                    }
                    Some("seq_end") => {
                        let e = seq_expect.remove(&peer).unwrap_or((0, Instant::now(), true));
                        let want = msg["n"].as_u64().unwrap();
                        out(json!({"ev":"seq_done","peer":peer,"n":e.0,"ok":e.2 && e.0 == want,"ms":e.1.elapsed().as_millis() as u64}));
                    }
                    Some("want") => {
                        // `stream` names the blob; `tag` is the transport
                        // stream id of this request. A newer request for the
                        // same blob stops the sender of the older one.
                        let stream = msg["stream"].as_u64().unwrap() as u32;
                        let tag = msg["tag"].as_u64().map_or(stream, |t| t as u32);
                        let from = msg["offset"].as_u64().unwrap();
                        let size = msg["size"].as_u64().unwrap();
                        let seed = msg["seed"].as_u64().unwrap() as u32;
                        let pace = Duration::from_millis(msg["pace_ms"].as_u64().unwrap_or(0));
                        let g = gen.fetch_add(1, Ordering::Relaxed) + 1;
                        senders.lock().unwrap().insert(stream, g);
                        out(json!({"ev":"blob_send_start","stream":stream,"tag":tag,"offset":from}));
                        let (net2, senders2) = (net.clone(), senders.clone());
                        let h = std::thread::spawn(move || {
                            let mut off = from;
                            let mut buf = vec![0u8; 64 * 1024];
                            while off < size {
                                if senders2.lock().unwrap().get(&stream) != Some(&g) {
                                    out(json!({"ev":"blob_send_stop","stream":stream,"tag":tag,"offset":off,"why":"superseded"}));
                                    return;
                                }
                                let Some(n) = net2.read().unwrap().clone() else { return };
                                let len = (size - off).min(buf.len() as u64) as usize;
                                fill(seed, off, &mut buf[..len]);
                                match n.send_blob(&peer, tag, off, &buf[..len], Duration::from_secs(1)) {
                                    Ok(()) => {
                                        off += len as u64;
                                        if !pace.is_zero() {
                                            std::thread::sleep(pace);
                                        }
                                    }
                                    Err(NetError::WouldBlock) => {}
                                    Err(_) => return,
                                }
                            }
                            out(json!({"ev":"blob_queued","stream":stream}));
                        });
                        sender_threads.retain(|h| !h.is_finished());
                        sender_threads.push(h);
                    }
                    _ => {}
                },
                Event::Blob { peer, stream: tag, offset, data } => {
                    let Some(&stream) = inbox.tags.get(&tag) else { continue };
                    // Own stream first: seeds are additive, so other streams' bytes are shifted copies.
                    let mut streams: Vec<(u32, u32)> = inbox.recv.iter().map(|(k, r)| (*k, r.seed)).collect();
                    streams.sort_by_key(|&(k, _)| (k != stream, k));
                    let r = inbox.recv.get_mut(&stream).unwrap();
                    if r.peer != peer || r.done {
                        continue;
                    }
                    if tag != r.tag {
                        r.stale += 1;
                        if r.stale == 1 {
                            out(json!({"ev":"blob_stale","stream":stream,"tag":tag,"current":r.tag,"offset":offset}));
                        }
                        continue;
                    }
                    if offset != r.got {
                        r.gaps += 1;
                        if r.gaps <= 3 {
                            out(json!({"ev":"blob_gap","stream":stream,"want":r.got,"got":offset,"len":data.len(),"src":locate(&data, &streams)}));
                        }
                        r.bad += 1;
                        continue;
                    }
                    let mut exp = vec![0u8; data.len()];
                    fill(r.seed, offset, &mut exp);
                    if exp != data {
                        r.mismatches += 1;
                        if r.mismatches <= 3 {
                            let first = exp.iter().zip(&data).position(|(a, b)| a != b);
                            out(json!({"ev":"blob_bad","stream":stream,"offset":offset,"len":data.len(),"first_diff":first,"src":locate(&data, &streams)}));
                        }
                        r.bad += 1;
                    }
                    r.t_first.get_or_insert_with(Instant::now);
                    r.got += data.len() as u64;
                    if r.got >= r.next_report {
                        out(json!({"ev":"blob_progress","stream":stream,"got":r.got}));
                        r.next_report += 4 << 20;
                    }
                    if r.got >= r.size {
                        r.done = true;
                        let secs = r.t_first.unwrap().elapsed().as_secs_f64();
                        out(json!({"ev":"blob_done","stream":stream,"size":r.size,"ok":r.bad == 0,"bad":r.bad,"gaps":r.gaps,"mismatches":r.mismatches,"stale":r.stale,"ms":(secs*1000.0) as u64,
                            "mb_s": ((r.size as f64 / 1048576.0) / secs * 10.0).round() / 10.0}));
                    }
                }
                Event::PeerUp { peer, device, kind, path } => {
                    up.insert(peer.clone(), path);
                    out(json!({"ev":"peer_up","peer":peer,"device":device,"kind":kind,"path":format!("{path:?}").to_lowercase()}));
                    // Resume incomplete incoming blobs from what we have. The
                    // helper keeps over-cap streams off the tunnel.
                    resume_recv(&n, &peer, path, &mut inbox, false);
                }
                Event::PeerDown { peer, reason } => {
                    up.remove(&peer);
                    out(json!({"ev":"peer_down","peer":peer,"reason":reason}));
                }
                Event::Path { peer, path } => {
                    let prev = up.insert(peer.clone(), path);
                    out(json!({"ev":"path","peer":peer,"path":format!("{path:?}").to_lowercase()}));
                    // A stream that was waiting for the direct path can start now.
                    if path == Path::Direct && prev != Some(Path::Direct) {
                        resume_recv(&n, &peer, path, &mut inbox, true);
                    }
                }
                Event::Relay { up, reason } => out(json!({"ev":"relay","up":up,"reason":reason})),
                Event::Duplicate => out(json!({"ev":"dup"})),
                Event::Replaced => out(json!({"ev":"replaced"})),
                Event::AuthFailed { peer, detail, count } => out(json!({"ev":"auth_failed","peer":peer,"detail":detail,"count":count})),
                Event::Undecodable { peer, error, .. } => out(json!({"ev":"undecodable","peer":peer,"error":error})),
                Event::Notice(s) => out(json!({"ev":"notice","text":s})),
            }
            if Instant::now() >= deadline {
                break;
            }
        }
    }
}
