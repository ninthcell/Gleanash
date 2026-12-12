//! The relay WebSocket (docs/PROTOCOL.md §1): one thread reads and writes a
//! non-blocking socket, reconnecting with backoff. Talks to the engine through
//! channels.
//!
//! Never poll with socket timeouts (SO_RCVTIMEO / SO_SNDTIMEO): on Windows a
//! send or receive that times out leaves the socket "indeterminate" and may
//! lose or repeat bytes. Under load that broke the TLS stream to the relay
//! (SEC_E_MESSAGE_ALTERED, resets) and cost 20-30 s of reconnects.
//! A non-blocking socket says exactly what it did (WouldBlock or a count).

use crate::Timeouts;
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// Frames queued towards the relay thread at most (each ≤ ~64 KiB).
pub(crate) const QUEUE: usize = 64;

/// The largest message taken from a relay: its 256 KiB limit (docs/PROTOCOL.md
/// §1) and the sender's id it puts in front in place of ours.
pub const MAX_MESSAGE: usize = 256 * 1024 + 64;

pub(crate) enum RelayOut {
    Frame { to: String, data: Vec<u8> },
    /// Drop the connection now and reconnect (tests; or after a new id).
    Reconnect { id: Option<String> },
    Shutdown,
}

#[derive(Debug)]
pub(crate) enum RelayIn {
    Up,
    Down { reason: String, code: Option<u16> },
    Welcome { peers: Vec<String> },
    Join(String),
    Leave(String),
    /// Another live connection uses our id (§2.6-3); we were not admitted.
    Duplicate,
    Notice(String),
    Frame { from: String, data: Vec<u8> },
}

pub(crate) struct RelayParams {
    pub url: String,
    pub room: String,
    pub id: String,
    pub inst: String,
    pub t: Timeouts,
    /// A relay the engine only stays on: until it has said `welcome` once, the reconnect
    /// interval grows up to `Timeouts::linger_never_max` instead of `reconnect_max`.
    pub linger: bool,
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

fn tcp(ws: &Ws) -> &TcpStream {
    match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::NativeTls(s) => s.get_ref(),
        _ => unreachable!("only plain and native-tls are enabled"),
    }
}

fn connect(p: &RelayParams) -> Result<Ws, String> {
    let url = format!("{}/v1/room/{}?id={}&inst={}", p.url.trim_end_matches('/'), p.room, p.id, p.inst);
    let rest = url.split_once("://").map(|x| x.1).ok_or("bad relay url")?;
    let tls = url.starts_with("wss://");
    let hostport = rest.split('/').next().unwrap_or("");
    let hostport = if hostport.contains(':') { hostport.to_string() } else { format!("{hostport}:{}", if tls { 443 } else { 80 }) };
    let addrs: Vec<_> = hostport.to_socket_addrs().map_err(|e| format!("resolve: {e}"))?.collect();
    let mut last = String::from("no address");
    for a in addrs {
        match TcpStream::connect_timeout(&a, p.t.connect) {
            Ok(s) => {
                s.set_read_timeout(Some(p.t.connect)).ok();
                s.set_write_timeout(Some(p.t.connect)).ok();
                s.set_nodelay(true).ok();
                let ws_config = tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
                return match tungstenite::client_tls_with_config(url.as_str(), s, Some(ws_config), None) {
                    Ok((ws, _)) => Ok(ws),
                    Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r))) => Err(format!("http {}", r.status().as_u16())),
                    Err(e) => Err(format!("handshake: {e}")),
                };
            }
            Err(e) => last = format!("connect: {e}"),
        }
    }
    Err(last)
}

fn would_block(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

/// Runs until `Shutdown`. `post` returns false when the engine is gone.
pub(crate) fn run(mut p: RelayParams, cmds: Receiver<RelayOut>, queued: Arc<AtomicUsize>, post: impl Fn(RelayIn) -> bool) {
    let mut backoff = p.t.reconnect_min;
    // The next wait after a 4008 (room full): doubles up to `Timeouts::room_full_max`.
    let mut full_wait = p.t.reconnect_max;
    // The next wait after a 4000 (replaced): doubles up to `Timeouts::replaced_max`.
    let mut replaced_wait = p.t.replaced_wait;
    // Has this relay said `welcome` on this thread (so: on this engine)?
    let welcomed = std::cell::Cell::new(false);
    let post = |e: RelayIn| {
        if matches!(e, RelayIn::Welcome { .. }) {
            welcomed.set(true);
        }
        post(e)
    };
    let cap = |p: &RelayParams| if p.linger && !welcomed.get() { p.t.linger_never_max.max(p.t.reconnect_max) } else { p.t.reconnect_max };
    let mut parked = false; // duplicate id: wait for a Reconnect with a new id
    loop {
        if parked {
            match cmds.recv() {
                Ok(RelayOut::Reconnect { id }) => {
                    if let Some(id) = id {
                        p.id = id;
                    }
                    parked = false;
                }
                Ok(RelayOut::Frame { .. }) => {
                    queued.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                Ok(RelayOut::Shutdown) | Err(_) => return,
            }
        }
        let ws = match connect(&p) {
            Ok(ws) => ws,
            Err(e) => {
                if !post(RelayIn::Down { reason: e, code: None }) {
                    return;
                }
                if wait(&cmds, &queued, jitter(backoff), &mut p) {
                    return;
                }
                backoff = (backoff * 2).min(cap(&p));
                continue;
            }
        };
        if !post(RelayIn::Up) {
            return;
        }
        let t_up = Instant::now();
        let (reason, code) = session(ws, &p, &cmds, &queued, &post);
        if reason == "shutdown" {
            return;
        }
        if !post(RelayIn::Down { reason: reason.clone(), code }) {
            return;
        }
        // 4001: refused as a duplicate: do not fight for the id.
        if code == Some(4001) {
            parked = true;
            continue;
        }
        if t_up.elapsed() > Duration::from_secs(10) {
            backoff = p.t.reconnect_min;
            full_wait = p.t.reconnect_max;
        }
        // Much longer than 10 s: two copies that take the id from each other each hold it for the
        // other's wait, which must not count as a fresh start.
        if t_up.elapsed() > p.t.replaced_max * 2 {
            replaced_wait = p.t.replaced_wait;
        }
        backoff = backoff.min(cap(&p)); // it said welcome meanwhile: the shorter cap applies at once
        let pause = match code {
            // Our own instance connected again elsewhere, or someone who knows our id and
            // instance did (a removed device): leave it the id for a while, then come
            // back. Never for good: the relay always admits the same instance.
            Some(4000) => {
                let d = jitter(replaced_wait);
                replaced_wait = (replaced_wait * 2).min(p.t.replaced_max.max(p.t.replaced_wait));
                d
            }
            Some(4030) => jitter(p.t.reconnect_max * 10), // daily cap: come back much later (jitter: a whole room is closed at once)
            Some(4031) => p.t.reconnect_max * 10,         // BLOB over the relay's hard cap: direct-only
            Some(4008) => {
                // room full: reconnect_max, then twice as long each time (a full room of 16 does not free up
                // in seconds, and every try costs the relay a connection)
                let d = jitter(full_wait);
                full_wait = next_full_wait(full_wait, &p.t);
                d
            }
            _ if reason == "reconnect" => Duration::ZERO,
            _ => jitter(backoff),
        };
        if wait(&cmds, &queued, pause, &mut p) {
            return;
        }
        backoff = (backoff * 2).min(cap(&p));
    }
}

/// ±25% of `d`.
fn jitter(d: Duration) -> Duration {
    jitter_with(d, crate::keys::random::<1>()[0])
}

fn jitter_with(d: Duration, r: u8) -> Duration {
    d.mul_f64(0.75 + r as f64 / 512.0)
}

/// The wait after the one of `cur` while the room stays full: twice as long, up to `room_full_max`.
fn next_full_wait(cur: Duration, t: &Timeouts) -> Duration {
    (cur * 2).min(t.room_full_max.max(t.reconnect_max))
}

/// Wait between connections, dropping frames meant for the dead connection.
/// Returns true on shutdown.
fn wait(cmds: &Receiver<RelayOut>, queued: &AtomicUsize, d: Duration, p: &mut RelayParams) -> bool {
    let end = Instant::now() + d;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        match cmds.recv_timeout(left) {
            Ok(RelayOut::Frame { .. }) => {
                queued.fetch_sub(1, Ordering::Relaxed);
            }
            Ok(RelayOut::Reconnect { id }) => {
                if let Some(id) = id {
                    p.id = id;
                }
                return false;
            }
            Ok(RelayOut::Shutdown) | Err(RecvTimeoutError::Disconnected) => return true,
            Err(RecvTimeoutError::Timeout) => return false,
        }
    }
}

/// Close the connection politely: back to blocking for the last frames (this
/// socket is not used afterwards, so a timeout here cannot hurt).
fn close_ws(ws: &mut Ws, frame: Option<tungstenite::protocol::CloseFrame>) {
    tcp(ws).set_nonblocking(false).ok();
    tcp(ws).set_write_timeout(Some(Duration::from_secs(1))).ok();
    let _ = ws.close(frame);
    let _ = ws.flush();
}

fn session(ws: Ws, p: &RelayParams, cmds: &Receiver<RelayOut>, queued: &AtomicUsize, post: &impl Fn(RelayIn) -> bool) -> (String, Option<u16>) {
    let mut pending = None;
    let end = session_loop(ws, p, cmds, queued, post, &mut pending);
    // A command taken while waiting idle must not be lost when the connection
    // ends before it was handled.
    match pending {
        Some(RelayOut::Shutdown) => ("shutdown".into(), None),
        Some(RelayOut::Reconnect { .. }) if end.0 != "shutdown" => ("reconnect".into(), None),
        Some(RelayOut::Frame { .. }) => {
            queued.fetch_sub(1, Ordering::Relaxed);
            end
        }
        _ => end,
    }
}

fn session_loop(
    mut ws: Ws,
    p: &RelayParams,
    cmds: &Receiver<RelayOut>,
    queued: &AtomicUsize,
    post: &impl Fn(RelayIn) -> bool,
    pending: &mut Option<RelayOut>,
) -> (String, Option<u16>) {
    // Idle waits: short while traffic flows, long when quiet (few wake-ups).
    let fast = Duration::from_millis(2);
    let slow = Duration::from_millis(25);
    if let Err(e) = tcp(&ws).set_nonblocking(true) {
        return (format!("nonblocking: {e}"), None);
    }
    let mut last_rx = Instant::now();
    let mut last_ping = Instant::now();
    let mut last_busy = Instant::now() - Duration::from_secs(5);
    let mut flushed = true;
    loop {
        let mut progress = false;
        match ws.read() {
            Ok(Message::Binary(b)) => {
                progress = true;
                last_rx = Instant::now();
                last_busy = last_rx;
                let n = *b.first().unwrap_or(&0) as usize;
                if b.len() > n {
                    let from = String::from_utf8_lossy(&b[1..1 + n]).into_owned();
                    if !post(RelayIn::Frame { from, data: b[1 + n..].to_vec() }) {
                        return ("shutdown".into(), None);
                    }
                }
            }
            Ok(Message::Text(t)) => {
                progress = true;
                last_rx = Instant::now();
                if t.as_str() != "pong" {
                    if let Some(ev) = parse_notice(t.as_str()) {
                        if !post(ev) {
                            return ("shutdown".into(), None);
                        }
                    }
                }
            }
            Ok(Message::Close(f)) => {
                let code = f.as_ref().map(|f| u16::from(f.code));
                let why = f.map(|f| f.reason.to_string()).unwrap_or_default();
                close_ws(&mut ws, None);
                return (format!("closed: {why}"), code);
            }
            Ok(_) => {
                progress = true;
                last_rx = Instant::now();
            }
            Err(e) if would_block(&e) => {}
            Err(e) => return (format!("read: {e}"), None),
        }
        if last_rx.elapsed() > p.t.relay_dead {
            return ("timeout".into(), None);
        }
        if last_ping.elapsed() > p.t.relay_keepalive {
            last_ping = Instant::now();
            if let Err(e) = ws.write(Message::text("ping")) {
                if !would_block(&e) {
                    return (format!("write: {e}"), None);
                }
            }
            flushed = false;
        }
        // Take new frames only once the previous ones left (bounded memory).
        if flushed {
            let mut n = 0;
            while n < 32 {
                match pending.take().map_or_else(|| cmds.try_recv(), Ok) {
                    Ok(RelayOut::Frame { to, data }) => {
                        queued.fetch_sub(1, Ordering::Relaxed);
                        let mut f = Vec::with_capacity(1 + to.len() + data.len());
                        f.push(to.len() as u8);
                        f.extend_from_slice(to.as_bytes());
                        f.extend_from_slice(&data);
                        if let Err(e) = ws.write(Message::binary(f)) {
                            if !would_block(&e) {
                                return (format!("write: {e}"), None);
                            }
                        }
                        n += 1;
                    }
                    Ok(RelayOut::Reconnect { .. }) => {
                        close_ws(&mut ws, Some(tungstenite::protocol::CloseFrame { code: CloseCode::Normal, reason: "".into() }));
                        return ("reconnect".into(), None);
                    }
                    Ok(RelayOut::Shutdown) | Err(TryRecvError::Disconnected) => {
                        close_ws(&mut ws, None);
                        return ("shutdown".into(), None);
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            if n > 0 {
                progress = true;
                last_busy = Instant::now();
                flushed = false;
            }
        }
        if !flushed {
            match ws.flush() {
                Ok(()) => {
                    flushed = true;
                    progress = true;
                }
                Err(e) if would_block(&e) => {}
                Err(e) => return (format!("write: {e}"), None),
            }
        }
        if !progress {
            let idle = if last_busy.elapsed() < Duration::from_secs(1) { fast } else { slow };
            if flushed && pending.is_none() {
                // Wake at once for a new frame instead of sleeping the whole wait.
                match cmds.recv_timeout(idle) {
                    Ok(c) => *pending = Some(c),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        close_ws(&mut ws, None);
                        return ("shutdown".into(), None);
                    }
                }
            } else {
                // Waiting for the socket to take what is buffered.
                std::thread::sleep(fast);
            }
        }
    }
}

fn parse_notice(t: &str) -> Option<RelayIn> {
    let v: serde_json::Value = serde_json::from_str(t).ok()?;
    let s = |k: &str| v[k].as_str().map(str::to_string);
    Some(match v["t"].as_str()? {
        "welcome" => RelayIn::Welcome {
            peers: v["peers"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        },
        "join" => RelayIn::Join(s("peer")?),
        "leave" => RelayIn::Leave(s("peer")?),
        "dup" => RelayIn::Duplicate,
        _ => RelayIn::Notice(t.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    /// Payload `i` of `len` bytes: a pattern that changes with the index and position.
    fn pattern(i: usize, len: usize) -> Vec<u8> {
        (0..len).map(|k| (i.wrapping_mul(131) ^ k.wrapping_mul(7) ^ (k >> 8)) as u8).collect()
    }

    /// A relay's message over the protocol's limit ends the connection
    /// instead of being buffered; one at the limit arrives.
    #[test]
    fn an_oversized_relay_message_is_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            for len in [MAX_MESSAGE, MAX_MESSAGE + 1] {
                let mut m = vec![0u8; len];
                m[0] = 3;
                // The client may drop the connection while the second is written.
                let _ = ws.send(Message::binary(m));
            }
            while ws.read().is_ok() {}
        });
        let p = RelayParams { url: format!("ws://127.0.0.1:{port}"), room: "r".into(), id: "me".into(), inst: "i".into(), t: Timeouts::default(), linger: false };
        let (tx, rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let client = std::thread::spawn(move || run(p, rx, Arc::new(AtomicUsize::new(0)), move |e| ev_tx.send(e).is_ok()));
        let mut frames = Vec::new();
        let why = loop {
            match ev_rx.recv_timeout(Duration::from_secs(20)).expect("an event") {
                RelayIn::Frame { data, .. } => frames.push(data.len()),
                RelayIn::Down { reason, .. } => break reason,
                _ => {}
            }
        };
        assert_eq!(frames, [MAX_MESSAGE - 4]);
        assert!(why.starts_with("read:") && why.contains("long"), "{why}");
        tx.send(RelayOut::Shutdown).unwrap();
        client.join().unwrap();
        server.join().unwrap();
    }

    /// Heavy traffic both ways while the server reads slowly, so the client's
    /// writes back up (would-block) while it keeps reading: every byte must
    /// arrive intact and the connection must stay up. Socket timeouts used as a
    /// poll lose or repeat bytes on Windows when they expire mid-transfer (the TLS stream to the relay broke under load).
    #[test]
    fn heavy_two_way_traffic_keeps_every_byte() {
        const N: usize = 300; // server -> client
        const M: usize = 300; // client -> server
        const LEN: usize = 60 * 1024;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (all_tx, all_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            ws.send(Message::text(r#"{"t":"welcome","you":"me","peers":["srv"]}"#)).unwrap();
            for i in 0..N {
                let mut f = vec![3u8];
                f.extend_from_slice(b"srv");
                f.extend_from_slice(&pattern(i, LEN));
                ws.send(Message::binary(f)).unwrap();
            }
            // Read slowly at first so the client's send buffer fills.
            let mut got = 0;
            while got < M {
                match ws.read().unwrap() {
                    Message::Binary(b) => {
                        assert_eq!(&b[..4], b"\x03srv", "frame {got}: bad header");
                        assert!(b[4..] == pattern(got + 1000, LEN)[..], "frame {got} from the client changed on the way");
                        got += 1;
                        if got < 20 {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                    Message::Text(_) | Message::Ping(_) | Message::Pong(_) => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
            // The socket stays until the client closes it: dropped here, the client
            // could read a reset before it was told to shut down.
            all_tx.send(()).unwrap();
            while ws.read().is_ok() {}
            got
        });
        let (ctx, crx) = mpsc::sync_channel(QUEUE);
        let (etx, erx) = mpsc::channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let params = RelayParams { url: format!("ws://127.0.0.1:{port}"), room: "0".repeat(32), id: "me".into(), inst: "i".into(), t: Timeouts::default(), linger: false };
        let q = queued.clone();
        let client = std::thread::spawn(move || run(params, crx, q, move |e| etx.send(e).is_ok()));
        let sender = {
            let queued = queued.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                for i in 0..M {
                    queued.fetch_add(1, Ordering::Relaxed);
                    ctx.send(RelayOut::Frame { to: "srv".into(), data: pattern(i + 1000, LEN) }).unwrap();
                }
            })
        };
        let mut got = 0;
        let deadline = Instant::now() + Duration::from_secs(60);
        while got < N {
            match erx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("timed out waiting for frames") {
                RelayIn::Frame { from, data } => {
                    assert_eq!(from, "srv");
                    assert!(data == pattern(got, LEN), "frame {got} from the server changed on the way");
                    got += 1;
                }
                RelayIn::Down { reason, code } => panic!("connection dropped after {got} frames: {reason} {code:?}"),
                _ => {}
            }
        }
        sender.join().unwrap();
        all_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("the server did not get every frame");
        ctx.send(RelayOut::Shutdown).unwrap();
        client.join().unwrap();
        assert_eq!(server.join().unwrap(), M);
        while let Ok(e) = erx.try_recv() {
            if let RelayIn::Down { reason, .. } = e {
                assert!(reason == "shutdown" || reason.starts_with("closed"), "dropped: {reason}");
            }
        }
    }

    /// Run `run` against `url`, collecting its events with their times.
    fn spawn_run(url: String, linger: bool, t: Timeouts) -> (mpsc::SyncSender<RelayOut>, mpsc::Receiver<(Instant, RelayIn)>, std::thread::JoinHandle<()>) {
        let (ctx, crx) = mpsc::sync_channel(QUEUE);
        let (etx, erx) = mpsc::channel();
        let params = RelayParams { url, room: "0".repeat(32), id: "me".into(), inst: "i".into(), t, linger };
        let h = std::thread::spawn(move || run(params, crx, Arc::new(AtomicUsize::new(0)), move |e| etx.send((Instant::now(), e)).is_ok()));
        (ctx, erx, h)
    }

    fn short_t() -> Timeouts {
        let ms = Duration::from_millis;
        Timeouts { connect: ms(500), reconnect_min: ms(20), reconnect_max: ms(100), linger_never_max: ms(800), ..Timeouts::default() }
    }

    /// The largest pause between two connection attempts (`Down` events) in `window`.
    fn max_gap(erx: &mpsc::Receiver<(Instant, RelayIn)>, window: Duration, want: impl Fn(&RelayIn) -> bool) -> (Duration, usize) {
        let end = Instant::now() + window;
        let (mut last, mut gap, mut n) = (None::<Instant>, Duration::ZERO, 0);
        while let Ok((at, e)) = erx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if want(&e) {
                n += 1;
                if let Some(l) = last {
                    gap = gap.max(at - l);
                }
                last = Some(at);
            }
        }
        (gap, n)
    }

    /// A relay the engine only stays on and that
    /// never said `welcome` is retried at growing intervals up to `linger_never_max`
    /// (5 minutes by default), a main relay or one that was up keeps `reconnect_max` (30 s).
    #[test]
    fn dead_lingering_relay_backs_off_to_the_longer_cap() {
        // A server that drops every connection at once (a refused connect takes about half a
        // second on Windows, which would blur the intervals).
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = stop.clone();
        let srv = std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                if l.accept().is_err() {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        let t = short_t();
        let (ctx, erx, h) = spawn_run(url.clone(), true, t.clone());
        let (gap, n) = max_gap(&erx, Duration::from_millis(4500), |e| matches!(e, RelayIn::Down { .. }));
        let _ = ctx.send(RelayOut::Shutdown);
        h.join().unwrap();
        // 20, 40, 80, 160, 320, 640, 800, 800 ms (±25% jitter): past the 100 ms of a main relay, up to the cap.
        assert!(gap >= Duration::from_millis(500), "the interval grew past reconnect_max: {gap:?} over {n} attempts");
        assert!(gap <= Duration::from_millis(1250), "and stops at linger_never_max: {gap:?}");
        // The same address as the main relay (or a lingering one that was up) keeps the short cap.
        let (ctx, erx, h) = spawn_run(url, false, t);
        let (gap, n) = max_gap(&erx, Duration::from_millis(3000), |e| matches!(e, RelayIn::Down { .. }));
        let _ = ctx.send(RelayOut::Shutdown);
        h.join().unwrap();
        assert!(gap <= Duration::from_millis(220), "a main relay is tried at most every reconnect_max: {gap:?} over {n} attempts");
        assert!(n > 15, "{n} attempts");
        stop.store(true, Ordering::Relaxed);
        srv.join().unwrap();
    }

    /// A lingering relay that said `welcome` once keeps the short cap after it drops,
    /// and one that comes alive after being dead is joined within the long cap.
    #[test]
    fn lingering_relay_that_was_up_keeps_the_short_cap_and_a_revived_one_joins_in_time() {
        let t = short_t();
        // Dead for a while, then alive: joined within linger_never_max (+ jitter).
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let url = format!("ws://127.0.0.1:{port}");
        let (ctx, erx, h) = spawn_run(url, true, t.clone());
        std::thread::sleep(Duration::from_millis(2500)); // the backoff reached its cap
        // The server: every connection gets a welcome and is closed at once.
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("the port is free again");
        let up_at = Instant::now();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = stop.clone();
        listener.set_nonblocking(true).unwrap();
        let srv = std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        s.set_nonblocking(false).unwrap();
                        if let Ok(mut ws) = tungstenite::accept(s) {
                            let _ = ws.send(Message::text(r#"{"t":"welcome","you":"me","peers":[]}"#));
                            let _ = ws.flush();
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        });
        let mut first = None;
        let mut welcomes = vec![];
        let end = Instant::now() + Duration::from_millis(5000);
        while let Ok((at, e)) = erx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if matches!(e, RelayIn::Welcome { .. }) {
                first.get_or_insert(at - up_at);
                welcomes.push(at);
            }
        }
        stop.store(true, Ordering::Relaxed);
        let _ = ctx.send(RelayOut::Shutdown);
        h.join().unwrap();
        srv.join().unwrap();
        let first = first.expect("joined after it came alive");
        assert!(first <= Duration::from_millis(1100), "joined within the long cap: {first:?}");
        // After the first welcome the cap is the short one: the later reconnects come fast.
        let gaps: Vec<Duration> = welcomes.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.len() >= 8, "{} welcomes", welcomes.len());
        assert!(gaps.iter().skip(1).all(|g| *g <= Duration::from_millis(400)), "a relay that was up keeps the short cap: {gaps:?}");
    }

    /// A relay that accepts every connection, says `error {why}` and closes it with `code`.
    fn closing_server(code: u16, why: &'static str) -> (String, Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = stop.clone();
        let h = std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((s, _)) => {
                        s.set_nonblocking(false).unwrap();
                        if let Ok(mut ws) = tungstenite::accept(s) {
                            let _ = ws.send(Message::text(format!(r#"{{"t":"error","why":"{why}"}}"#)));
                            let _ = ws.close(Some(tungstenite::protocol::CloseFrame { code: CloseCode::Library(code), reason: why.into() }));
                            let _ = ws.flush();
                            let _ = ws.read();
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        });
        (url, stop, h)
    }

    /// The gaps between the `Down { code }` events seen for `window`.
    fn down_gaps(erx: &mpsc::Receiver<(Instant, RelayIn)>, window: Duration, code: u16) -> Vec<Duration> {
        let end = Instant::now() + window;
        let mut at = vec![];
        while let Ok((t, e)) = erx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if matches!(e, RelayIn::Down { code: Some(c), .. } if c == code) {
                at.push(t);
            }
        }
        at.windows(2).map(|w| w[1] - w[0]).collect()
    }

    /// A room that stays full is tried at doubling intervals (reconnect_max, 2x, 4x, … up to
    /// `room_full_max`), each ±25%, instead of every `reconnect_max`.
    #[test]
    fn room_full_waits_double_up_to_the_cap_with_jitter() {
        let ms = Duration::from_millis;
        let t = Timeouts { reconnect_max: ms(100), room_full_max: ms(700), ..short_t() };
        // The pure rule: 100, 200, 400, 700, 700 …
        let mut w = t.reconnect_max;
        let mut seq = vec![];
        for _ in 0..5 {
            seq.push(w);
            w = next_full_wait(w, &t);
        }
        assert_eq!(seq, vec![ms(100), ms(200), ms(400), ms(700), ms(700)]);
        // 5 minutes when nothing else is said, and reconnect_max above the cap wins.
        let d = Timeouts::default();
        assert_eq!(next_full_wait(d.reconnect_max * 8, &d), ms(300_000));
        assert_eq!(next_full_wait(ms(300_000), &d), ms(300_000));
        assert_eq!(next_full_wait(ms(1000), &Timeouts { reconnect_max: ms(1000), room_full_max: ms(500), ..d }), ms(1000));
        // On the wire: the gaps between the closes grow, within the jitter.
        let (url, stop, srv) = closing_server(4008, "room full");
        let (ctx, erx, h) = spawn_run(url, false, t);
        let gaps = down_gaps(&erx, ms(2600), 4008);
        let _ = ctx.send(RelayOut::Shutdown);
        h.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        srv.join().unwrap();
        assert!(gaps.len() >= 4, "{gaps:?}");
        let slack = ms(60);
        for (g, base) in gaps.iter().zip([100u64, 200, 400, 700]) {
            let base = ms(base);
            assert!(*g >= base.mul_f64(0.75) && *g <= base.mul_f64(1.25) + slack, "gap {g:?} for a wait of {base:?}: {gaps:?}");
        }
    }

    /// The 4030 wait (10 x reconnect_max) is spread by ±25% too: a room of devices closed at once
    /// does not come back at the same moment. 4031 keeps its fixed wait.
    #[test]
    fn daily_cap_wait_has_jitter() {
        let ms = Duration::from_millis;
        for r in 0..=255u8 {
            let j = jitter_with(ms(1000), r);
            assert!(j >= ms(750) && j < ms(1250), "{j:?}");
        }
        assert!(jitter_with(ms(1000), 0) <= ms(751) && jitter_with(ms(1000), 255) >= ms(1247));
        let t = Timeouts { reconnect_max: ms(40), ..short_t() };
        let (url, stop, srv) = closing_server(4030, "daily cap");
        let (ctx, erx, h) = spawn_run(url, false, t);
        let gaps = down_gaps(&erx, ms(3200), 4030);
        let _ = ctx.send(RelayOut::Shutdown);
        h.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        srv.join().unwrap();
        assert!(gaps.len() >= 4, "{gaps:?}");
        let slack = ms(60);
        for g in &gaps {
            assert!(*g >= ms(300) && *g <= ms(500) + slack, "gap {g:?} for a wait of 400 ms +-25%: {gaps:?}");
        }
        assert!(gaps.iter().any(|g| *g != gaps[0] && g.abs_diff(gaps[0]) > ms(2)), "the waits are not all the same: {gaps:?}");
    }

    /// A 4000 does not stop the relay thread. It waits `replaced_wait`, twice as long
    /// after each further one up to `replaced_max`, and comes back.
    #[test]
    fn replaced_comes_back_at_doubling_intervals() {
        let ms = Duration::from_millis;
        let d = Timeouts::default();
        assert_eq!((d.replaced_wait, d.replaced_max), (ms(300_000), ms(1_800_000)), "5 minutes, up to half an hour");
        let t = Timeouts { replaced_wait: ms(100), replaced_max: ms(400), ..short_t() };
        let (url, stop, srv) = closing_server(4000, "replaced");
        let (ctx, erx, h) = spawn_run(url, false, t);
        let gaps = down_gaps(&erx, ms(2200), 4000);
        let _ = ctx.send(RelayOut::Shutdown);
        h.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        srv.join().unwrap();
        assert!(gaps.len() >= 4, "{gaps:?}");
        let slack = ms(60);
        for (g, base) in gaps.iter().zip([100u64, 200, 400, 400]) {
            let base = ms(base);
            assert!(*g >= base.mul_f64(0.75) && *g <= base.mul_f64(1.25) + slack, "gap {g:?} for a wait of {base:?}: {gaps:?}");
        }
    }

    /// Two connections with one id and instance (a cloned machine) take it from each
    /// other, ever more slowly. One of the two is waiting at any time, so the swaps are as far
    /// apart as the waits, and holding the id for the other's wait is not a fresh start.
    #[test]
    fn two_copies_of_one_instance_do_not_ping_pong() {
        let ms = Duration::from_millis;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = stop.clone();
        // The relay's rule for the same instance (§1.4): the newcomer is admitted, the old socket closed 4000.
        let srv = std::thread::spawn(move || {
            let mut cur: Option<WebSocket<TcpStream>> = None;
            let mut at = vec![];
            while !st.load(Ordering::Relaxed) {
                let Ok((s, _)) = l.accept() else {
                    std::thread::sleep(ms(2));
                    continue;
                };
                s.set_nonblocking(false).unwrap();
                s.set_read_timeout(Some(ms(200))).unwrap();
                let Ok(mut ws) = tungstenite::accept(s) else { continue };
                at.push(Instant::now());
                if let Some(mut old) = cur.take() {
                    let _ = old.close(Some(tungstenite::protocol::CloseFrame { code: CloseCode::Library(4000), reason: "replaced".into() }));
                    let _ = old.flush();
                    let _ = old.read();
                }
                let _ = ws.send(Message::text(r#"{"t":"welcome","you":"me","peers":[]}"#));
                cur = Some(ws);
            }
            at
        });
        let t = Timeouts { replaced_wait: ms(200), replaced_max: ms(800), ..short_t() };
        let a = spawn_run(url.clone(), false, t.clone());
        let b = spawn_run(url, false, t);
        std::thread::sleep(ms(6000));
        for (ctx, _, h) in [a, b] {
            let _ = ctx.send(RelayOut::Shutdown);
            h.join().unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        let at = srv.join().unwrap();
        // Waits of 200, 200, 400, 400, 800, 800 … ms (±25%): 14 connections at the most. A fixed
        // 200 ms would make about 30.
        assert!((6..=14).contains(&at.len()), "{} connections", at.len());
        let gaps: Vec<Duration> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().skip(5).all(|g| *g >= ms(550)), "and stay at replaced_max: {gaps:?}");
    }
}
