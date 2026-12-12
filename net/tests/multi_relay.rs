//! Staying on several relays (docs/PROTOCOL.md §13):
//! one room on more than one relay, one session per peer, the session
//! carried by the first relay that lists the peer and handed over without loss
//! or duplication when that changes. The relays here are in-process mocks of
//! the relay protocol (§1) that also count the frames they forward.

use gleanash_net::handshake::{FIN, INIT, RESP};
use gleanash_net::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::handshake::server::{Request, Response};
use tungstenite::Message;

type Room = HashMap<String, (u64, Sender<Message>)>;

struct Mock {
    url: String,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Handshake frames and other frames forwarded so far.
    hs: Arc<AtomicUsize>,
    sess: Arc<AtomicUsize>,
}

impl Mock {
    fn start() -> Mock {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port());
        let m = Mock { url, paused: Arc::new(AtomicBool::new(false)), stop: Arc::new(AtomicBool::new(false)), hs: Arc::new(AtomicUsize::new(0)), sess: Arc::new(AtomicUsize::new(0)) };
        let (paused, stop, hs, sess) = (m.paused.clone(), m.stop.clone(), m.hs.clone(), m.sess.clone());
        std::thread::spawn(move || {
            let rooms: Arc<Mutex<HashMap<String, Room>>> = Arc::default();
            let mut serial = 0u64;
            while !stop.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((s, _)) => {
                        if paused.load(Ordering::Relaxed) {
                            continue; // dropped: the client's handshake fails
                        }
                        serial += 1;
                        let (rooms, stop, hs, sess) = (rooms.clone(), stop.clone(), hs.clone(), sess.clone());
                        std::thread::spawn(move || conn(s, serial, rooms, stop, hs, sess));
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(2)),
                    Err(_) => break,
                }
            }
        });
        m
    }
    fn counts(&self) -> (usize, usize) {
        (self.hs.load(Ordering::Relaxed), self.sess.load(Ordering::Relaxed))
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn conn(s: std::net::TcpStream, serial: u64, rooms: Arc<Mutex<HashMap<String, Room>>>, stop: Arc<AtomicBool>, hs: Arc<AtomicUsize>, sess: Arc<AtomicUsize>) {
    let mut path = String::new();
    let Ok(mut ws) = tungstenite::accept_hdr(s, |req: &Request, resp: Response| {
        path = req.uri().to_string();
        Ok(resp)
    }) else {
        return;
    };
    let (p, q) = path.split_once('?').unwrap_or((&path, ""));
    let room = p.rsplit('/').next().unwrap_or("").to_string();
    let id = q.split('&').find_map(|kv| kv.strip_prefix("id=")).unwrap_or("").to_string();
    let (otx, orx) = channel::<Message>();
    let text = |v: Value| Message::text(v.to_string());
    {
        let mut all = rooms.lock().unwrap();
        let r = all.entry(room.clone()).or_default();
        let others: Vec<String> = r.keys().filter(|k| **k != id).cloned().collect();
        let _ = ws.write(text(json!({"t":"welcome","you":id,"peers":others})));
        for (k, (_, tx)) in r.iter() {
            if *k != id {
                let _ = tx.send(text(json!({"t":"join","peer":id})));
            }
        }
        r.insert(id.clone(), (serial, otx));
    }
    ws.get_ref().set_nonblocking(true).unwrap();
    let mut flushed = false; // the welcome is waiting
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match ws.read() {
            Ok(Message::Binary(b)) => {
                let n = b[0] as usize;
                let (to, data) = (String::from_utf8_lossy(&b[1..1 + n]).to_string(), &b[1 + n..]);
                if matches!(data.first(), Some(&INIT) | Some(&RESP) | Some(&FIN)) {
                    hs.fetch_add(1, Ordering::Relaxed);
                } else {
                    sess.fetch_add(1, Ordering::Relaxed);
                }
                let mut f = vec![id.len() as u8];
                f.extend_from_slice(id.as_bytes());
                f.extend_from_slice(data);
                if let Some((_, tx)) = rooms.lock().unwrap().get(&room).and_then(|r| r.get(&to)) {
                    let _ = tx.send(Message::binary(f));
                }
            }
            Ok(Message::Text(t)) if t.as_str() == "ping" => {
                let _ = ws.write(Message::text("pong"));
                flushed = false;
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        while let Ok(m) = orx.try_recv() {
            let _ = ws.write(m);
            flushed = false;
        }
        if !flushed {
            flushed = ws.flush().is_ok();
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut all = rooms.lock().unwrap();
    if let Some(r) = all.get_mut(&room) {
        if r.get(&id).is_some_and(|(s, _)| *s == serial) {
            r.remove(&id);
            for (_, tx) in r.values() {
                let _ = tx.send(text(json!({"t":"leave","peer":id})));
            }
        }
    }
}

fn timeouts() -> Timeouts {
    let ms = Duration::from_millis;
    Timeouts { join_wait: ms(300), leave_grace: ms(500), reconnect_min: ms(50), reconnect_max: ms(200), handshake: ms(1000), ..Timeouts::default() }
}

/// A `Net` with a thread that records what it sees.
struct Probe {
    net: Arc<Net<Value>>,
    ups: Arc<AtomicUsize>,
    downs: Arc<AtomicUsize>,
    got: Arc<Mutex<Vec<u64>>>,
    peer: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
}

impl Probe {
    fn start(device: &str, relay: &str, linger: &[&str]) -> Probe {
        let secrets = RoomSecrets::from_dk(&[7u8; 32]);
        let mut cfg = Config::new(relay, secrets, device, "desktop");
        cfg.relay_linger = linger.iter().map(|s| s.to_string()).collect();
        cfg.direct = false;
        cfg.stun = None;
        cfg.timeouts = timeouts();
        let net = Arc::new(Net::<Value>::connect(cfg).unwrap());
        let p = Probe { net: net.clone(), ups: Arc::default(), downs: Arc::default(), got: Arc::default(), peer: Arc::default(), stop: Arc::default() };
        let (ups, downs, got, peer, stop) = (p.ups.clone(), p.downs.clone(), p.got.clone(), p.peer.clone(), p.stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match net.recv(Duration::from_millis(20)) {
                    Some(Event::PeerUp { peer: id, .. }) => {
                        ups.fetch_add(1, Ordering::Relaxed);
                        *peer.lock().unwrap() = Some(id);
                    }
                    Some(Event::PeerDown { .. }) => {
                        downs.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(Event::Message { msg, .. }) => got.lock().unwrap().push(msg["n"].as_u64().unwrap()),
                    _ => {}
                }
            }
        });
        p
    }
    fn ups(&self) -> usize {
        self.ups.load(Ordering::Relaxed)
    }
    fn downs(&self) -> usize {
        self.downs.load(Ordering::Relaxed)
    }
    fn peer(&self) -> Option<String> {
        self.peer.lock().unwrap().clone()
    }
    fn send(&self, n: u64) {
        let id = self.peer().expect("no peer yet");
        self.net.send(&id, &json!({ "n": n })).unwrap();
    }
    fn got(&self) -> Vec<u64> {
        self.got.lock().unwrap().clone()
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn peers_on(p: &Probe) -> Vec<usize> {
    p.net.relay_info().iter().map(|r| r.peers).collect()
}

/// Both devices are on both relays: one session, opened on the first relay
/// (handshakes never cross the second), all traffic on the first, nothing
/// lost or doubled.
#[test]
fn one_session_when_both_relays_list_the_peer() {
    let (r1, r2) = (Mock::start(), Mock::start());
    let a = Probe::start("dev-a", &r1.url, &[&r2.url]);
    wait("A on both relays", 10, || a.net.relay_info().len() == 2 && a.net.relay_info().iter().all(|r| r.up));
    let b = Probe::start("dev-b", &r1.url, &[&r2.url]);
    wait("both see each other", 10, || a.ups() == 1 && b.ups() == 1);
    wait("both relays list the peer", 10, || peers_on(&a) == [1, 1] && peers_on(&b) == [1, 1]);
    assert_eq!(a.net.relay_info().iter().map(|r| (r.url.clone(), r.main)).collect::<Vec<_>>(), vec![(r1.url.clone(), true), (r2.url.clone(), false)]);
    for i in 0..100 {
        a.send(i);
        b.send(1000 + i);
    }
    wait("100 messages each way", 10, || a.got().len() == 100 && b.got().len() == 100);
    assert_eq!(b.got(), (0..100).collect::<Vec<_>>());
    assert_eq!(a.got(), (1000..1100).collect::<Vec<_>>());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((a.ups(), a.downs(), b.ups(), b.downs()), (1, 0, 1, 0), "one session, never replaced");
    assert_eq!(a.net.peers().len(), 1);
    let (h1, s1) = r1.counts();
    let (h2, s2) = r2.counts();
    assert!(h1 >= 3 && s1 > 0, "the handshake and the traffic went through the first relay: {h1} {s1}");
    assert_eq!((h2, s2), (0, 0), "nothing crossed the second relay");
}

/// Both devices start with their main relay (R2) out of reach and meet on the
/// old one (R1). When R2 comes up the session moves to it under steady traffic
/// both ways; then B leaves R1 altogether. Every message arrives once, in
/// order, and neither side sees the peer go down.
#[test]
fn session_moves_to_the_main_relay_without_loss() {
    let (r1, r2) = (Mock::start(), Mock::start());
    r2.paused.store(true, Ordering::Relaxed);
    let a = Probe::start("dev-a", &r2.url, &[&r1.url]);
    let b = Probe::start("dev-b", &r2.url, &[&r1.url]);
    wait("met on the old relay", 20, || a.ups() == 1 && b.ups() == 1);
    assert!(r2.counts() == (0, 0) && r1.counts().0 >= 3);
    const N: u64 = 600;
    let (an, bn) = (a.net.clone(), b.net.clone());
    let (ap, bp) = (a.peer().unwrap(), b.peer().unwrap());
    let sender = |net: Arc<Net<Value>>, to: String, base: u64| {
        std::thread::spawn(move || {
            for i in 0..N {
                net.send(&to, &json!({ "n": base + i })).unwrap();
                std::thread::sleep(Duration::from_millis(3));
            }
        })
    };
    let (t1, t2) = (sender(an, ap, 0), sender(bn, bp, 10_000));
    std::thread::sleep(Duration::from_millis(300));
    let before = r1.counts().1;
    assert!(before > 0);
    r2.paused.store(false, Ordering::Relaxed);
    wait("both on R2 as well", 20, || peers_on(&a) == [1, 1] && peers_on(&b) == [1, 1]);
    wait("traffic through R2", 20, || r2.counts().1 > 0);
    // B leaves the old relay: A still has it through R2.
    b.net.set_linger_relays(vec![]);
    wait("B left R1", 20, || b.net.relay_info().len() == 1 && peers_on(&a)[1] == 0);
    t1.join().unwrap();
    t2.join().unwrap();
    wait("everything delivered", 30, || a.got().len() == N as usize && b.got().len() == N as usize);
    assert_eq!(b.got(), (0..N).collect::<Vec<_>>(), "A to B: once, in order");
    assert_eq!(a.got(), (10_000..10_000 + N).collect::<Vec<_>>(), "B to A: once, in order");
    assert_eq!((a.ups(), a.downs(), b.ups(), b.downs()), (1, 0, 1, 0), "the session carried over");
    let settled = r1.counts().1;
    for i in 0..20 {
        a.send(N + i);
    }
    wait("more after the move", 10, || b.got().len() == N as usize + 20);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r1.counts().1, settled, "R1 carries nothing once B left it");
}

/// A peer that is only on an old relay is met there; leaving that relay ends
/// the session with it (after the leave grace) and staying again brings it back.
#[test]
fn leaving_an_old_relay_ends_the_sessions_only_there() {
    let (r1, r2) = (Mock::start(), Mock::start());
    let a = Probe::start("dev-a", &r2.url, &[&r1.url]);
    let c = Probe::start("dev-c", &r1.url, &[]);
    let d = Probe::start("dev-d", &r2.url, &[]);
    wait("A met C (on R1) and D (on R2)", 20, || a.ups() == 2 && c.ups() == 1 && d.ups() == 1);
    a.net.set_linger_relays(vec![]);
    wait("C lost A", 20, || c.downs() == 1);
    wait("A lost C", 20, || a.downs() == 1);
    assert_eq!(a.net.relay_info().len(), 1);
    assert_eq!(a.net.peers().len(), 1, "D, on the main relay, stays");
    assert_eq!(d.downs(), 0);
    a.net.set_linger_relays(vec![r1.url.clone(), r1.url.clone(), r2.url.clone(), "nonsense".into()]);
    wait("met C again", 20, || a.ups() == 3 && c.ups() == 2);
    assert_eq!(a.net.relay_info().len(), 2, "duplicates, the main relay and bad addresses are not joined");
}

/// A relay the engine only stays on and that never
/// said `welcome` is tried far less often than the main relay (its reconnect cap is
/// `linger_never_max`); the main relay and a lingering one that was up keep `reconnect_max`.
#[test]
fn dead_lingering_relay_is_tried_rarely_a_main_relay_is_not() {
    // A server that drops every connection at once; it counts the attempts.
    fn dropper() -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port());
        let (n, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (n2, st) = (n.clone(), stop.clone());
        std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok(_) => {
                        n2.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        });
        (url, n, stop)
    }
    let start = |relay: &str, linger: &[&str]| {
        let mut cfg = Config::new(relay, RoomSecrets::from_dk(&[7u8; 32]), "dev", "desktop");
        cfg.relay_linger = linger.iter().map(|s| s.to_string()).collect();
        cfg.direct = false;
        cfg.stun = None;
        cfg.timeouts = Timeouts { linger_never_max: Duration::from_millis(1000), ..timeouts() };
        Net::<Value>::connect(cfg).unwrap()
    };
    let live = Mock::start();
    let (dead_a, n_linger, stop_a) = dropper();
    let (dead_b, n_main, stop_b) = dropper();
    // 1. Main relay alive, the dead one is only stayed on.
    let a = start(&live.url, &[&dead_a]);
    // 2. The dead one is the main relay.
    let b = start(&dead_b, &[]);
    std::thread::sleep(Duration::from_millis(3500));
    let (linger, main) = (n_linger.load(Ordering::Relaxed), n_main.load(Ordering::Relaxed));
    // reconnect_max is 200 ms and linger_never_max 1 s: 20+ attempts against 8 or so.
    assert!(main >= 14, "the main relay is tried every 200 ms at most: {main}");
    assert!(linger <= 11 && linger * 2 < main, "a never-welcomed lingering relay backs off to its longer cap: {linger} attempts (main: {main})");
    let info = a.relay_info();
    assert!(info[0].main && info[0].up && info[0].welcomed, "{info:?}");
    assert!(!info[1].main && !info[1].up && !info[1].welcomed, "{info:?}");
    drop((a, b));
    stop_a.store(true, Ordering::Relaxed);
    stop_b.store(true, Ordering::Relaxed);
}
