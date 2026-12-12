//! Adding a device (DESIGN §5.2, docs/PROTOCOL.md §9). The existing device
//! shows a 12-character code; both devices stretch it (PBKDF2) into a
//! temporary room id and PSK, meet there, run the normal authenticated
//! handshake, and the existing device sends the library bundle (whose data
//! key is still wrapped by the library password). One use, 10 minutes.

use crate::keys::{format_code, hex, new_code, normalize_code, random, RoomSecrets, PAIR_ITER};
use crate::{Config, Event, Net, NetError, Timeouts};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What a new device needs to open the library (plus the password).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bundle {
    pub lib: String,
    /// Relay origin of the library room.
    pub relay: String,
    /// Password stretch parameters and the wrapped data key (as stored today).
    pub salt: String,
    pub iter: u32,
    pub wrapped_dk: String,
    /// Anything else the app wants to hand over (e.g. the sealed library name).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// What names one pairing session: the code's room and the two random relay
/// peer ids in it. Both sides know the same three values; a re-pair's key
/// proof is made over them (docs/PROTOCOL.md §9.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairSession {
    pub room: String,
    /// The offering device's peer id.
    pub offer: String,
    /// The new device's peer id.
    pub join: String,
}

/// Membership in pairing (§13.7, docs/PROTOCOL.md §9.4): given the new
/// device's `pair_hello` (its public keys `sign` / `rk`, and for a re-pair
/// `repair: true` with its `chain` and `proof`; `session` is the
/// [`PairSession`] as this side sees it, whatever the other side sent), the
/// fields to add to the bundle: its certificate for the current epoch (or an
/// admission), the documents on the path, the forward links. Err: refuse
/// (`pair_refused`, why "member").
pub type MemberFn = std::sync::Arc<dyn Fn(&Value) -> Result<serde_json::Map<String, Value>, String> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    /// What the new device said it is (unverified labels, for the UI).
    pub kind: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    BadCode,
    /// The code's 10 minutes are over.
    Expired,
    /// No device is offering this code: the relay said the code's room
    /// stayed empty (a wrong, expired or already used code). Quick.
    NoOffer,
    /// A device was in the code's room but never answered (60 s).
    NotFound,
    /// The code was already used.
    Used,
    /// Several devices without the right key tried the room.
    TooManyAttempts,
    Cancelled,
    /// The relay never said `welcome` within [`PairConfig::relay_wait`] (down, or not reachable
    /// from here): neither a wrong code nor an absent device.
    RelayDown,
    Protocol(String),
    Net(NetError),
}

#[derive(Clone, Debug)]
pub struct PairConfig {
    pub relay: String,
    /// This device: "desktop" / "web", and a name to show on the other side.
    pub kind: String,
    pub name: String,
    pub expiry: Duration,
    /// How long a joiner looks for the offering device.
    pub join_timeout: Duration,
    /// How long the code's room may stay empty (as the relay says) before a
    /// joiner gives up with [`PairError::NoOffer`]: room for the offering
    /// device to arrive slightly later than the joiner.
    pub absent_grace: Duration,
    /// How long the relay may take to say `welcome`: the
    /// joiner ends with [`PairError::RelayDown`] after it; the offering device waits so long
    /// for its first room, and calls an extra room down after it.
    pub relay_wait: Duration,
    pub iter: u32,
    /// Failed authentications in the pairing room before the offer is withdrawn.
    pub max_failures: u32,
    pub timeouts: Timeouts,
}

impl PairConfig {
    pub fn new(relay: &str, kind: &str, name: &str) -> PairConfig {
        PairConfig {
            relay: relay.into(),
            kind: kind.into(),
            name: name.into(),
            expiry: Duration::from_secs(600),
            join_timeout: Duration::from_secs(60),
            absent_grace: Duration::from_secs(4),
            relay_wait: Duration::from_secs(10),
            iter: PAIR_ITER,
            max_failures: 5,
            timeouts: Timeouts::default(),
        }
    }
}

/// Single use and expiry of a code (the offering side's rules).
#[derive(Debug)]
pub struct Ticket {
    expires: Instant,
    used: bool,
    failures: u32,
    max_failures: u32,
}

impl Ticket {
    pub fn new(now: Instant, expiry: Duration, max_failures: u32) -> Ticket {
        Ticket { expires: now + expiry, used: false, failures: 0, max_failures }
    }
    /// May a device that authenticated with the code get the bundle now?
    pub fn admit(&mut self, now: Instant) -> Result<(), PairError> {
        if self.used {
            return Err(PairError::Used);
        }
        if now >= self.expires {
            return Err(PairError::Expired);
        }
        self.used = true;
        Ok(())
    }
    pub fn check(&self, now: Instant) -> Result<(), PairError> {
        if now >= self.expires {
            return Err(PairError::Expired);
        }
        if self.failures >= self.max_failures {
            return Err(PairError::TooManyAttempts);
        }
        Ok(())
    }
    pub fn failed(&mut self) {
        self.failures += 1;
    }
}

fn net_config(cfg: &PairConfig, secrets: RoomSecrets) -> Config {
    let mut c = Config::new(&cfg.relay, secrets, &format!("pair-{}", hex(&random::<6>())), &cfg.kind);
    c.peer_id = Some(format!("p{}", hex(&random::<8>())));
    c.direct = false;
    c.stun = None;
    c.timeouts = cfg.timeouts.clone();
    c
}

/// A code on screen, waiting for the new device.
pub struct Offer {
    code: String,
    result: Receiver<Result<Joined, PairError>>,
    cancel: Sender<()>,
    thread: Option<JoinHandle<()>>,
    extra_down: Arc<AtomicBool>,
}

impl Offer {
    /// An extra room (`offer_rooms`' `also`) has not come up within `relay_wait`: the code
    /// does not work from there, yet (cleared when it does).
    pub fn extra_down(&self) -> bool {
        self.extra_down.load(Ordering::Relaxed)
    }
    /// `K7QM-2XPA-9RTD`
    pub fn code(&self) -> String {
        format_code(&self.code)
    }
    /// Block until a device paired, the code expired, or `timeout`.
    pub fn wait(&self, timeout: Duration) -> Option<Result<Joined, PairError>> {
        self.result.recv_timeout(timeout).ok()
    }
    pub fn cancel(mut self) {
        let _ = self.cancel.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Offer {
    fn drop(&mut self) {
        let _ = self.cancel.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Existing device: make a code and serve `bundle` to the first device that
/// proves it knows the code.
pub fn offer(cfg: PairConfig, bundle: Bundle) -> Result<Offer, PairError> {
    offer_with_code(cfg, bundle, &new_code())
}

/// Same with a given code (tests).
pub fn offer_with_code(cfg: PairConfig, bundle: Bundle, code: &str) -> Result<Offer, PairError> {
    offer_member(cfg, bundle, code, None)
}

/// [`offer_with_code`] with membership: `member` completes the bundle for the
/// device that says hello (its keys come first).
pub fn offer_member(cfg: PairConfig, bundle: Bundle, code: &str, member: Option<MemberFn>) -> Result<Offer, PairError> {
    offer_rooms(cfg, &[], bundle, code, member)
}

/// [`offer_member`] in several relays' pairing rooms at once:
/// the room of `cfg.relay` and one on each of `also`, same code.
/// The single-use rule is one state across all of them: the first device that says
/// hello, in any room, is the only one served; the others are refused `used`.
/// The first relay must come up within `relay_wait` (else [`PairError::RelayDown`]).
/// An `also` relay that does not is not a failure (§3.9.5): its room is kept trying, and
/// [`Offer::extra_down`] says so while it is not up after `relay_wait`. Every room is
/// left when the offer ends.
pub fn offer_rooms(cfg: PairConfig, also: &[String], bundle: Bundle, code: &str, member: Option<MemberFn>) -> Result<Offer, PairError> {
    let code = normalize_code(code).ok_or(PairError::BadCode)?;
    let t0 = Instant::now();
    let secrets = RoomSecrets::from_pairing_code(&code, cfg.iter);
    let first: Net<Value> = Net::connect(net_config(&cfg, secrets.clone())).map_err(PairError::Net)?;
    // Do not show a code before this device is in the relay room: a new
    // device gives up on an empty room after `absent_grace` (4 s), which is
    // easy to hit while many tests compile/run together.
    wait_relay(&first, cfg.relay_wait)?;
    let mut nets = vec![first];
    let mut failed_extra = false;
    for relay in also {
        let mut c = cfg.clone();
        c.relay = relay.clone();
        match Net::connect(net_config(&c, secrets.clone())) {
            Ok(n) => nets.push(n),
            Err(_) => failed_extra = true,
        }
    }
    // The code is not held back for a room that is slow: a few seconds at most, then it is shown.
    let settle = Instant::now() + Duration::from_secs(3).min(cfg.relay_wait);
    while Instant::now() < settle && nets[1..].iter().any(|n| n.room_presence().is_none()) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let extra_down = Arc::new(AtomicBool::new(false));
    let down = extra_down.clone();
    let (rtx, rrx) = mpsc::channel();
    let (ctx, crx) = mpsc::channel();
    let room = secrets.room.clone();
    let thread = std::thread::Builder::new()
        .name("gleanash-pair-offer".into())
        .spawn(move || {
            let r = serve(&nets, &room, &cfg, &bundle, member.as_ref(), &crx, t0, failed_extra, &down);
            for n in nets {
                n.shutdown();
            }
            let _ = rtx.send(r);
        })
        .map_err(|e| PairError::Net(NetError::Io(e.to_string())))?;
    Ok(Offer { code, result: rrx, cancel: ctx, thread: Some(thread), extra_down })
}

fn wait_relay(net: &Net<Value>, timeout: Duration) -> Result<(), PairError> {
    let end = Instant::now() + timeout;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(PairError::RelayDown);
        }
        // `Relay { up }` is the WebSocket opening; the room (and its peers)
        // is known only after the relay's welcome.
        if net.room_presence().is_some() {
            return Ok(());
        }
        match net.recv(left.min(Duration::from_millis(100))) {
            Some(_) | None => {}
        }
    }
}

/// The offering side over one or more rooms (same code, one relay each): one ticket
/// and one `serving` slot for all of them. The served peer is named by its room
/// index and its peer id (the relay only guarantees unique ids inside a room).
fn serve(nets: &[Net<Value>], room: &str, cfg: &PairConfig, bundle: &Bundle, member: Option<&MemberFn>, cancel: &Receiver<()>, t0: Instant, failed_extra: bool, extra_down: &AtomicBool) -> Result<Joined, PairError> {
    let mut ticket = Ticket::new(t0, cfg.expiry, cfg.max_failures);
    let mut serving: Option<(usize, String, Joined)> = None;
    // With one room the wait is the old 100 ms; with several each room is looked at in turn.
    let slice = Duration::from_millis(if nets.len() > 1 { 25 } else { 100 });
    loop {
        if cancel.try_recv().is_ok() {
            return Err(PairError::Cancelled);
        }
        ticket.check(Instant::now())?;
        extra_down.store(failed_extra || (t0.elapsed() >= cfg.relay_wait && nets[1..].iter().any(|n| n.room_presence().is_none())), Ordering::Relaxed);
        for (i, net) in nets.iter().enumerate() {
            let Some(ev) = net.recv(slice) else { continue };
            let mine = |s: &Option<(usize, String, Joined)>, peer: &str| s.as_ref().is_some_and(|s| s.0 == i && s.1 == peer);
            match ev {
                Event::AuthFailed { .. } => ticket.failed(),
                Event::Message { peer, msg } => match msg["t"].as_str() {
                    Some("pair_hello") => {
                        if serving.is_some() && !mine(&serving, &peer) {
                            let _ = net.send(&peer, &json!({"t":"pair_refused","why":"used"}));
                            continue;
                        }
                        if serving.is_none() {
                            if let Err(e) = ticket.admit(Instant::now()) {
                                let _ = net.send(&peer, &json!({"t":"pair_refused","why":"used"}));
                                return Err(e);
                            }
                        }
                        let j = Joined { kind: msg["kind"].as_str().unwrap_or("").into(), name: msg["name"].as_str().unwrap_or("").into() };
                        serving = Some((i, peer.clone(), j));
                        let mut b = serde_json::to_value(bundle).map_err(|e| PairError::Protocol(e.to_string()))?;
                        if let Some(f) = member {
                            let mut hello = msg.clone();
                            hello["session"] = json!(PairSession { room: room.into(), offer: net.id().into(), join: peer.clone() });
                            match f(&hello) {
                                Ok(extra) => {
                                    for (k, v) in extra {
                                        b[k] = v;
                                    }
                                }
                                Err(e) => {
                                    let _ = net.send(&peer, &json!({"t":"pair_refused","why":"member"}));
                                    // Let the refusal leave before the rooms are left, else the other device waits for nothing.
                                    std::thread::sleep(Duration::from_millis(200));
                                    return Err(PairError::Protocol(e));
                                }
                            }
                        }
                        b["t"] = json!("pair_bundle");
                        net.send(&peer, &b).map_err(PairError::Net)?;
                    }
                    Some("pair_done") if mine(&serving, &peer) => {
                        let _ = net.send(&peer, &json!({"t":"pair_bye"}));
                        std::thread::sleep(Duration::from_millis(200));
                        return Ok(serving.take().unwrap().2);
                    }
                    _ => {}
                },
                Event::PeerDown { peer, .. } => {
                    // The admitted device vanished before confirming: the code stays used.
                    if mine(&serving, &peer) {
                        return Err(PairError::Protocol("new device left before confirming".into()));
                    }
                }
                _ => {}
            }
        }
    }
}

/// The joiner's "nobody offers this code" rule: the relay said the code's
/// room is empty (a wrong, expired or used code; an offer leaves its room
/// when it ends) for `grace` in a row, which leaves room for an offering
/// device that arrives slightly later. Someone present who does not answer,
/// or no word from the relay yet, does not count.
#[derive(Default)]
struct Absence {
    since: Option<Instant>,
}

impl Absence {
    fn gone(&mut self, presence: Option<usize>, now: Instant, grace: Duration) -> bool {
        if presence != Some(0) {
            self.since = None;
            return false;
        }
        now.duration_since(*self.since.get_or_insert(now)) >= grace
    }
}

/// New device: find the offering device with `code` and fetch the bundle.
pub fn join(cfg: PairConfig, code: &str) -> Result<Bundle, PairError> {
    join_with(cfg, code, serde_json::Map::new())
}

/// [`join`] sending `hello` fields too (membership: `sign`, `rk`).
pub fn join_with(cfg: PairConfig, code: &str, hello: serde_json::Map<String, Value>) -> Result<Bundle, PairError> {
    join_bound(cfg, code, hello, |_| serde_json::Map::new())
}

/// [`join_with`] with fields that depend on the session, added to the hello
/// once the offering device is there (a re-pair's `proof`).
pub fn join_bound(cfg: PairConfig, code: &str, hello: serde_json::Map<String, Value>, bind: impl Fn(&PairSession) -> serde_json::Map<String, Value>) -> Result<Bundle, PairError> {
    let code = normalize_code(code).ok_or(PairError::BadCode)?;
    let secrets = RoomSecrets::from_pairing_code(&code, cfg.iter);
    let room = secrets.room.clone();
    let net: Net<Value> = Net::connect(net_config(&cfg, secrets)).map_err(PairError::Net)?;
    let end = Instant::now() + cfg.join_timeout;
    let mut offerer: Option<String> = None;
    let mut absent = Absence::default();
    let started = Instant::now();
    let r = loop {
        let now = Instant::now();
        let left = end.saturating_duration_since(now);
        if left.is_zero() {
            break Err(PairError::NotFound);
        }
        if offerer.is_none() && absent.gone(net.room_presence(), now, cfg.absent_grace) {
            break Err(PairError::NoOffer);
        }
        // No `welcome` at all: the relay is down (or not reachable), which is not the code's fault.
        if offerer.is_none() && net.room_presence().is_none() && now.duration_since(started) >= cfg.relay_wait {
            break Err(PairError::RelayDown);
        }
        let Some(ev) = net.recv(left.min(Duration::from_millis(200))) else { continue };
        match ev {
            Event::PeerUp { peer, .. } if offerer.is_none() => {
                offerer = Some(peer.clone());
                let mut h = json!({"t":"pair_hello","kind":cfg.kind,"name":cfg.name});
                let bound = bind(&PairSession { room: room.clone(), offer: peer.clone(), join: net.id().into() });
                for (k, v) in hello.iter().chain(&bound) {
                    h[k] = v.clone();
                }
                let _ = net.send(&peer, &h);
            }
            Event::Message { peer, mut msg } if offerer.as_deref() == Some(peer.as_str()) => match msg["t"].as_str() {
                Some("pair_bundle") => {
                    msg.as_object_mut().map(|o| o.remove("t"));
                    match serde_json::from_value::<Bundle>(msg) {
                        Ok(b) => {
                            let _ = net.send(&peer, &json!({"t":"pair_done"}));
                            // Wait for the goodbye so the confirmation surely left.
                            let wait_end = Instant::now() + Duration::from_secs(3);
                            while Instant::now() < wait_end {
                                match net.recv(Duration::from_millis(100)) {
                                    Some(Event::Message { msg, .. }) if msg["t"] == "pair_bye" => break,
                                    Some(Event::PeerDown { .. }) => break,
                                    _ => {}
                                }
                            }
                            break Ok(b);
                        }
                        Err(e) => break Err(PairError::Protocol(e.to_string())),
                    }
                }
                Some("pair_refused") if msg["why"] == "member" => break Err(PairError::Protocol("the offering device refused this device".into())),
                Some("pair_refused") => break Err(PairError::Used),
                _ => {}
            },
            _ => {}
        }
    };
    net.shutdown();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_single_use_and_expiry() {
        let t0 = Instant::now();
        let mut t = Ticket::new(t0, Duration::from_secs(600), 5);
        assert!(t.check(t0).is_ok());
        assert_eq!(t.admit(t0 + Duration::from_secs(1)), Ok(()));
        assert_eq!(t.admit(t0 + Duration::from_secs(2)), Err(PairError::Used), "one use");
        let mut t = Ticket::new(t0, Duration::from_secs(600), 5);
        assert_eq!(t.check(t0 + Duration::from_secs(600)), Err(PairError::Expired));
        assert_eq!(t.admit(t0 + Duration::from_secs(601)), Err(PairError::Expired), "expired code admits nobody");
        let mut t = Ticket::new(t0, Duration::from_secs(600), 2);
        t.failed();
        assert!(t.check(t0).is_ok());
        t.failed();
        assert_eq!(t.check(t0), Err(PairError::TooManyAttempts));
    }

    #[test]
    fn empty_room_gives_up_after_the_grace_only() {
        let (t0, g) = (Instant::now(), Duration::from_secs(4));
        let s = |n: u64| t0 + Duration::from_secs(n);
        let mut a = Absence::default();
        assert!(!a.gone(None, s(0), g), "no word from the relay yet");
        assert!(!a.gone(Some(0), s(1), g), "empty: grace starts");
        assert!(!a.gone(Some(0), s(4), g));
        assert!(a.gone(Some(0), s(5), g), "empty for the whole grace: nobody offers");
        let mut a = Absence::default();
        assert!(!a.gone(Some(0), s(0), g));
        assert!(!a.gone(Some(1), s(2), g), "the offerer arrived late");
        assert!(!a.gone(Some(1), s(30), g), "someone present: keep waiting (long timeout)");
        assert!(!a.gone(Some(0), s(31), g), "it left: grace starts again");
        assert!(a.gone(Some(0), s(35), g));
        let mut a = Absence::default();
        assert!(!a.gone(Some(0), s(0), g));
        assert!(!a.gone(None, s(3), g), "relay down: unknown, start over");
        assert!(!a.gone(Some(0), s(6), g));
    }
}
