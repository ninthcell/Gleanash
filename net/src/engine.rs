//! The engine thread: owns every peer's handshake, session, queues and
//! direct path; everything else (relay thread, UDP thread, API calls)
//! talks to it through one channel. docs/PROTOCOL.md §5-§8.

use crate::frame::{self, ACK, BLOB, DATA, RESET};
use crate::handshake::{self, Initiator, Responder, SessionKeys, FIN, INIT, RESP};
use crate::keys::{hex, random};
use crate::relay::{RelayIn, RelayOut, RelayParams, QUEUE};
use crate::rtc::{Direct, RtcEv, Udp};
use crate::session::{fragments, Delivery, RxError, Session, Unit, ACK_PING, KIND_APP, KIND_CTL};
use crate::{Config, NetError, Path, RawEvent, RelayCap, RelayInfo, Shared};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub(crate) const ACK_HOLD: u8 = 2;
/// Largest tunnel batch (well under the relay's 256 KiB message limit).
const BATCH_MAX: usize = 60 * 1024;
/// Peers tracked at once. A room holds 16 connections; the relay is not
/// trusted, so ids it names beyond this (a flood of joins or of frames from
/// made-up ids) are ignored instead of growing the table without bound.
const MAX_PEERS: usize = 256;

/// A sealed BLOB frame whose payload would cross the relay's hard cap. The
/// relay enforces the same rule; this keeps an honest client from tripping it
/// when a direct path goes down with such frames still unacknowledged.
fn blob_over_cap(f: &[u8]) -> bool {
    f.first() == Some(&BLOB)
        && f.len() >= frame::BLOB_OVERHEAD
        && u64::from_be_bytes(f[17..25].try_into().unwrap()) + (f.len() - frame::BLOB_OVERHEAD) as u64
            > frame::RELAY_BLOB_CAP
}

pub(crate) enum Cmd {
    Send { peer: String, epoch: u64, kind: u8, body: Vec<u8> },
    Blob { peer: String, epoch: u64, stream: u32, offset: u64, data: Vec<u8> },
    SetDirect(bool),
    /// The relays to stay on besides the main one (docs/PROTOCOL.md §13).
    LingerRelays(Vec<String>),
    /// Test hooks.
    BlockUdp(bool),
    RelayReconnect,
    Shutdown,
}

pub(crate) enum Ev {
    Cmd(Cmd),
    /// An event of the relay connection with this id (`RelayConn::rid`).
    Relay(u32, RelayIn),
    Udp(Vec<u8>, SocketAddr),
    Srflx(Option<SocketAddr>),
}

struct PeerInfo {
    device: String,
    kind: String,
}

struct Peer {
    /// Listed in the room of some relay connected now (`Engine::route_peer`).
    on_relay: bool,
    /// The relay (`RelayConn::rid`) its tunnel traffic goes through: the
    /// first one in priority order that lists it.
    via: Option<u32>,
    left_at: Option<Instant>,
    hs_init: Option<(Initiator, Instant)>,
    hs_backoff: Duration,
    next_init_at: Option<Instant>,
    hs_resp: Option<(Responder, Instant)>,
    sess: Option<Session>,
    /// The peer's `open` arrived on the current session.
    ready: bool,
    prev: Option<Session>,
    info: Option<PeerInfo>,
    up: bool,
    epoch: u64,
    resend: VecDeque<Unit>,
    ctlq: VecDeque<Unit>,
    msgq: VecDeque<Unit>,
    blobq: VecDeque<Unit>,
    last_rx: Instant,
    last_tx: Instant,
    last_rx_direct: Instant,
    last_progress: Instant,
    peer_holds: bool,
    last_reset_sent: Option<Instant>,
    direct: Option<Direct>,
    direct_next: Instant,
    direct_backoff: Duration,
    direct_deadline: Option<Instant>,
    path: Path,
    auth_failures: u32,
    /// Tunnel frames waiting to go out together (BATCH frame).
    batch: Vec<u8>,
}

impl Peer {
    fn new(id: &str, now: Instant, t: &crate::Timeouts) -> Peer {
        let _ = id;
        Peer {
            on_relay: false,
            via: None,
            left_at: None,
            hs_init: None,
            hs_backoff: t.handshake,
            next_init_at: None,
            hs_resp: None,
            sess: None,
            ready: false,
            prev: None,
            info: None,
            up: false,
            epoch: 0,
            resend: VecDeque::new(),
            ctlq: VecDeque::new(),
            msgq: VecDeque::new(),
            blobq: VecDeque::new(),
            last_rx: now,
            last_tx: now,
            last_rx_direct: now,
            last_progress: now,
            peer_holds: false,
            last_reset_sent: None,
            direct: None,
            direct_next: now,
            direct_backoff: t.direct_retry,
            direct_deadline: None,
            path: Path::Tunnel,
            auth_failures: 0,
            batch: Vec::new(),
        }
    }
    fn direct_open(&self) -> bool {
        self.direct.as_ref().is_some_and(|d| d.open)
    }
    /// Initiate the handshake at `at`, or earlier when that was planned.
    fn init_by(&mut self, at: Instant) {
        self.next_init_at = Some(self.next_init_at.map_or(at, |e| e.min(at)));
    }
}

/// One relay connection of the engine (docs/PROTOCOL.md §13). The first is the
/// main relay, the others are the ones this device stays on; the order is the
/// priority.
struct RelayConn {
    rid: u32,
    url: String,
    tx: SyncSender<RelayOut>,
    queued: Arc<AtomicUsize>,
    /// Connected (a `welcome` may still be due).
    up: bool,
    /// Said `welcome` on the current connection: `room` is complete.
    welcomed: bool,
    /// The other connections in its room as it said (welcome, join, leave).
    room: BTreeSet<String>,
    /// Closed by a limit of the room (4008, 4030) and not over yet: a `welcome` ends a 4008; a 4030 ends when the
    /// connection after it has stayed welcomed for `CAP_OVER` (the relay says `welcome` before it counts the first message).
    cap: Option<RelayCap>,
    welcomed_at: Option<Instant>,
    thread: Option<JoinHandle<()>>,
}

/// A daily-limit (4030) notice ends after the connection has been welcomed this long without being closed again.
const CAP_OVER: Duration = Duration::from_secs(10);

/// The same relay address, however it is written.
fn same_url(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/').eq_ignore_ascii_case(b.trim().trim_end_matches('/'))
}

pub(crate) struct Engine {
    cfg: Config,
    me: String,
    room: [u8; 16],
    rx: Receiver<Ev>,
    tx: Sender<Ev>,
    out: Sender<RawEvent>,
    relays: Vec<RelayConn>,
    next_rid: u32,
    udp: Option<Udp>,
    provider: Option<Arc<str0m::crypto::CryptoProvider>>,
    peers: HashMap<String, Peer>,
    shared: Arc<Shared>,
    direct_allowed: bool,
    block_udp: bool,
    epochs: u64,
    stopping: bool,
}

impl Engine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: Config,
        me: String,
        rx: Receiver<Ev>,
        tx: Sender<Ev>,
        out: Sender<RawEvent>,
        shared: Arc<Shared>,
    ) -> Result<Engine, NetError> {
        let room = cfg.secrets.room_bytes();
        let direct_allowed = cfg.direct;
        let main = cfg.relay.clone();
        let lingers = cfg.relay_linger.clone();
        let mut e = Engine {
            cfg,
            me,
            room,
            rx,
            tx,
            out,
            relays: vec![],
            next_rid: 0,
            udp: None,
            provider: None,
            peers: HashMap::new(),
            shared,
            direct_allowed,
            block_udp: false,
            epochs: 0,
            stopping: false,
        };
        e.add_relay(&main)?;
        e.set_lingers(lingers, Instant::now());
        Ok(e)
    }

    fn emit(&self, e: RawEvent) {
        let n = match &e {
            RawEvent::Message { body, .. } => body.len(),
            RawEvent::Blob { data, .. } => data.len(),
            _ => 0,
        };
        self.shared.rx_pending.fetch_add(n, Ordering::Relaxed);
        let _ = self.out.send(e);
    }

    pub fn run(mut self) {
        loop {
            let now = Instant::now();
            let deadline = self.tick(now);
            if self.stopping {
                break;
            }
            let wait = deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(50));
            let first = if wait.is_zero() {
                match self.rx.try_recv() {
                    Ok(e) => Some(e),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(_) => break,
                }
            } else {
                match self.rx.recv_timeout(wait) {
                    Ok(e) => Some(e),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(_) => break,
                }
            };
            if let Some(e) = first {
                self.handle(e);
                for _ in 0..256 {
                    match self.rx.try_recv() {
                        Ok(e) => self.handle(e),
                        Err(_) => break,
                    }
                    if self.stopping {
                        break;
                    }
                }
            }
            if self.stopping {
                break;
            }
        }
        // Clean shutdown: tell connected peers, close direct paths, stop the relay thread.
        let ids: Vec<String> = self.peers.keys().cloned().collect();
        for id in ids {
            if self.peers[&id].up {
                self.queue_ctl(&id, json!({"c":"bye"}));
                self.pump(&id, Instant::now());
            }
            if let Some(d) = self.peers.get_mut(&id).and_then(|p| p.direct.as_mut()) {
                d.close();
            }
            self.poll_direct(&id, Instant::now());
        }
        for r in &self.relays {
            let _ = r.tx.send(RelayOut::Shutdown);
        }
        for r in &mut self.relays {
            if let Some(t) = r.thread.take() {
                let _ = t.join();
            }
        }
        let mut st = crate::lock(&self.shared.budgets);
        st.clear();
        self.shared.cv.notify_all();
    }

    // ------------------------------------------------------------- events in

    fn handle(&mut self, e: Ev) {
        let now = Instant::now();
        match e {
            Ev::Cmd(c) => self.on_cmd(c, now),
            Ev::Relay(rid, r) => self.on_relay(rid, r, now),
            Ev::Udp(data, src) => {
                if data.is_empty() || self.block_udp {
                    return;
                }
                let id = self.peers.iter().find(|(_, p)| p.direct.as_ref().is_some_and(|d| d.accepts(src, &data))).map(|(k, _)| k.clone());
                if let Some(id) = id {
                    if let Some(d) = self.peers.get_mut(&id).and_then(|p| p.direct.as_mut()) {
                        d.input(src, &data, now);
                    }
                    self.poll_direct(&id, now);
                }
            }
            Ev::Srflx(a) => {
                if let Some(u) = &mut self.udp {
                    u.srflx = a;
                }
            }
        }
    }

    fn on_cmd(&mut self, c: Cmd, now: Instant) {
        match c {
            Cmd::Send { peer, epoch, kind, body } => {
                let Some(p) = self.peers.get_mut(&peer) else { return };
                if !p.up || p.epoch != epoch {
                    return;
                }
                p.msgq.extend(fragments(kind, &body));
                self.pump(&peer, now);
            }
            Cmd::Blob { peer, epoch, stream, offset, data } => {
                let Some(p) = self.peers.get_mut(&peer) else { return };
                if !p.up || p.epoch != epoch {
                    return;
                }
                p.blobq.push_back(Unit::Blob { stream, offset, data });
                self.pump(&peer, now);
            }
            Cmd::SetDirect(on) => {
                self.direct_allowed = on;
                let ids: Vec<String> = self.peers.keys().cloned().collect();
                for id in ids {
                    let p = self.peers.get_mut(&id).unwrap();
                    if on {
                        p.direct_next = now;
                        p.direct_backoff = self.cfg.timeouts.direct_retry;
                    } else if p.direct.is_some() {
                        self.drop_direct(&id, "direct disabled", true, now);
                    }
                }
            }
            Cmd::BlockUdp(b) => self.block_udp = b,
            Cmd::LingerRelays(list) => self.set_lingers(list, now),
            Cmd::RelayReconnect => {
                for r in &self.relays {
                    let _ = r.tx.try_send(RelayOut::Reconnect { id: None });
                }
            }
            Cmd::Shutdown => self.stopping = true,
        }
    }

    /// May `id` get an entry (known already, or room left)?
    fn admit(&self, id: &str) -> bool {
        self.peers.contains_key(id) || self.peers.len() < MAX_PEERS
    }

    fn peer(&mut self, id: &str, now: Instant) -> &mut Peer {
        let t = self.cfg.timeouts.clone();
        self.peers.entry(id.to_string()).or_insert_with(|| Peer::new(id, now, &t))
    }

    fn on_relay(&mut self, rid: u32, r: RelayIn, now: Instant) {
        let Some(ri) = self.relays.iter().position(|x| x.rid == rid) else { return }; // a relay left meanwhile
        // Only the main relay speaks for the connection as a whole: the room
        // table of `room_presence`, the `Relay` and `Duplicate` events.
        let main = ri == 0;
        match r {
            RelayIn::Up => {
                self.relays[ri].up = true;
                if main {
                    self.emit(RawEvent::Relay { up: true, reason: String::new() });
                }
            }
            RelayIn::Down { reason, code } => {
                let c = &mut self.relays[ri];
                c.up = false;
                c.welcomed = false;
                c.welcomed_at = None;
                c.room.clear();
                c.cap = match code {
                    Some(code @ (4008 | 4030)) => Some(RelayCap { code, at_ms: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) }),
                    _ => None,
                };
                if main {
                    *crate::lock(&self.shared.room) = None;
                    match code {
                        Some(4000) => self.emit(RawEvent::Replaced),
                        Some(4001) => self.emit(RawEvent::Duplicate),
                        _ => {}
                    }
                    self.emit(RawEvent::Relay { up: false, reason });
                }
                self.route_all(now);
            }
            RelayIn::Welcome { peers, .. } => {
                // A peer first listed by a relay of lower priority waits a moment for
                // the main relay's list: it may be there too (PROTOCOL §13.2).
                let delay = if main || self.relays[0].welcomed { Duration::ZERO } else { self.cfg.timeouts.join_wait };
                let others: BTreeSet<String> = peers.into_iter().filter(|id| *id != self.me).collect();
                self.relays[ri].room = others.clone();
                self.relays[ri].welcomed = true;
                self.relays[ri].welcomed_at = Some(now);
                if self.relays[ri].cap.is_some_and(|c| c.code == 4008) {
                    self.relays[ri].cap = None;
                }
                if main {
                    *crate::lock(&self.shared.room) = Some(others.clone());
                }
                for id in &others {
                    if !self.admit(id) {
                        continue;
                    }
                    let p = self.peer(id, now);
                    p.left_at = None;
                    if p.sess.is_none() && p.hs_init.is_none() && p.hs_resp.is_none() {
                        p.init_by(now + delay);
                    }
                }
                self.route_all(now);
            }
            RelayIn::Join(id) => {
                if id == self.me || !self.admit(&id) {
                    return;
                }
                // Listed already: the same device connected again (the relay took the
                // old socket over); what was sent to the old socket is lost.
                let again = !self.relays[ri].room.insert(id.clone());
                if main {
                    if let Some(r) = crate::lock(&self.shared.room).as_mut() {
                        r.insert(id.clone());
                    }
                }
                let jw = self.cfg.timeouts.join_wait;
                let p = self.peer(&id, now);
                p.left_at = None;
                if p.sess.is_none() && p.hs_init.is_none() {
                    // The newcomer initiates; step in only if it does not.
                    p.init_by(now + jw);
                }
                self.route_peer(&id, now);
                if again && self.peers.get(&id).is_some_and(|p| p.sess.is_some() && p.path == Path::Tunnel) {
                    self.retransmit(&id, now);
                }
            }
            RelayIn::Leave(id) => {
                self.relays[ri].room.remove(&id);
                if main {
                    if let Some(r) = crate::lock(&self.shared.room).as_mut() {
                        r.remove(&id);
                    }
                }
                self.route_peer(&id, now);
                if let Some(p) = self.peers.get_mut(&id) {
                    if !p.on_relay {
                        p.left_at = Some(now);
                    }
                }
            }
            RelayIn::Duplicate => {}
            RelayIn::Notice(t) => {
                let t = if main { t } else { format!("{}: {t}", self.relays[ri].url) };
                self.emit(RawEvent::Notice(t));
            }
            RelayIn::Frame { from, data } => {
                if from != self.me {
                    self.on_frame(&from, data, false, now);
                }
            }
        }
        self.publish_relays();
    }

    // ------------------------------------------------------------- relays (docs/PROTOCOL.md §13)

    /// Start a relay connection (appended: the lowest priority so far).
    fn add_relay(&mut self, url: &str) -> Result<(), NetError> {
        let rid = self.next_rid;
        self.next_rid += 1;
        let (rtx, rrx) = mpsc::sync_channel(QUEUE);
        let queued = Arc::new(AtomicUsize::new(0));
        let params = RelayParams { url: url.to_string(), room: self.cfg.secrets.room.clone(), id: self.me.clone(), inst: self.cfg.instance.clone(), t: self.cfg.timeouts.clone(), linger: !self.relays.is_empty() };
        let (tx, q) = (self.tx.clone(), queued.clone());
        let thread = std::thread::Builder::new()
            .name("gleanash-net-relay".into())
            .spawn(move || crate::relay::run(params, rrx, q, move |e| tx.send(Ev::Relay(rid, e)).is_ok()))
            .map_err(|e| NetError::Io(e.to_string()))?;
        self.relays.push(RelayConn { rid, url: url.to_string(), tx: rtx, queued, up: false, welcomed: false, room: BTreeSet::new(), cap: None, welcomed_at: None, thread: Some(thread) });
        self.publish_relays();
        Ok(())
    }

    /// The relays to stay on besides the main one are exactly `list`, in this
    /// priority: connections are added or closed to match. Peers that were
    /// reachable only through a closed one are gone from the relay.
    fn set_lingers(&mut self, list: Vec<String>, now: Instant) {
        let main = self.relays[0].url.clone();
        let mut want: Vec<String> = vec![];
        for u in list {
            let u = u.trim().to_string();
            let ok = u.starts_with("ws://") || u.starts_with("wss://");
            if ok && !same_url(&u, &main) && !want.iter().any(|w| same_url(w, &u)) {
                want.push(u);
            }
        }
        let before = self.relays.len();
        let mut i = 1;
        while i < self.relays.len() {
            if want.iter().any(|w| same_url(w, &self.relays[i].url)) {
                i += 1;
            } else {
                // Dropping the sender ends the thread even when this cannot be queued.
                let r = self.relays.remove(i);
                let _ = r.tx.try_send(RelayOut::Shutdown);
            }
        }
        let closed = self.relays.len() < before;
        for w in &want {
            if !self.relays.iter().any(|r| same_url(&r.url, w)) {
                let _ = self.add_relay(w); // only a failure to start a thread
            }
        }
        self.relays[1..].sort_by_key(|r| want.iter().position(|w| same_url(w, &r.url)));
        if closed {
            let ids: Vec<String> = self.peers.keys().cloned().collect();
            for id in ids {
                self.route_peer(&id, now);
                if let Some(p) = self.peers.get_mut(&id) {
                    if !p.on_relay && p.left_at.is_none() {
                        p.left_at = Some(now);
                    }
                }
            }
        }
        self.publish_relays();
    }

    fn publish_relays(&self) {
        let v: Vec<RelayInfo> = self.relays.iter().enumerate().map(|(i, r)| RelayInfo { url: r.url.clone(), main: i == 0, up: r.up, welcomed: r.welcomed, peers: r.room.len(), cap: r.cap }).collect();
        *crate::lock(&self.shared.relays) = v;
    }

    /// Where is this peer reachable, and through which relay does its tunnel
    /// traffic go: the first relay, in priority order, that lists it. When it
    /// moves to a better relay (or comes back), what may have been lost on the
    /// way is sent again; the session itself carries on (frames are
    /// authenticated by it, not by the relay they crossed; duplicates are
    /// dropped by sequence number).
    fn route_peer(&mut self, id: &str, now: Instant) {
        let best = self.relays.iter().find(|r| r.up && r.room.contains(id)).map(|r| r.rid);
        let Some(p) = self.peers.get_mut(id) else { return };
        let (was_on, was_via) = (p.on_relay, p.via);
        p.on_relay = best.is_some();
        p.via = best;
        let arrived = best.is_some() && (!was_on || (was_via.is_some() && was_via != best));
        if arrived && p.sess.is_some() && p.path == Path::Tunnel {
            self.retransmit(id, now);
        }
    }

    fn route_all(&mut self, now: Instant) {
        let ids: Vec<String> = self.peers.keys().cloned().collect();
        for id in ids {
            self.route_peer(&id, now);
        }
    }

    /// The relay connection for a frame to `id`: the one it is listed on
    /// (first in priority), else the first connected one (the relay answers
    /// `gone` and the frame is resent later).
    fn relay_for(&self, id: &str) -> Option<&RelayConn> {
        self.relays.iter().find(|r| r.up && r.room.contains(id)).or_else(|| self.relays.iter().find(|r| r.up))
    }

    fn on_frame(&mut self, from: &str, data: Vec<u8>, via_direct: bool, now: Instant) {
        let Some(&ty) = data.first() else { return };
        match ty {
            INIT => {
                let me = self.me.clone();
                // Simultaneous INITs: the smaller id stays initiator.
                if self.peers.get(from).is_some_and(|p| p.hs_init.is_some()) && me.as_str() < from {
                    return;
                }
                let r = handshake::respond(
                    &self.room,
                    &self.cfg.secrets.psk,
                    &me,
                    from,
                    &data,
                    random(),
                    &handshake::new_mlkem_m(),
                );
                match r {
                    Ok((resp, f)) => {
                        let p = self.peer(from, now);
                        p.hs_init = None;
                        p.hs_resp = Some((resp, now));
                        p.last_rx = now;
                        self.send_raw(from, f);
                    }
                    Err(e) => self.auth_failed(from, &format!("init: {e:?}"), now),
                }
            }
            RESP => {
                let Some(p) = self.peers.get_mut(from) else { return };
                let Some((init, _)) = p.hs_init.take() else { return };
                match init.finish(&self.cfg.secrets.psk, &data) {
                    Ok((keys, fin)) => {
                        self.send_raw(from, fin);
                        self.start_session(from, keys, now);
                    }
                    Err(handshake::HsError::Unexpected) => self.peers.get_mut(from).unwrap().hs_init = Some((init, now)),
                    Err(e) => {
                        self.peers.get_mut(from).unwrap().hs_init = Some((init, now));
                        self.auth_failed(from, &format!("resp: {e:?}"), now);
                    }
                }
            }
            FIN => {
                let Some(p) = self.peers.get_mut(from) else { return };
                let Some((resp, _)) = p.hs_resp.take() else { return };
                match resp.confirm(&data) {
                    Ok(keys) => self.start_session(from, keys, now),
                    Err(e) => {
                        let p = self.peers.get_mut(from).unwrap();
                        p.hs_resp = Some((resp, now));
                        if e != handshake::HsError::Unexpected {
                            self.auth_failed(from, &format!("fin: {e:?}"), now);
                        }
                    }
                }
            }
            RESET => {
                let Some(tag) = frame::tag_of(&data) else { return };
                let Some(p) = self.peers.get_mut(from) else { return };
                if p.sess.as_ref().is_some_and(|s| s.tag() == tag) && p.hs_init.is_none() && p.hs_resp.is_none() {
                    // They lost our session: handshake again; the old one is resumed.
                    p.next_init_at = Some(now);
                }
            }
            frame::BATCH => {
                let mut i = 1;
                while i + 4 <= data.len() {
                    let n = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
                    if i + 4 + n > data.len() || n == 0 || data[i + 4] == frame::BATCH {
                        break;
                    }
                    self.on_frame(from, data[i + 4..i + 4 + n].to_vec(), via_direct, now);
                    i += 4 + n;
                }
            }
            DATA | BLOB | ACK => {
                let Some(tag) = frame::tag_of(&data) else { return };
                let window = self.cfg.window;
                let Some(p) = self.peers.get_mut(from) else { return };
                let Some(s) = p.sess.as_mut().filter(|s| s.tag() == tag) else {
                    let prev_tag = p.prev.as_ref().map(|s| s.tag());
                    if prev_tag != Some(tag) && p.last_reset_sent.is_none_or(|t| now - t > Duration::from_secs(1)) {
                        p.last_reset_sent = Some(now);
                        self.send_raw(from, frame::reset(tag));
                    }
                    return;
                };
                p.last_rx = now;
                if via_direct {
                    p.last_rx_direct = now;
                }
                if ty == ACK {
                    let before = s.inflight();
                    if let Some((released, flags)) = s.on_ack(&data) {
                        if s.inflight() < before || s.inflight() == 0 {
                            p.last_progress = now;
                        }
                        p.peer_holds = flags & ACK_HOLD != 0;
                        if released > 0 {
                            self.release(from, released);
                        }
                        if flags & ACK_PING != 0 {
                            let hold = self.shared.rx_pending.load(Ordering::Relaxed) > window;
                            let p = self.peers.get_mut(from).unwrap();
                            let s = p.sess.as_mut().unwrap();
                            let a = if hold { s.make_hold_ack() } else { s.make_ack(0) };
                            self.send_session(from, a);
                        }
                        self.pump(from, now);
                    }
                    return;
                }
                match s.on_frame(&data, now, 2 * window) {
                    Ok(ds) => {
                        for d in ds {
                            self.deliver(from, d, now);
                        }
                    }
                    Err(RxError::Auth) => self.auth_failed(from, "frame", now),
                    Err(RxError::TooBig) => self.emit(RawEvent::Notice(format!("message from {from} too big; dropped"))),
                    Err(_) => {}
                }
            }
            _ => {}
        }
    }

    fn auth_failed(&mut self, from: &str, what: &str, now: Instant) {
        if !self.admit(from) {
            return;
        }
        let p = self.peer(from, now);
        p.auth_failures += 1;
        let n = p.auth_failures;
        if n <= 3 || n.is_power_of_two() {
            self.emit(RawEvent::AuthFailed { peer: from.to_string(), detail: what.to_string(), count: n });
        }
    }

    // ------------------------------------------------------------- sessions

    /// Drop the session and everything queued on it, then handshake again.
    /// Used when a direct -> tunnel downgrade leaves BLOB frames that the
    /// relay's hard cap would refuse: they must not be retransmitted, and the
    /// reliable sequence cannot simply skip them.
    fn reset_session(&mut self, id: &str, now: Instant) {
        let Some(p) = self.peers.get_mut(id) else { return };
        p.sess = None;
        p.prev = None;
        p.ready = false;
        p.resend.clear();
        p.ctlq.clear();
        p.msgq.clear();
        p.blobq.clear();
        p.batch.clear();
        p.hs_init = None;
        p.hs_resp = None;
        p.next_init_at = Some(now);
        p.last_progress = now;
        // Unblock senders waiting on the old session's window. The peer is
        // still `up` until the fresh open, so on_open emits PeerDown/PeerUp
        // and the sync layer starts over (hello, resume from disk offsets).
        let mut b = crate::lock(&self.shared.budgets);
        b.remove(id);
        self.shared.cv.notify_all();
    }

    fn start_session(&mut self, id: &str, keys: SessionKeys, now: Instant) {
        let inst = self.cfg.instance.clone();
        let dev = self.cfg.device.clone();
        let kind = self.cfg.kind.clone();
        let p = self.peers.get_mut(id).unwrap();
        p.hs_backoff = self.cfg.timeouts.handshake;
        p.next_init_at = None;
        p.hs_init = None;
        p.hs_resp = None;
        if let Some(old) = p.sess.take() {
            p.prev = Some(old);
        }
        let prev = p.prev.as_ref().map(|s| json!({"sid": hex(&s.keys.sid), "upto": s.recv_next()}));
        let mut s = Session::new(keys);
        p.ready = false;
        p.last_rx = now;
        p.last_progress = now;
        let open = json!({"c":"open","proto":1,"dev":dev,"kind":kind,"inst":inst,"prev":prev});
        let mut frames = vec![];
        for u in fragments(KIND_CTL, open.to_string().as_bytes()) {
            frames.push(s.seal(&u));
        }
        p.sess = Some(s);
        for f in frames {
            self.send_session(id, f);
        }
        self.flush_batch(id);
    }

    fn on_open(&mut self, id: &str, v: &Value, now: Instant) {
        let p = self.peers.get_mut(id).unwrap();
        p.ready = true;
        let their_prev = v["prev"]["sid"].as_str().map(str::to_string);
        let upto = v["prev"]["upto"].as_u64().unwrap_or(0);
        let resumed = p.up && their_prev.is_some() && p.prev.as_ref().map(|s| hex(&s.keys.sid)) == their_prev;
        let info = PeerInfo { device: v["dev"].as_str().unwrap_or("").to_string(), kind: v["kind"].as_str().unwrap_or("").to_string() };
        if resumed {
            let mut old = p.prev.take().unwrap();
            let units = old.take_units(upto);
            // Unacknowledged frames of the old session go first, in their order.
            for u in units.into_iter().rev() {
                p.resend.push_front(u);
            }
            p.info = Some(info);
            self.pump(id, now);
            return;
        }
        let was_up = p.up;
        if let Some(old) = p.prev.take() {
            drop(old);
        }
        if was_up {
            self.peer_down(id, "peer restarted", false);
        }
        let p = self.peers.get_mut(id).unwrap();
        p.info = Some(info);
        p.up = true;
        self.epochs += 1;
        p.epoch = self.epochs;
        let epoch = p.epoch;
        let path = p.path;
        let (device, kind) = (p.info.as_ref().unwrap().device.clone(), p.info.as_ref().unwrap().kind.clone());
        {
            let mut b = crate::lock(&self.shared.budgets);
            b.insert(id.to_string(), crate::Budget { used: 0, epoch });
            self.shared.cv.notify_all();
        }
        self.emit(RawEvent::PeerUp { peer: id.to_string(), device, kind, path });
        self.pump(id, now);
    }

    /// Forget a peer's connection; with `forget`, the state entirely.
    fn peer_down(&mut self, id: &str, reason: &str, forget: bool) {
        let Some(p) = self.peers.get_mut(id) else { return };
        let was_up = p.up;
        p.up = false;
        p.resend.clear();
        p.ctlq.clear();
        p.msgq.clear();
        p.blobq.clear();
        p.prev = None;
        if forget {
            if let Some(d) = p.direct.as_mut() {
                d.close();
            }
            self.peers.remove(id);
        }
        {
            let mut b = crate::lock(&self.shared.budgets);
            b.remove(id);
            self.shared.cv.notify_all();
        }
        if was_up {
            self.emit(RawEvent::PeerDown { peer: id.to_string(), reason: reason.to_string() });
        }
    }

    fn release(&self, id: &str, n: usize) {
        let mut b = crate::lock(&self.shared.budgets);
        if let Some(x) = b.get_mut(id) {
            x.used = x.used.saturating_sub(n);
        }
        self.shared.cv.notify_all();
    }

    fn deliver(&mut self, id: &str, d: Delivery, now: Instant) {
        match d {
            Delivery::Blob { stream, offset, data } => {
                if self.peers[id].up {
                    self.emit(RawEvent::Blob { peer: id.to_string(), stream, offset, data });
                }
            }
            Delivery::Message { kind: KIND_APP, body } => {
                if self.peers[id].up {
                    self.emit(RawEvent::Message { peer: id.to_string(), body });
                }
            }
            Delivery::Message { body, .. } => {
                let Ok(v) = serde_json::from_slice::<Value>(&body) else { return };
                self.on_ctl(id, &v, now);
            }
        }
    }

    fn on_ctl(&mut self, id: &str, v: &Value, now: Instant) {
        match v["c"].as_str().unwrap_or("") {
            "open" => self.on_open(id, v, now),
            "bye" => self.peer_down(id, "bye", true),
            "sdp" => self.on_sdp(id, v, now),
            "cand" => {
                if let Some(d) = self.peers.get_mut(id).and_then(|p| p.direct.as_mut()) {
                    d.add_candidate(v["cand"].as_str().unwrap_or(""));
                    self.poll_direct(id, now);
                }
            }
            "rtc_close" => {
                if self.peers.get(id).is_some_and(|p| p.direct.is_some()) {
                    self.drop_direct(id, "peer closed direct path", false, now);
                }
                let p = self.peers.get_mut(id).unwrap();
                p.direct_next = now + p.direct_backoff;
            }
            _ => {}
        }
    }

    fn queue_ctl(&mut self, id: &str, v: Value) {
        if let Some(p) = self.peers.get_mut(id) {
            p.ctlq.extend(fragments(KIND_CTL, v.to_string().as_bytes()));
        }
    }

    // ------------------------------------------------------------- direct path

    fn ensure_udp(&mut self) -> bool {
        if self.udp.is_some() {
            return true;
        }
        let Ok(u) = Udp::bind() else { return false };
        let Ok(sock) = u.sock.try_clone() else { return false };
        let tx = self.tx.clone();
        let stun = self.cfg.stun.clone();
        let st = self.cfg.timeouts.stun;
        std::thread::Builder::new()
            .name("gleanash-net-udp".into())
            .spawn(move || {
                if let Some(s) = stun.filter(|s| !s.is_empty()) {
                    let a = crate::rtc::stun_srflx(&sock, &s, st);
                    if tx.send(Ev::Srflx(a)).is_err() {
                        return;
                    }
                }
                crate::rtc::udp_thread(sock, move |d, a| tx.send(Ev::Udp(d, a)).is_ok());
            })
            .ok();
        self.udp = Some(u);
        self.provider = Some(Arc::new(str0m::crypto::from_feature_flags()));
        true
    }

    fn maybe_offer(&mut self, id: &str, now: Instant) {
        let me = self.me.clone();
        let ice = self.cfg.timeouts.ice;
        let Some(p) = self.peers.get(id) else { return };
        if !self.direct_allowed || !p.up || !p.ready || p.direct.is_some() || now < p.direct_next || me.as_str() >= id {
            return;
        }
        if !self.ensure_udp() {
            return;
        }
        let r = Direct::offer(self.provider.as_ref().unwrap(), self.udp.as_ref().unwrap(), now);
        let p = self.peers.get_mut(id).unwrap();
        match r {
            Ok((d, sdp)) => {
                p.direct = Some(d);
                p.direct_deadline = Some(now + ice);
                self.queue_ctl(id, json!({"c":"sdp","type":"offer","sdp":sdp}));
                self.poll_direct(id, now);
            }
            Err(_) => {
                p.direct_next = now + p.direct_backoff;
            }
        }
    }

    fn on_sdp(&mut self, id: &str, v: &Value, now: Instant) {
        let sdp = v["sdp"].as_str().unwrap_or("");
        let ice = self.cfg.timeouts.ice;
        if v["type"] == "offer" {
            if !self.direct_allowed || !self.ensure_udp() {
                self.queue_ctl(id, json!({"c":"rtc_close"}));
                return;
            }
            if self.peers[id].direct.is_some() {
                self.drop_direct(id, "new offer", false, now);
            }
            match Direct::answer(self.provider.as_ref().unwrap(), self.udp.as_ref().unwrap(), sdp, now) {
                Ok((d, ans)) => {
                    let p = self.peers.get_mut(id).unwrap();
                    p.direct = Some(d);
                    p.direct_deadline = Some(now + ice);
                    self.queue_ctl(id, json!({"c":"sdp","type":"answer","sdp":ans}));
                    self.poll_direct(id, now);
                }
                Err(_) => self.queue_ctl(id, json!({"c":"rtc_close"})),
            }
        } else if let Some(d) = self.peers.get_mut(id).and_then(|p| p.direct.as_mut()) {
            if d.accept_answer(sdp).is_err() {
                self.drop_direct(id, "bad answer", true, now);
            } else {
                self.poll_direct(id, now);
            }
        }
    }

    /// Run str0m for one peer: transmit, handle events. Returns its deadline.
    fn poll_direct(&mut self, id: &str, now: Instant) -> Option<Instant> {
        let block = self.block_udp;
        let sock = self.udp.as_ref().map(|u| &u.sock)?;
        let p = self.peers.get_mut(id)?;
        let d = p.direct.as_mut()?;
        let mut evs = vec![];
        let next = d.poll(sock, block, &mut evs);
        for e in evs {
            match e {
                RtcEv::Open => {
                    let p = self.peers.get_mut(id).unwrap();
                    p.direct_deadline = None;
                    p.direct_backoff = self.cfg.timeouts.direct_retry;
                    p.last_rx_direct = now;
                    if p.path != Path::Direct {
                        p.path = Path::Direct;
                        self.emit(RawEvent::Path { peer: id.to_string(), path: Path::Direct });
                    }
                    self.pump(id, now);
                }
                RtcEv::Data(d) => self.on_frame(id, d, true, now),
                RtcEv::Closed(why) => {
                    if self.peers.get(id).is_some_and(|p| p.direct.is_some()) {
                        self.drop_direct(id, &why, true, now);
                    }
                    return None;
                }
            }
        }
        Some(next)
    }

    /// Leave the direct path: back to the tunnel, resend what was in flight.
    fn drop_direct(&mut self, id: &str, _why: &str, tell: bool, now: Instant) {
        let Some(p) = self.peers.get_mut(id) else { return };
        let Some(mut d) = p.direct.take() else { return };
        d.close();
        let mut sink = vec![];
        if let Some(u) = &self.udp {
            d.poll(&u.sock, self.block_udp, &mut sink);
        }
        p.direct_deadline = None;
        p.direct_next = now + p.direct_backoff;
        p.direct_backoff = (p.direct_backoff * 2).min(self.cfg.timeouts.direct_retry_max);
        if p.path == Path::Direct {
            p.path = Path::Tunnel;
            self.emit(RawEvent::Path { peer: id.to_string(), path: Path::Tunnel });
        }
        if tell && self.peers[id].up {
            self.queue_ctl(id, json!({"c":"rtc_close"}));
        }
        // A batch queued while direct may hold a BLOB frame the relay would
        // refuse; the unacked frames are checked by retransmit().
        if let Some(p) = self.peers.get_mut(id) {
            p.batch.clear();
        }
        self.retransmit(id, now);
    }

    // ------------------------------------------------------------- sending

    fn relay_writable(&self, id: &str) -> bool {
        self.relay_for(id).is_some_and(|r| r.queued.load(Ordering::Relaxed) < QUEUE - 2)
    }

    fn to_relay(&self, id: &str, f: Vec<u8>) -> bool {
        let Some(r) = self.relay_for(id) else { return false };
        r.queued.fetch_add(1, Ordering::Relaxed);
        match r.tx.try_send(RelayOut::Frame { to: id.to_string(), data: f }) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                r.queued.fetch_sub(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Handshake frames: over the relay (or the direct path if that is all there is).
    fn send_raw(&mut self, id: &str, f: Vec<u8>) {
        if !self.to_relay(id, f.clone()) {
            if let Some(d) = self.peers.get_mut(id).and_then(|p| p.direct.as_mut()).filter(|d| d.open) {
                d.write(&f);
            }
        }
        if let Some(p) = self.peers.get_mut(id) {
            p.last_tx = Instant::now();
        }
        self.poll_direct(id, Instant::now());
    }

    /// A session frame on the current path. False if that path cannot take it now.
    fn send_session(&mut self, id: &str, f: Vec<u8>) -> bool {
        let Some(p) = self.peers.get_mut(id) else { return false };
        p.last_tx = Instant::now();
        if p.path == Path::Tunnel && blob_over_cap(&f) {
            // Defence in depth: retransmit()/pump() reset the session before
            // this point. Never hand such a frame to the relay.
            return false;
        }
        if p.path == Path::Direct {
            return p.direct.as_mut().is_some_and(|d| d.write(&f));
        }
        // Tunnel: pack small frames into one relay message (cost and speed:
        // the relay handles and bills per message).
        if f.len() > BATCH_MAX / 2 {
            if !self.flush_batch(id) {
                return false;
            }
            return self.to_relay(id, f);
        }
        if p.batch.len() + 4 + f.len() > BATCH_MAX && !self.flush_batch(id) {
            return false;
        }
        let p = self.peers.get_mut(id).unwrap();
        if p.batch.is_empty() {
            p.batch.push(frame::BATCH);
        }
        p.batch.extend_from_slice(&(f.len() as u32).to_be_bytes());
        p.batch.extend_from_slice(&f);
        true
    }

    /// Send the pending tunnel batch; false if the relay cannot take it now.
    fn flush_batch(&mut self, id: &str) -> bool {
        let Some(p) = self.peers.get_mut(id) else { return false };
        if p.batch.is_empty() {
            return true;
        }
        let b = std::mem::take(&mut p.batch);
        // A batch of one frame goes as the frame itself.
        let single = u32::from_be_bytes(b[1..5].try_into().unwrap()) as usize + 5 == b.len();
        let f = if single { b[5..].to_vec() } else { b.clone() };
        if self.to_relay(id, f) {
            return true;
        }
        if self.relay_for(id).is_none() {
            return true; // dropped: resent from the unacknowledged buffer later
        }
        self.peers.get_mut(id).unwrap().batch = b;
        false
    }

    fn writable(&mut self, id: &str) -> bool {
        let relay = self.relay_writable(id);
        let Some(p) = self.peers.get_mut(id) else { return false };
        if p.path == Path::Direct {
            p.direct.as_mut().is_some_and(|d| d.writable())
        } else {
            relay
        }
    }

    fn retransmit(&mut self, id: &str, now: Instant) {
        let reset = self.peers.get(id).is_some_and(|p| {
            p.path == Path::Tunnel
                && p.sess.as_ref().is_some_and(|s| s.unacked_frames().iter().any(|f| blob_over_cap(f)))
        });
        if reset {
            self.reset_session(id, now);
            return;
        }
        let Some(p) = self.peers.get_mut(id) else { return };
        let Some(s) = p.sess.as_ref() else { return };
        p.last_progress = now;
        for f in s.unacked_frames() {
            if !self.send_session(id, f) {
                break; // the rest goes when the path clears (retransmit timer)
            }
        }
        self.flush_batch(id);
    }

    /// Send queued units while the window and the path allow.
    fn pump(&mut self, id: &str, now: Instant) {
        let window = self.cfg.window;
        loop {
            if !self.writable(id) {
                break;
            }
            let (u, over_cap) = {
                let Some(p) = self.peers.get_mut(id) else { return };
                let Some(s) = p.sess.as_mut() else { return };
                let q = if !p.resend.is_empty() {
                    &mut p.resend
                } else if !p.ctlq.is_empty() {
                    &mut p.ctlq
                } else if !p.ready || !p.up {
                    break;
                } else if !p.msgq.is_empty() {
                    &mut p.msgq
                } else if !p.blobq.is_empty() {
                    &mut p.blobq
                } else {
                    break;
                };
                let len = Session::frame_len(q.front().unwrap());
                if !s.fits(len, window) {
                    break;
                }
                let u = q.pop_front().unwrap();
                if s.inflight() == 0 {
                    p.last_progress = now;
                }
                let over = p.path == Path::Tunnel
                    && matches!(&u, Unit::Blob { offset, data, .. } if *offset + data.len() as u64 > frame::RELAY_BLOB_CAP);
                (u, over)
            };
            if over_cap {
                self.reset_session(id, now);
                return;
            }
            let f = {
                let p = self.peers.get_mut(id).unwrap();
                let s = p.sess.as_mut().unwrap();
                s.seal(&u)
            };
            self.send_session(id, f);
        }
        self.flush_batch(id);
        self.poll_direct(id, now);
    }

    // ------------------------------------------------------------- timers

    /// Periodic work; returns the next deadline.
    fn tick(&mut self, now: Instant) -> Instant {
        let t = self.cfg.timeouts.clone();
        let window = self.cfg.window;
        let hold = self.shared.rx_pending.load(Ordering::Relaxed) > window;
        let mut next = now + Duration::from_millis(50);
        let mut cap_over = false;
        for r in &mut self.relays {
            if r.cap.is_some() && r.welcomed_at.is_some_and(|w| now.saturating_duration_since(w) >= CAP_OVER) {
                r.cap = None;
                cap_over = true;
            }
        }
        if cap_over {
            self.publish_relays();
        }
        let ids: Vec<String> = self.peers.keys().cloned().collect();
        for id in ids {
            // direct path timers
            if let Some(d) = self.peers.get_mut(&id).and_then(|p| p.direct.as_mut()) {
                d.timeout(now);
                if let Some(n) = self.poll_direct(&id, now) {
                    next = next.min(n);
                }
            }
            let Some(p) = self.peers.get_mut(&id) else { continue };
            if p.direct_deadline.is_some_and(|d| now > d) {
                self.drop_direct(&id, "ice timeout", true, now);
            }
            self.maybe_offer(&id, now);

            let Some(p) = self.peers.get_mut(&id) else { continue };
            // gone from the relay and no direct path
            if !p.on_relay && !p.direct_open() && p.left_at.is_some_and(|l| now - l > t.leave_grace) {
                self.peer_down(&id, "left", true);
                continue;
            }
            // silent too long
            if (p.up || p.sess.is_some()) && now - p.last_rx > t.peer_timeout {
                self.peer_down(&id, "timeout", true);
                continue;
            }
            if p.sess.is_none() && !p.up && !p.on_relay && p.hs_init.is_none() && p.hs_resp.is_none() && now - p.last_rx > t.peer_timeout {
                self.peers.remove(&id);
                continue;
            }
            // handshakes
            if p.hs_resp.as_ref().is_some_and(|(_, at)| now - *at > t.handshake_max) {
                p.hs_resp = None;
            }
            if let Some((_, at)) = &p.hs_init {
                if now - *at > p.hs_backoff {
                    p.hs_init = None;
                    p.hs_backoff = (p.hs_backoff * 2).min(t.handshake_max);
                    p.next_init_at = Some(now);
                }
            }
            if p.next_init_at.is_some_and(|n| now >= n) && p.hs_init.is_none() && (p.on_relay || p.direct_open()) {
                p.next_init_at = None;
                let me = self.me.clone();
                match handshake::initiate(
                    &self.room,
                    &self.cfg.secrets.psk,
                    &me,
                    &id,
                    random(),
                    &handshake::new_mlkem_seed(),
                ) {
                    Ok((init, f)) => {
                        self.peers.get_mut(&id).unwrap().hs_init = Some((init, now));
                        self.send_raw(&id, f);
                    }
                    Err(e) => self.auth_failed(&id, &format!("initiate: {e:?}"), now),
                }
            }
            let Some(p) = self.peers.get_mut(&id) else { continue };
            let Some(s) = p.sess.as_mut() else { continue };
            // acknowledgements (held while the app is behind)
            let due = s.ack_urgent || s.since_ack >= t.ack_bytes || s.ack_pending_since.is_some_and(|a| now - a >= t.ack_delay);
            if due && !hold {
                let a = s.make_ack(0);
                self.send_session(&id, a);
            } else if hold && now - p.last_tx > Duration::from_secs(1) {
                // Still here, just slow: a keep-alive that releases nothing.
                let a = s.make_hold_ack();
                self.send_session(&id, a);
            } else if s.ack_pending_since.is_some() {
                next = next.min(now + t.ack_delay);
            }
            let Some(p) = self.peers.get_mut(&id) else { continue };
            let Some(s) = p.sess.as_mut() else { continue };
            // keep-alive probe
            if now - p.last_tx > t.peer_keepalive && now - p.last_rx > t.peer_keepalive {
                let a = s.make_hold_ack_ping(hold);
                self.send_session(&id, a);
            }
            // nothing acknowledged for a while
            let Some(p) = self.peers.get_mut(&id) else { continue };
            let stalled = p.sess.as_ref().is_some_and(|s| s.unacked_len() > 0) && !p.peer_holds && now - p.last_progress > t.rto;
            if stalled {
                if p.path == Path::Direct && now - p.last_rx_direct > t.direct_stall {
                    self.drop_direct(&id, "direct path stalled", true, now);
                } else {
                    self.retransmit(&id, now);
                }
            }
            self.pump(&id, now);
        }
        next
    }
}

/// Engine-side helpers on Session that need engine flags.
trait HoldAck {
    fn make_hold_ack(&mut self) -> Vec<u8>;
    fn make_hold_ack_ping(&mut self, hold: bool) -> Vec<u8>;
}

impl HoldAck for Session {
    fn make_hold_ack(&mut self) -> Vec<u8> {
        self.make_ack_upto(None, ACK_HOLD)
    }
    fn make_hold_ack_ping(&mut self, hold: bool) -> Vec<u8> {
        if hold {
            self.make_ack_upto(None, ACK_HOLD | ACK_PING)
        } else {
            self.make_ack(ACK_PING)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob_frame(offset: u64, payload: usize) -> Vec<u8> {
        let mut f = vec![0u8; frame::BLOB_OVERHEAD + payload];
        f[0] = BLOB;
        f[17..25].copy_from_slice(&offset.to_be_bytes());
        f
    }

    #[test]
    fn blob_cap_is_checked_from_the_plaintext_header() {
        let cap = frame::RELAY_BLOB_CAP;
        assert!(!blob_over_cap(&blob_frame(cap - 2, 2)), "exactly at the cap passes");
        assert!(blob_over_cap(&blob_frame(cap - 1, 2)), "one byte past the cap is refused");
        assert!(blob_over_cap(&blob_frame(cap, 1)));
        assert!(!blob_over_cap(&blob_frame(0, 64 * 1024)), "ordinary chunk");
        let mut data = blob_frame(0, 64 * 1024);
        data[0] = DATA;
        assert!(!blob_over_cap(&data), "DATA is not a BLOB");
        assert!(!blob_over_cap(&blob_frame(cap, 0)[..frame::BLOB_OVERHEAD - 1]), "short header is ignored");
    }
}
