//! A relay that turns this device away because of a limit of the room (close 4008 "room full",
//! 4030 "daily cap") shows it in `Net::relay_info()` (`cap`), so the apps can say why they are offline.
//! A `welcome` ends a 4008; any other close ends either.

use gleanash_net::*;
use serde_json::Value;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::Message;

/// A relay for one device: closes every connection with `code` (0: says `welcome` and stays).
struct Closer {
    url: String,
    code: Arc<AtomicU16>,
    stop: Arc<AtomicBool>,
}

impl Closer {
    fn start(code: u16) -> Closer {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let c = Closer { url: format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port()), code: Arc::new(AtomicU16::new(code)), stop: Arc::default() };
        let (code, stop) = (c.code.clone(), c.stop.clone());
        std::thread::spawn(move || {
            let mut held = vec![];
            while !stop.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((s, _)) => {
                        s.set_nonblocking(false).unwrap();
                        let Ok(mut ws) = tungstenite::accept(s) else { continue };
                        match code.load(Ordering::Relaxed) {
                            0 => {
                                let _ = ws.send(Message::text(r#"{"t":"welcome","you":"me","peers":[]}"#));
                                held.push(ws);
                            }
                            c => {
                                let _ = ws.send(Message::text(r#"{"t":"error","why":"limit"}"#));
                                let _ = ws.close(Some(tungstenite::protocol::CloseFrame { code: CloseCode::Library(c), reason: "limit".into() }));
                                let _ = ws.flush();
                                let _ = ws.read();
                            }
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(2)),
                    Err(_) => break,
                }
            }
        });
        c
    }
}

fn start(relay: &str) -> Net<Value> {
    let mut cfg = Config::new(relay, RoomSecrets::from_dk(&[9u8; 32]), "dev", "desktop");
    cfg.direct = false;
    cfg.stun = None;
    let ms = Duration::from_millis;
    cfg.timeouts = Timeouts { reconnect_min: ms(20), reconnect_max: ms(60), room_full_max: ms(120), ..Timeouts::default() };
    Net::<Value>::connect(cfg).unwrap()
}

fn wait_for(net: &Net<Value>, what: &str, ok: impl Fn(&RelayInfo) -> bool) -> RelayInfo {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = net.recv(Duration::from_millis(10));
        if let Some(r) = net.relay_info().into_iter().next().filter(|r| ok(r)) {
            return r;
        }
        assert!(Instant::now() < end, "timed out: {what}: {:?}", net.relay_info());
    }
}

#[test]
fn room_full_is_visible_until_the_relay_says_welcome() {
    let r = Closer::start(4008);
    let net = start(&r.url);
    let before = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let i = wait_for(&net, "cap 4008", |i| i.cap.is_some());
    let cap = i.cap.unwrap();
    assert_eq!(cap.code, 4008);
    assert!(cap.at_ms >= before - 1000 && !i.welcomed);
    // Room has space again: the next try is welcomed and the notice goes.
    r.code.store(0, Ordering::Relaxed);
    let i = wait_for(&net, "welcomed", |i| i.welcomed);
    assert!(i.cap.is_none(), "{i:?}");
    net.shutdown();
    r.stop.store(true, Ordering::Relaxed);
}

#[test]
fn daily_cap_is_visible_and_another_close_ends_it() {
    let r = Closer::start(4030);
    let net = start(&r.url);
    assert_eq!(wait_for(&net, "cap 4030", |i| i.cap.is_some()).cap.unwrap().code, 4030);
    // A close for another reason (1011 here) is not a limit of the room.
    r.code.store(1011, Ordering::Relaxed);
    let i = wait_for(&net, "cap gone after another close", |i| i.cap.is_none() && !i.up);
    assert!(!i.welcomed);
    net.shutdown();
    r.stop.store(true, Ordering::Relaxed);
}
