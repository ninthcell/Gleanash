//! Gleanash peer transport (docs/PROTOCOL.md).
//!
//! [`Net`] joins a library's relay room with secrets derived from the data
//! key ([`RoomSecrets::from_dk`]), authenticates every device that shows up
//! with the ML-KEM-1024 handshake (§4.2), carries ordered messages and blob chunks to each of
//! them over the relay tunnel, upgrades to a direct WebRTC DataChannel when
//! ICE finds a path, and falls back without losing or duplicating anything.
//! [`pairing`] adds a device to a library (§5.2).
//!
//! Threads, no async runtime: one engine thread, one relay WebSocket thread,
//! one UDP thread (only once a direct path is tried). No globals; dropping
//! or [`Net::shutdown`] stops all of them.
//!
//! ```no_run
//! # use gleanash_net::*;
//! # let dk = [0u8; 32];
//! let net: Net<serde_json::Value> = Net::connect(Config::new("wss://relay.example", RoomSecrets::from_dk(&dk), "device-id", "desktop")).unwrap();
//! while let Some(ev) = net.recv(std::time::Duration::from_secs(1)) {
//!     if let Event::PeerUp { peer, .. } = ev { net.send(&peer, &serde_json::json!({"t":"hello"})).unwrap(); }
//! }
//! ```

mod engine;
pub mod frame;
pub mod handshake;
pub mod keys;
pub mod pairing;
mod relay;
mod rtc;
pub mod session;

pub use relay::MAX_MESSAGE as RELAY_MAX_MESSAGE;
pub use keys::{format_code, new_code, normalize_code, peer_id_for, random_peer_id, Key, RoomSecrets, PAIR_ITER};

use engine::{Cmd, Engine, Ev};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// A poisoned lock (a panic on another thread while it was held) is used
/// anyway: the transport's shared tables stay consistent between statements,
/// and taking the app down over it would be worse.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Which way a peer's traffic goes right now. The sync layer enforces the
/// tunnel policy for originals from this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Path {
    /// Through the relay WebSocket (always available while both are on the relay).
    Tunnel,
    /// WebRTC DataChannel (LAN or NAT traversal).
    Direct,
}

/// Every timer, injectable for tests.
#[derive(Clone, Debug)]
pub struct Timeouts {
    /// TCP connect + WebSocket handshake to the relay.
    pub connect: Duration,
    /// Text "ping" to the relay this often (answered without waking it).
    pub relay_keepalive: Duration,
    /// Nothing from the relay for this long: reconnect.
    pub relay_dead: Duration,
    pub reconnect_min: Duration,
    pub reconnect_max: Duration,
    /// The relay closed us with 4008 (room full): the wait starts at `reconnect_max`, doubles with every
    /// close and stops here. A connection that stayed up for 10 s starts over.
    pub room_full_max: Duration,
    /// The relay closed us with 4000 (a newer connection with our id and instance): come back
    /// with the same id and instance after this, ±25%, twice as long after each further 4000 up
    /// to `replaced_max`. A connection that stayed up for twice `replaced_max` starts over.
    pub replaced_wait: Duration,
    pub replaced_max: Duration,
    /// Reconnect cap of a relay this engine only stays on (not the main one) while it has never
    /// said `welcome` on this engine: a dead relay is tried rarely.
    /// One that was up once keeps `reconnect_max`.
    pub linger_never_max: Duration,
    /// First handshake retry (doubles up to `handshake_max`).
    pub handshake: Duration,
    pub handshake_max: Duration,
    /// After a `join`, wait this long for the newcomer's INIT before sending ours.
    pub join_wait: Duration,
    /// A peer that left the relay (and has no direct path) is down after this.
    pub leave_grace: Duration,
    /// Nothing at all from a peer for this long: down.
    pub peer_timeout: Duration,
    /// Probe an idle peer this often.
    pub peer_keepalive: Duration,
    /// Acknowledge at most this late, or after `ack_bytes`.
    pub ack_delay: Duration,
    pub ack_bytes: usize,
    /// No acknowledgement progress for this long: resend (or leave a dead direct path).
    pub rto: Duration,
    /// Give up an ICE attempt after this.
    pub ice: Duration,
    /// Retry the direct path after a failure (doubles up to `direct_retry_max`).
    pub direct_retry: Duration,
    pub direct_retry_max: Duration,
    /// The direct path is considered dead when nothing arrived on it for this
    /// long while frames wait for acknowledgement.
    pub direct_stall: Duration,
    /// STUN binding request.
    pub stun: Duration,
}

impl Default for Timeouts {
    fn default() -> Timeouts {
        let s = Duration::from_secs;
        let ms = Duration::from_millis;
        Timeouts {
            connect: s(10),
            relay_keepalive: s(20),
            relay_dead: s(50),
            reconnect_min: ms(500),
            reconnect_max: s(30),
            room_full_max: s(300),
            replaced_wait: s(300),
            replaced_max: s(1800),
            linger_never_max: s(300),
            handshake: s(3),
            handshake_max: s(30),
            join_wait: s(2),
            leave_grace: s(5),
            peer_timeout: s(30),
            peer_keepalive: s(10),
            ack_delay: ms(20),
            ack_bytes: 1024 * 1024,
            rto: s(4),
            ice: s(15),
            direct_retry: s(10),
            direct_retry_max: s(300),
            direct_stall: s(5),
            stun: Duration::from_millis(2400),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Relay origin, `wss://host` (or `ws://127.0.0.1:port` for tests).
    pub relay: String,
    /// More relays to stay on besides `relay` (docs/PROTOCOL.md §13), in
    /// priority order after it: the same room, the same peer id. A peer listed
    /// by several of them gets one session, carried by the first. Can be
    /// changed while running ([`Net::set_linger_relays`]).
    pub relay_linger: Vec<String>,
    pub secrets: RoomSecrets,
    /// This device's id (§2.6). Sent to authenticated peers only.
    pub device: String,
    /// "desktop" or "web" (informational for peers).
    pub kind: String,
    /// Identifies this running copy to the relay. Two connections with the
    /// same peer id but different instances are duplicates (§2.6-3). Keep it
    /// stable for one library folder on one machine (e.g. a random value in
    /// the user's app data next to the §11 export marker) so a restart after
    /// a crash is not taken for a duplicate; default: random per `Net`.
    pub instance: String,
    /// Relay address; default `peer_id_for(psk, device)`.
    pub peer_id: Option<String>,
    /// STUN server `host:port` for a server-reflexive candidate; None: host candidates only.
    pub stun: Option<String>,
    /// Try WebRTC direct paths.
    pub direct: bool,
    /// Bytes in flight per peer (unacknowledged) and blob bytes a sender may
    /// queue; also the receive-side hold threshold.
    pub window: usize,
    pub timeouts: Timeouts,
}

impl Config {
    pub fn new(relay: &str, secrets: RoomSecrets, device: &str, kind: &str) -> Config {
        Config {
            relay: relay.to_string(),
            relay_linger: vec![],
            secrets,
            device: device.to_string(),
            kind: kind.to_string(),
            instance: keys::hex(&keys::random::<8>()),
            peer_id: None,
            stun: Some("stun.cloudflare.com:3478".into()),
            direct: true,
            window: 8 * 1024 * 1024,
            timeouts: Timeouts::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// No authenticated connection to that peer (or it went down meanwhile).
    NotConnected,
    /// The peer's window is full (try_send_blob) or stayed full (send_blob timeout).
    WouldBlock,
    TooBig,
    Encode(String),
    Closed,
    Io(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for NetError {}

#[derive(Debug, Clone, PartialEq)]
pub enum Event<M> {
    /// The relay connection came up or went down (direct paths stay up).
    Relay { up: bool, reason: String },
    /// Another running copy uses this device's relay id (§2.6-3): we were not
    /// admitted. Rotate the device id and connect a new `Net`.
    Duplicate,
    /// Another connection with our relay id and instance took the id over
    /// (close 4000). This `Net` leaves it the id and comes back after
    /// `Timeouts::replaced_wait`, longer each time.
    Replaced,
    /// An authenticated device. Messages and blobs to and from it are in
    /// order and exactly once until `PeerDown`.
    PeerUp { peer: String, device: String, kind: String, path: Path },
    /// Gone (left, restarted, timed out, said bye). Anything unacknowledged is
    /// dropped; after the next `PeerUp`, start over (hello, resume blobs at
    /// the receiver's offset).
    PeerDown { peer: String, reason: String },
    /// The path to a peer changed; nothing was lost or duplicated.
    Path { peer: String, path: Path },
    Message { peer: String, msg: M },
    /// A message that did not decode as `M` (e.g. a newer peer's variant).
    Undecodable { peer: String, error: String, body: Vec<u8> },
    Blob { peer: String, stream: u32, offset: u64, data: Vec<u8> },
    /// Someone in the room failed authentication (wrong key, tampering).
    AuthFailed { peer: String, detail: String, count: u32 },
    /// Relay notices (errors such as "daily cap") and oddities, for logs.
    Notice(String),
}

#[derive(Debug)]
pub(crate) enum RawEvent {
    Relay { up: bool, reason: String },
    Duplicate,
    Replaced,
    PeerUp { peer: String, device: String, kind: String, path: Path },
    PeerDown { peer: String, reason: String },
    Path { peer: String, path: Path },
    Message { peer: String, body: Vec<u8> },
    Blob { peer: String, stream: u32, offset: u64, data: Vec<u8> },
    AuthFailed { peer: String, detail: String, count: u32 },
    Notice(String),
}

/// One relay connection of a [`Net`] (see [`Net::relay_info`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayInfo {
    pub url: String,
    /// The main relay (`Config::relay`); the others are the ones stayed on.
    pub main: bool,
    /// Connected to it.
    pub up: bool,
    /// Said `welcome` on the current connection (its room list is complete).
    pub welcomed: bool,
    /// Other connections in its room, as it said.
    pub peers: usize,
    /// The relay's last close was a limit of the room (4008 or 4030) and nothing has shown yet that it is over.
    pub cap: Option<RelayCap>,
}

/// A relay turned this device away because of a limit of the room (docs/PROTOCOL.md §1.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayCap {
    /// 4008: the room has its most connections (16). 4030: the room passed its daily limit (messages or bytes).
    pub code: u16,
    /// When the relay closed the connection, in ms since the Unix epoch.
    pub at_ms: u64,
}

pub(crate) struct Budget {
    pub used: usize,
    pub epoch: u64,
}

/// State shared between the API and the engine.
pub(crate) struct Shared {
    /// Per connected peer: blob bytes accepted and not yet acknowledged.
    pub budgets: Mutex<HashMap<String, Budget>>,
    pub cv: Condvar,
    /// Message/blob bytes handed to the event queue and not yet taken by the app.
    pub rx_pending: AtomicUsize,
    /// The other connections in the room as the relay last said (welcome,
    /// join, leave); None until admitted and while the relay is down.
    pub room: Mutex<Option<std::collections::BTreeSet<String>>>,
    /// The relay connections, main first.
    pub relays: Mutex<Vec<RelayInfo>>,
    /// Application message bytes (JSON bodies) sent and received, for measurements.
    pub msg_bytes: (AtomicU64, AtomicU64),
}

/// A connection to one relay room. `Send + Sync`: blobs may be sent from
/// several threads while one thread reads events.
/// `M` is the message type (e.g.
/// `gleanash_core::wire::Msg`), carried as JSON.
pub struct Net<M> {
    tx: Sender<Ev>,
    events: Mutex<Receiver<RawEvent>>,
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    me: String,
    window: usize,
    _m: PhantomData<fn() -> M>,
}

impl<M: Serialize + DeserializeOwned> Net<M> {
    /// Start connecting; returns at once. Progress arrives as events.
    pub fn connect(cfg: Config) -> Result<Net<M>, NetError> {
        if !cfg.relay.starts_with("ws://") && !cfg.relay.starts_with("wss://") {
            return Err(NetError::Io("relay must be ws:// or wss://".into()));
        }
        let me = cfg.peer_id.clone().unwrap_or_else(|| peer_id_for(&cfg.secrets.psk, &cfg.device));
        if me.is_empty() || me.len() > 32 || !me.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(NetError::Io("peer id must be 1-32 of [A-Za-z0-9_-]".into()));
        }
        let shared = Arc::new(Shared { budgets: Mutex::new(HashMap::new()), cv: Condvar::new(), rx_pending: AtomicUsize::new(0), room: Mutex::new(None), relays: Mutex::new(vec![]), msg_bytes: (AtomicU64::new(0), AtomicU64::new(0)) });
        let (tx, rx) = mpsc::channel::<Ev>();
        let (etx, erx) = mpsc::channel::<RawEvent>();
        let mut threads = vec![];
        let window = cfg.window;
        // The engine starts the relay connections and joins their threads itself.
        let engine = Engine::new(cfg, me.clone(), rx, tx.clone(), etx, shared.clone())?;
        threads.push(std::thread::Builder::new().name("gleanash-net".into()).spawn(move || engine.run()).map_err(|e| NetError::Io(e.to_string()))?);
        Ok(Net { tx, events: Mutex::new(erx), shared, threads, me, window, _m: PhantomData })
    }

    /// Our relay address.
    pub fn id(&self) -> &str {
        &self.me
    }

    fn epoch(&self, peer: &str) -> Result<u64, NetError> {
        crate::lock(&self.shared.budgets).get(peer).map(|b| b.epoch).ok_or(NetError::NotConnected)
    }

    /// Queue a message; never blocks.
    pub fn send(&self, peer: &str, msg: &M) -> Result<(), NetError> {
        let body = serde_json::to_vec(msg).map_err(|e| NetError::Encode(e.to_string()))?;
        let epoch = self.epoch(peer)?;
        self.shared.msg_bytes.0.fetch_add(body.len() as u64, Ordering::Relaxed);
        self.tx.send(Ev::Cmd(Cmd::Send { peer: peer.to_string(), epoch, kind: session::KIND_APP, body })).map_err(|_| NetError::Closed)
    }

    /// Queue one blob chunk (≤ 64 KiB), waiting up to `timeout` for room in
    /// the peer's window (backpressure). `stream` and `offset` are the
    /// caller's; they arrive unchanged and in order with the data.
    pub fn send_blob(&self, peer: &str, stream: u32, offset: u64, data: &[u8], timeout: Duration) -> Result<(), NetError> {
        if data.len() > frame::MAX_BLOB {
            return Err(NetError::TooBig);
        }
        let end = Instant::now() + timeout;
        let mut b = crate::lock(&self.shared.budgets);
        loop {
            let Some(x) = b.get_mut(peer) else { return Err(NetError::NotConnected) };
            if x.used == 0 || x.used + data.len() <= self.window {
                x.used += data.len();
                let epoch = x.epoch;
                drop(b);
                let cmd = Cmd::Blob { peer: peer.to_string(), epoch, stream, offset, data: data.to_vec() };
                return self.tx.send(Ev::Cmd(cmd)).map_err(|_| NetError::Closed);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(NetError::WouldBlock);
            }
            b = self.shared.cv.wait_timeout(b, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    pub fn try_send_blob(&self, peer: &str, stream: u32, offset: u64, data: &[u8]) -> Result<(), NetError> {
        self.send_blob(peer, stream, offset, data, Duration::ZERO)
    }

    /// Blob bytes accepted for `peer` and not yet acknowledged.
    pub fn blob_backlog(&self, peer: &str) -> Option<usize> {
        crate::lock(&self.shared.budgets).get(peer).map(|b| b.used)
    }

    /// Application message bytes (JSON bodies) sent and received so far.
    pub fn msg_bytes(&self) -> (u64, u64) {
        (self.shared.msg_bytes.0.load(Ordering::Relaxed), self.shared.msg_bytes.1.load(Ordering::Relaxed))
    }

    /// Connected (authenticated) peers.
    pub fn peers(&self) -> Vec<String> {
        crate::lock(&self.shared.budgets).keys().cloned().collect()
    }

    /// How many other connections are in the room according to the relay
    /// (authenticated or not); None before admission and while the relay is
    /// down. Pairing uses it to tell "nobody offers this code" quickly.
    pub fn room_presence(&self) -> Option<usize> {
        crate::lock(&self.shared.room).as_ref().map(|s| s.len())
    }

    fn map(&self, e: RawEvent) -> Event<M> {
        match e {
            RawEvent::Relay { up, reason } => Event::Relay { up, reason },
            RawEvent::Duplicate => Event::Duplicate,
            RawEvent::Replaced => Event::Replaced,
            RawEvent::PeerUp { peer, device, kind, path } => Event::PeerUp { peer, device, kind, path },
            RawEvent::PeerDown { peer, reason } => Event::PeerDown { peer, reason },
            RawEvent::Path { peer, path } => Event::Path { peer, path },
            RawEvent::Message { peer, body } => {
                self.shared.rx_pending.fetch_sub(body.len(), Ordering::Relaxed);
                self.shared.msg_bytes.1.fetch_add(body.len() as u64, Ordering::Relaxed);
                match serde_json::from_slice(&body) {
                    Ok(msg) => Event::Message { peer, msg },
                    Err(e) => Event::Undecodable { peer, error: e.to_string(), body },
                }
            }
            RawEvent::Blob { peer, stream, offset, data } => {
                self.shared.rx_pending.fetch_sub(data.len(), Ordering::Relaxed);
                Event::Blob { peer, stream, offset, data }
            }
            RawEvent::AuthFailed { peer, detail, count } => Event::AuthFailed { peer, detail, count },
            RawEvent::Notice(s) => Event::Notice(s),
        }
    }

    /// The next event, waiting up to `timeout`. None on timeout or after shutdown.
    pub fn recv(&self, timeout: Duration) -> Option<Event<M>> {
        let e = crate::lock(&self.events).recv_timeout(timeout).ok();
        e.map(|e| self.map(e))
    }

    pub fn try_recv(&self) -> Option<Event<M>> {
        let e = crate::lock(&self.events).try_recv().ok();
        e.map(|e| self.map(e))
    }

    /// Change the relays stayed on besides the main one (docs/PROTOCOL.md §13):
    /// the given ones are joined, the others left. Peers that were reachable
    /// only through a relay left here go down after `leave_grace`, like any
    /// peer that left the relay.
    pub fn set_linger_relays(&self, urls: Vec<String>) {
        let _ = self.tx.send(Ev::Cmd(Cmd::LingerRelays(urls)));
    }

    /// The relay connections: the main one first, then those stayed on.
    pub fn relay_info(&self) -> Vec<RelayInfo> {
        crate::lock(&self.shared.relays).clone()
    }

    /// Allow or forbid direct (WebRTC) paths at runtime. Forbidding closes
    /// open ones; traffic moves to the tunnel without loss.
    pub fn set_direct(&self, on: bool) {
        let _ = self.tx.send(Ev::Cmd(Cmd::SetDirect(on)));
    }

    /// Test hook: drop all UDP in and out (a direct path that silently dies).
    #[doc(hidden)]
    pub fn test_block_udp(&self, on: bool) {
        let _ = self.tx.send(Ev::Cmd(Cmd::BlockUdp(on)));
    }

    /// Test hook: close the relay WebSocket and reconnect at once.
    #[doc(hidden)]
    pub fn test_relay_reconnect(&self) {
        let _ = self.tx.send(Ev::Cmd(Cmd::RelayReconnect));
    }

    /// Say bye to peers, close everything, join the threads.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let _ = self.tx.send(Ev::Cmd(Cmd::Shutdown));
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl<M> Drop for Net<M> {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            let _ = self.tx.send(Ev::Cmd(Cmd::Shutdown));
            for t in self.threads.drain(..) {
                let _ = t.join();
            }
        }
    }
}
