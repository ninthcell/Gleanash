//! One authenticated session's reliable, ordered stream (docs/PROTOCOL.md §5).
//! Path-agnostic: frames may go out on the relay tunnel or the DataChannel,
//! may be resent on another path after a path change, may arrive twice or
//! out of order across paths. The receiver delivers each sequence number
//! exactly once, in order; the sender keeps every frame until it is
//! acknowledged and never has more than `window` bytes unacknowledged
//! (the tunnel's credit-based flow control, used on both paths).

use crate::frame::{self, Dir, Opened, MAX_PLAIN};
use crate::handshake::SessionKeys;
use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

/// Plaintext flag byte of a DATA frame.
pub const MORE: u8 = 0x80;
pub const KIND_APP: u8 = 0;
pub const KIND_CTL: u8 = 1;
/// ACK flags.
pub const ACK_PING: u8 = 1;

/// A unit of the stream before it gets its sequence number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unit {
    /// flags ‖ body, at most MAX_PLAIN bytes.
    Data(Vec<u8>),
    Blob { stream: u32, offset: u64, data: Vec<u8> },
}

impl Unit {
    pub fn blob_len(&self) -> usize {
        match self {
            Unit::Blob { data, .. } => data.len(),
            _ => 0,
        }
    }
}

/// Split a message into DATA units (fragments carry MORE except the last).
pub fn fragments(kind: u8, body: &[u8]) -> Vec<Unit> {
    let room = MAX_PLAIN - 1;
    let mut out = vec![];
    let mut i = 0;
    loop {
        let end = (i + room).min(body.len());
        let mut p = Vec::with_capacity(1 + end - i);
        p.push(kind | if end < body.len() { MORE } else { 0 });
        p.extend_from_slice(&body[i..end]);
        out.push(Unit::Data(p));
        i = end;
        if i >= body.len() {
            return out;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    Message { kind: u8, body: Vec<u8> },
    Blob { stream: u32, offset: u64, data: Vec<u8> },
}

#[derive(Debug, PartialEq, Eq)]
pub enum RxError {
    /// Failed authentication (tampered, wrong key, other session).
    Auth,
    /// Already delivered (a retransmission or a replay): dropped.
    Duplicate,
    /// Too far ahead of what was delivered: dropped, the sender resends.
    TooFar,
    /// A reassembled message exceeded the limit.
    TooBig,
}

pub struct Session {
    pub keys: SessionKeys,
    tx: Dir,
    rx: Dir,
    // sending
    next_seq: u64,
    /// (seq, frame, blob payload bytes in it)
    unacked: VecDeque<(u64, Vec<u8>, usize)>,
    inflight: usize,
    next_actr: u64,
    last_ack_upto: u64,
    // receiving
    recv_next: u64,
    reorder: BTreeMap<u64, Opened>,
    reorder_bytes: usize,
    last_actr_rx: Option<u64>,
    frag: [Vec<u8>; 2],
    /// Bytes delivered since the last ACK we sent, and when the oldest of them arrived.
    pub since_ack: usize,
    pub ack_pending_since: Option<Instant>,
    /// A duplicate arrived: the sender is resending; ack soon.
    pub ack_urgent: bool,
    pub max_message: usize,
}

impl Session {
    pub fn new(keys: SessionKeys) -> Session {
        Session {
            tx: Dir::new(&keys.tx, keys.tag),
            rx: Dir::new(&keys.rx, keys.tag),
            keys,
            next_seq: 0,
            unacked: VecDeque::new(),
            inflight: 0,
            next_actr: 0,
            last_ack_upto: 0,
            recv_next: 0,
            reorder: BTreeMap::new(),
            reorder_bytes: 0,
            last_actr_rx: None,
            frag: [vec![], vec![]],
            since_ack: 0,
            ack_pending_since: None,
            ack_urgent: false,
            max_message: 64 << 20,
        }
    }

    pub fn tag(&self) -> [u8; 4] {
        self.keys.tag
    }
    pub fn inflight(&self) -> usize {
        self.inflight
    }
    pub fn unacked_len(&self) -> usize {
        self.unacked.len()
    }
    /// Sequence numbers below this were delivered to us (what an ACK says).
    pub fn recv_next(&self) -> u64 {
        self.recv_next
    }
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Room in the window for a frame of `len` bytes (one frame always fits
    /// into an empty window, so oversize windows cannot deadlock).
    pub fn fits(&self, len: usize, window: usize) -> bool {
        self.inflight == 0 || self.inflight + len <= window
    }

    pub fn frame_len(u: &Unit) -> usize {
        match u {
            Unit::Data(p) => frame::DATA_HDR + p.len() + 16,
            Unit::Blob { data, .. } => frame::BLOB_OVERHEAD + data.len(),
        }
    }

    /// Give the unit its sequence number and seal it; it stays buffered
    /// until acknowledged.
    pub fn seal(&mut self, u: &Unit) -> Vec<u8> {
        let seq = self.next_seq;
        self.next_seq += 1;
        let (f, blob) = match u {
            Unit::Data(p) => (self.tx.seal_data(seq, p), 0),
            Unit::Blob { stream, offset, data } => (self.tx.seal_blob(seq, *stream, *offset, data), data.len()),
        };
        self.inflight += f.len();
        self.unacked.push_back((seq, f.clone(), blob));
        f
    }

    /// Everything not yet acknowledged, oldest first (to resend after a path change).
    pub fn unacked_frames(&self) -> Vec<Vec<u8>> {
        self.unacked.iter().map(|(_, f, _)| f.clone()).collect()
    }

    /// Our unacknowledged units from `from_seq` on, back in plain form
    /// (to carry them into a new session when this one is replaced).
    pub fn take_units(&mut self, from_seq: u64) -> Vec<Unit> {
        let mut out = vec![];
        for (seq, f, _) in self.unacked.drain(..) {
            if seq < from_seq {
                continue;
            }
            match self.tx.open(&f) {
                Some(Opened::Data { plain, .. }) => out.push(Unit::Data(plain)),
                Some(Opened::Blob { stream, offset, payload, .. }) => out.push(Unit::Blob { stream, offset, data: payload }),
                None => {}
            }
        }
        self.inflight = 0;
        out
    }

    /// Blob payload bytes still unacknowledged (returned to the sender's
    /// budget when a session is dropped).
    pub fn unacked_blob_bytes(&self) -> usize {
        self.unacked.iter().map(|x| x.2).sum()
    }

    pub fn make_ack(&mut self, flags: u8) -> Vec<u8> {
        self.make_ack_upto(Some(self.recv_next), flags)
    }

    /// An ACK for `upto` (None: repeat the last one, releasing nothing new).
    pub fn make_ack_upto(&mut self, upto: Option<u64>, flags: u8) -> Vec<u8> {
        let u = upto.unwrap_or(self.last_ack_upto);
        let a = self.tx.seal_ack(self.next_actr, u, flags);
        self.next_actr += 1;
        if upto.is_some() {
            self.last_ack_upto = u;
            self.since_ack = 0;
            self.ack_pending_since = None;
            self.ack_urgent = false;
        }
        a
    }

    /// An ACK from the peer. Returns (blob bytes released, ping flags) or
    /// None if it is not authentic or is older than one already seen.
    pub fn on_ack(&mut self, f: &[u8]) -> Option<(usize, u8)> {
        let (actr, upto, flags) = self.rx.open_ack(f)?;
        if self.last_actr_rx.is_some_and(|l| actr <= l) || upto > self.next_seq {
            return None;
        }
        self.last_actr_rx = Some(actr);
        let mut released = 0;
        while self.unacked.front().is_some_and(|x| x.0 < upto) {
            let (_, fr, blob) = self.unacked.pop_front().unwrap();
            self.inflight -= fr.len();
            released += blob;
        }
        Some((released, flags))
    }

    /// A DATA or BLOB frame. Delivers everything that became in-order.
    /// `max_ahead` bounds the reorder buffer (bytes).
    pub fn on_frame(&mut self, f: &[u8], now: Instant, max_ahead: usize) -> Result<Vec<Delivery>, RxError> {
        // Already delivered: drop without decrypting (a forged header gains nothing but an ACK).
        if f.len() >= frame::DATA_HDR {
            let seq = u64::from_be_bytes(f[5..13].try_into().unwrap());
            if seq < self.recv_next || self.reorder.contains_key(&seq) {
                self.ack_urgent = true;
                return Err(RxError::Duplicate);
            }
        }
        let o = self.rx.open(f).ok_or(RxError::Auth)?;
        let seq = match &o {
            Opened::Data { seq, .. } | Opened::Blob { seq, .. } => *seq,
        };
        if seq < self.recv_next || self.reorder.contains_key(&seq) {
            self.ack_urgent = true;
            return Err(RxError::Duplicate);
        }
        if seq > self.recv_next {
            if self.reorder_bytes + f.len() > max_ahead {
                return Err(RxError::TooFar);
            }
            self.reorder_bytes += f.len();
            self.reorder.insert(seq, o);
            return Ok(vec![]);
        }
        let mut out = vec![];
        let mut next = Some(o);
        while let Some(o) = next.take() {
            self.recv_next += 1;
            self.deliver(o, &mut out)?;
            if let Some(o) = self.reorder.remove(&self.recv_next) {
                self.reorder_bytes -= match &o {
                    Opened::Data { plain, .. } => frame::DATA_HDR + plain.len() + 16,
                    Opened::Blob { payload, .. } => frame::BLOB_OVERHEAD + payload.len(),
                };
                next = Some(o);
            }
        }
        self.since_ack += f.len();
        self.ack_pending_since.get_or_insert(now);
        Ok(out)
    }

    fn deliver(&mut self, o: Opened, out: &mut Vec<Delivery>) -> Result<(), RxError> {
        match o {
            Opened::Blob { stream, offset, payload, .. } => out.push(Delivery::Blob { stream, offset, data: payload }),
            Opened::Data { plain, .. } => {
                let Some((&flags, body)) = plain.split_first() else { return Ok(()) };
                let kind = (flags & 0x0f).min(1);
                let buf = &mut self.frag[kind as usize];
                if buf.len() + body.len() > self.max_message {
                    buf.clear();
                    return Err(RxError::TooBig);
                }
                buf.extend_from_slice(body);
                if flags & MORE == 0 {
                    out.push(Delivery::Message { kind, body: std::mem::take(buf) });
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Session, Session) {
        let k = |tx: u8, rx: u8, i| SessionKeys { sid: [1; 16], tag: [1, 2, 3, 4], tx: [tx; 32], rx: [rx; 32], initiator: i };
        (Session::new(k(1, 2, true)), Session::new(k(2, 1, false)))
    }

    fn msg(b: &[u8]) -> Unit {
        fragments(KIND_APP, b).remove(0)
    }

    #[test]
    fn in_order_dedup_reorder_tamper_replay() {
        let (mut a, mut b) = pair();
        let now = Instant::now();
        let f: Vec<_> = (0..5u8).map(|i| a.seal(&msg(&[i]))).collect();
        // out of order across "paths": 2, 0, 1, then 1 again (retransmit), 4, 3
        assert_eq!(b.on_frame(&f[2], now, 1 << 20).unwrap(), vec![]);
        let d = b.on_frame(&f[0], now, 1 << 20).unwrap();
        assert_eq!(d.len(), 1);
        let d = b.on_frame(&f[1], now, 1 << 20).unwrap();
        assert_eq!(d, vec![Delivery::Message { kind: 0, body: vec![1] }, Delivery::Message { kind: 0, body: vec![2] }]);
        assert_eq!(b.on_frame(&f[1], now, 1 << 20), Err(RxError::Duplicate));
        assert_eq!(b.on_frame(&f[0], now, 1 << 20), Err(RxError::Duplicate), "replay");
        let mut t = f[4].clone();
        let n = t.len();
        t[n - 1] ^= 1;
        assert_eq!(b.on_frame(&t, now, 1 << 20), Err(RxError::Auth), "tampered");
        let mut t = f[4].clone();
        t[12] ^= 1; // other seq in the header: nonce and AAD differ
        assert_eq!(b.on_frame(&t, now, 1 << 20), Err(RxError::Auth), "renumbered");
        assert_eq!(b.on_frame(&f[4], now, 1 << 20).unwrap(), vec![]);
        assert_eq!(b.on_frame(&f[3], now, 1 << 20).unwrap().len(), 2);
        // reflection: a frame of a's own direction does not open on a's receive key
        assert_eq!(a.on_frame(&f[0], now, 1 << 20), Err(RxError::Auth));
        // acks: release, then a replayed or older ack is ignored
        let ack = b.make_ack(0);
        assert_eq!(a.unacked_len(), 5);
        assert!(a.on_ack(&ack).is_some());
        assert_eq!(a.unacked_len(), 0);
        assert_eq!(a.inflight(), 0);
        assert!(a.on_ack(&ack).is_none(), "replayed ack");
    }

    #[test]
    fn blob_frames_are_bound() {
        let (mut a, mut b) = pair();
        let now = Instant::now();
        let f = a.seal(&Unit::Blob { stream: 7, offset: 65536, data: vec![9; 1000] });
        let mut t = f.clone();
        t[20] ^= 1; // offset changed
        assert_eq!(b.on_frame(&t, now, 1 << 20), Err(RxError::Auth));
        let mut t = f.clone();
        t[500] ^= 1; // payload changed
        assert_eq!(b.on_frame(&t, now, 1 << 20), Err(RxError::Auth));
        assert_eq!(b.on_frame(&f, now, 1 << 20).unwrap(), vec![Delivery::Blob { stream: 7, offset: 65536, data: vec![9; 1000] }]);
    }

    #[test]
    fn fragments_and_window() {
        let (mut a, mut b) = pair();
        let now = Instant::now();
        let big: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let units = fragments(KIND_APP, &big);
        assert_eq!(units.len(), 4);
        let window = 100_000;
        let mut sent = 0;
        let mut got = vec![];
        let mut q: VecDeque<Unit> = units.into();
        while let Some(u) = q.front() {
            if !a.fits(Session::frame_len(u), window) {
                // window full: deliver and ack
                let ack = b.make_ack(0);
                a.on_ack(&ack).unwrap();
                continue;
            }
            let f = a.seal(&q.pop_front().unwrap());
            assert!(a.inflight() <= window.max(f.len()));
            sent += 1;
            got.extend(b.on_frame(&f, now, 1 << 20).unwrap());
        }
        assert_eq!(sent, 4);
        assert_eq!(got, vec![Delivery::Message { kind: 0, body: big }]);
    }

    #[test]
    fn take_units_for_resumption() {
        let (mut a, _) = pair();
        for i in 0..4u8 {
            a.seal(&msg(&[i]));
        }
        a.seal(&Unit::Blob { stream: 1, offset: 0, data: vec![5; 10] });
        let u = a.take_units(2);
        assert_eq!(u, vec![msg(&[2]), msg(&[3]), Unit::Blob { stream: 1, offset: 0, data: vec![5; 10] }]);
    }
}
