//! Pairing rooms on two relays: the offering device
//! puts the same code into a room on each relay; the single-use rule is one state across both,
//! so of two devices, one in each room, only the first is served, and the rooms are left when
//! the offer ends. The relays are in-process mocks of the relay protocol (docs/PROTOCOL.md §1).
#![allow(dead_code, unused_imports)]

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

use gleanash_net::keys::{format_code, new_code};
use gleanash_net::pairing::{self, Bundle, PairConfig, PairError};

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn bundle() -> Bundle {
    Bundle { lib: "lib-1".into(), relay: "ws://r2".into(), salt: "s".into(), iter: 1, wrapped_dk: "w".into(), extra: Default::default() }
}

/// A fast pairing setup (a small PBKDF2 count; the relay mock answers at once).
fn cfg(relay: &str, kind: &str) -> PairConfig {
    let mut c = PairConfig::new(relay, kind, kind);
    c.iter = 1000;
    c.absent_grace = Duration::from_millis(600);
    c.join_timeout = Duration::from_secs(20);
    c
}

#[test]
fn a_code_typed_on_either_relay_finds_the_offer_and_the_offer_leaves_both() {
    let (r1, r2) = (Mock::start(), Mock::start());
    for (n, join_on) in [(1, &r1), (2, &r2)] {
        let code = new_code();
        let offer = pairing::offer_rooms(cfg(&r2.url, "desktop"), &[r1.url.clone()], bundle(), &code, None).unwrap();
        let b = pairing::join(cfg(&join_on.url, "web"), &code).unwrap_or_else(|e| panic!("join {n}: {e:?}"));
        assert_eq!(b.lib, "lib-1");
        let j = offer.wait(Duration::from_secs(10)).expect("the offer ends").expect("and served");
        assert_eq!(j.kind, "web");
        // Both rooms are empty again: the same code finds nobody on either relay.
        for r in [&r1, &r2] {
            assert_eq!(pairing::join(cfg(&r.url, "web"), &code).unwrap_err(), PairError::NoOffer, "left the room on {}", r.url);
        }
    }
}

#[test]
fn one_use_holds_across_the_two_rooms() {
    let (r1, r2) = (Mock::start(), Mock::start());
    let code = new_code();
    let offer = pairing::offer_rooms(cfg(&r2.url, "desktop"), &[r1.url.clone()], bundle(), &code, None).unwrap();
    // Two raw joiners, one per room. The first says hello and takes the bundle but does not confirm yet.
    let secrets = RoomSecrets::from_pairing_code(&code, 1000);
    let joiner = |relay: &str, dev: &str| -> Net<Value> {
        let mut c = Config::new(relay, secrets.clone(), &format!("pair-{dev}"), "web");
        c.peer_id = Some(format!("p{dev}"));
        c.direct = false;
        c.stun = None;
        Net::connect(c).unwrap()
    };
    let (a, b) = (joiner(&r1.url, "a"), joiner(&r2.url, "b"));
    let hello = |n: &Net<Value>| -> String {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < end, "no peer in the room");
            if let Some(Event::PeerUp { peer, .. }) = n.recv(Duration::from_millis(100)) {
                n.send(&peer, &json!({"t":"pair_hello","kind":"web","name":"x"})).unwrap();
                return peer;
            }
        }
    };
    let next = |n: &Net<Value>, t: &str| -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < end, "no {t}");
            if let Some(Event::Message { msg, .. }) = n.recv(Duration::from_millis(100)) {
                if msg["t"] == t {
                    return msg;
                }
            }
        }
    };
    let pa = hello(&a);
    assert_eq!(next(&a, "pair_bundle")["lib"], "lib-1", "the first device, in the build relay's room, is served");
    // The second device, in the library relay's room, is refused while the first is being served ...
    let pb = hello(&b);
    assert_eq!(next(&b, "pair_refused")["why"], "used", "refused in the other room");
    // ... and is not served after the first confirmed either (the code is used up).
    a.send(&pa, &json!({"t":"pair_done"})).unwrap();
    next(&a, "pair_bye");
    let j = offer.wait(Duration::from_secs(10)).expect("done").expect("served");
    assert_eq!(j.name, "x");
    let _ = pb;
    a.shutdown();
    b.shutdown();
}

#[test]
fn a_second_relay_that_is_down_is_no_failure_and_is_reported() {
    let r2 = Mock::start();
    let code = new_code();
    // Port 1 accepts nothing: that room never comes up. The offer works in the first relay's room alone
    // and says the extra room is down once `relay_wait` has passed.
    let mut c = cfg(&r2.url, "desktop");
    c.relay_wait = Duration::from_secs(1);
    let t0 = Instant::now();
    let offer = pairing::offer_rooms(c, &["ws://127.0.0.1:1".to_string()], bundle(), &code, None).unwrap();
    assert!(t0.elapsed() < Duration::from_secs(5), "the code is not held back for long");
    wait("the extra room is reported down", 10, || offer.extra_down());
    let b = pairing::join(cfg(&r2.url, "web"), &code).unwrap();
    assert_eq!(b.lib, "lib-1");
    offer.wait(Duration::from_secs(10)).expect("done").expect("served");
    assert_eq!(format_code(&code).len(), 14);
}

#[test]
fn an_extra_room_that_is_up_is_not_reported_down() {
    let (r1, r2) = (Mock::start(), Mock::start());
    let mut c = cfg(&r2.url, "desktop");
    c.relay_wait = Duration::from_secs(1);
    let offer = pairing::offer_rooms(c, &[r1.url.clone()], bundle(), &new_code(), None).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!offer.extra_down());
}

#[test]
fn the_first_relay_down_fails_the_offer_as_relay_down() {
    let r1 = Mock::start();
    let mut c = cfg("ws://127.0.0.1:1", "desktop");
    c.relay_wait = Duration::from_secs(1);
    let e = pairing::offer_rooms(c, &[r1.url.clone()], bundle(), &new_code(), None).err();
    assert_eq!(e, Some(PairError::RelayDown), "no room on the library's relay: the offer fails (the other room alone would not find the library's devices)");
}

#[test]
fn a_joiner_gives_up_on_a_relay_that_is_down_as_relay_down() {
    let mut c = cfg("ws://127.0.0.1:1", "web");
    c.relay_wait = Duration::from_secs(1);
    let t0 = Instant::now();
    assert_eq!(pairing::join(c, &new_code()).unwrap_err(), PairError::RelayDown);
    assert!(t0.elapsed() < Duration::from_secs(8), "quickly, not after the 60 s of NotFound");
}

/// A re-pair's key proof covers the session (docs/PROTOCOL.md §9.4): the offering device hands
/// its membership step the same room and peer ids the new device binds to, whatever the
/// hello itself claimed.
#[test]
fn both_sides_name_the_same_session() {
    let r = Mock::start();
    let code = new_code();
    let seen: Arc<Mutex<Option<Value>>> = Arc::default();
    let s = seen.clone();
    let member: pairing::MemberFn = Arc::new(move |hello: &Value| {
        *s.lock().unwrap() = Some(hello.clone());
        Ok(Default::default())
    });
    let offer = pairing::offer_member(cfg(&r.url, "desktop"), bundle(), &code, Some(member)).unwrap();
    let forged = [("session".to_string(), json!({"room":"x","offer":"y","join":"z"}))].into_iter().collect();
    let bound: Mutex<Option<pairing::PairSession>> = Mutex::new(None);
    pairing::join_bound(cfg(&r.url, "web"), &code, forged, |s| {
        *bound.lock().unwrap() = Some(s.clone());
        [("proof".to_string(), json!(s.offer))].into_iter().collect()
    })
    .unwrap();
    offer.wait(Duration::from_secs(10)).expect("done").expect("served");
    let hello = seen.lock().unwrap().clone().expect("the membership step ran");
    let bound = bound.lock().unwrap().clone().expect("the new device bound its hello");
    assert_eq!(hello["session"], serde_json::to_value(&bound).unwrap());
    assert_eq!(hello["proof"], json!(bound.offer), "the bound fields travel in the hello");
    assert_eq!(bound.room, RoomSecrets::from_pairing_code(&code, 1000).room);
    assert_ne!(bound.offer, bound.join);
}

/// A membership step that refuses: the new device hears it at once, not after its long wait.
#[test]
fn a_refused_device_is_told() {
    let r = Mock::start();
    let code = new_code();
    let member: pairing::MemberFn = Arc::new(|_: &Value| Err("no".into()));
    let offer = pairing::offer_member(cfg(&r.url, "desktop"), bundle(), &code, Some(member)).unwrap();
    let e = pairing::join(cfg(&r.url, "web"), &code).unwrap_err();
    assert_eq!(e, PairError::Protocol("the offering device refused this device".into()));
    assert_eq!(offer.wait(Duration::from_secs(10)).expect("the offer ends"), Err(PairError::Protocol("no".into())));
}
