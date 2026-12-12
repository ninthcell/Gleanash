//! The direct path: one str0m `Rtc` per peer with one DataChannel, all
//! sharing one UDP socket (docs/PROTOCOL.md §6). Sans-IO: the engine feeds
//! packets and timeouts in and sends what comes out.

use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::crypto::CryptoProvider;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

pub(crate) const LABEL: &str = "gleanash";
/// Stop writing to the DataChannel above this many buffered bytes.
pub(crate) const DC_HIGH: usize = 2 * 1024 * 1024;

pub(crate) struct Udp {
    pub sock: UdpSocket,
    pub local: SocketAddr,
    pub srflx: Option<SocketAddr>,
}

/// The address of the interface holding the default route (no packet is sent).
fn default_ip() -> IpAddr {
    let s = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("8.8.8.8:80").map(|_| s));
    s.and_then(|s| s.local_addr()).map(|a| a.ip()).unwrap_or(IpAddr::from([127, 0, 0, 1]))
}

impl Udp {
    pub fn bind() -> std::io::Result<Udp> {
        let sock = UdpSocket::bind(SocketAddr::new(default_ip(), 0))?;
        let s2 = socket2::SockRef::from(&sock);
        // Windows' 64 KB defaults drop bursts at DataChannel rates.
        let _ = s2.set_recv_buffer_size(4 << 20);
        let _ = s2.set_send_buffer_size(4 << 20);
        let local = sock.local_addr()?;
        Ok(Udp { sock, local, srflx: None })
    }
}

/// Minimal RFC 5389 binding request (IPv4): our address as the STUN server sees it.
pub(crate) fn stun_srflx(sock: &UdpSocket, server: &str, timeout: Duration) -> Option<SocketAddr> {
    let srv = server.to_socket_addrs().ok()?.find(|a| a.is_ipv4())?;
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&1u16.to_be_bytes());
    req[4..8].copy_from_slice(&0x2112A442u32.to_be_bytes());
    req[8..20].copy_from_slice(&crate::keys::random::<12>());
    sock.set_read_timeout(Some(timeout / 3)).ok()?;
    let mut buf = [0u8; 512];
    let mut out = None;
    'outer: for _ in 0..3 {
        sock.send_to(&req, srv).ok()?;
        let end = Instant::now() + timeout / 3;
        while Instant::now() < end {
            let Ok((n, _)) = sock.recv_from(&mut buf) else { break };
            if n < 20 || buf[8..20] != req[8..20] {
                continue;
            }
            let mut i = 20;
            while i + 4 <= n {
                let ty = u16::from_be_bytes([buf[i], buf[i + 1]]);
                let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
                if ty == 0x0020 && len >= 8 && i + 12 <= n && buf[i + 5] == 1 {
                    let port = u16::from_be_bytes([buf[i + 6], buf[i + 7]]) ^ 0x2112;
                    let ip = [buf[i + 8] ^ 0x21, buf[i + 9] ^ 0x12, buf[i + 10] ^ 0xA4, buf[i + 11] ^ 0x42];
                    out = Some(SocketAddr::from((ip, port)));
                    break 'outer;
                }
                i += 4 + ((len + 3) & !3);
            }
        }
    }
    sock.set_read_timeout(None).ok();
    out
}

pub(crate) enum RtcEv {
    Open,
    Data(Vec<u8>),
    Closed(String),
}

pub(crate) struct Direct {
    pub rtc: Rtc,
    pub cid: Option<ChannelId>,
    pub open: bool,
    pending: Option<SdpPendingOffer>,
    local: SocketAddr,
}

fn new_rtc(provider: &Arc<CryptoProvider>, udp: &Udp, now: Instant) -> Rtc {
    let mut rtc = Rtc::builder()
        .set_crypto_provider(provider.clone())
        // 64 KiB frames: the default 128 KB SCTP buffer stalls (measured).
        .set_sctp_max_buffered_amount(4 * 1024 * 1024)
        .build(now);
    if let Ok(c) = Candidate::host(udp.local, "udp") {
        rtc.add_local_candidate(c);
    }
    if let Some(s) = udp.srflx {
        if let Ok(c) = Candidate::server_reflexive(s, udp.local, "udp") {
            rtc.add_local_candidate(c);
        }
    }
    rtc
}

impl Direct {
    /// Offerer side: returns the offer SDP.
    pub fn offer(provider: &Arc<CryptoProvider>, udp: &Udp, now: Instant) -> Result<(Direct, String), String> {
        let mut rtc = new_rtc(provider, udp, now);
        let mut api = rtc.sdp_api();
        let cid = api.add_channel(LABEL.into());
        let (offer, pending) = api.apply().ok_or("no offer")?;
        Ok((Direct { rtc, cid: Some(cid), open: false, pending: Some(pending), local: udp.local }, offer.to_sdp_string()))
    }

    /// Answerer side: returns the answer SDP.
    pub fn answer(provider: &Arc<CryptoProvider>, udp: &Udp, sdp: &str, now: Instant) -> Result<(Direct, String), String> {
        let offer = SdpOffer::from_sdp_string(sdp).map_err(|e| e.to_string())?;
        let mut rtc = new_rtc(provider, udp, now);
        let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| e.to_string())?;
        let mut d = Direct { rtc, cid: None, open: false, pending: None, local: udp.local };
        d.cands_from_sdp(sdp);
        Ok((d, answer.to_sdp_string()))
    }

    pub fn accept_answer(&mut self, sdp: &str) -> Result<(), String> {
        let answer = SdpAnswer::from_sdp_string(sdp).map_err(|e| e.to_string())?;
        let pending = self.pending.take().ok_or("no pending offer")?;
        self.rtc.sdp_api().accept_answer(pending, answer).map_err(|e| e.to_string())?;
        self.cands_from_sdp(sdp);
        Ok(())
    }

    fn cands_from_sdp(&mut self, sdp: &str) {
        for line in sdp.lines() {
            if let Some(c) = line.trim().strip_prefix("a=") {
                if c.starts_with("candidate:") {
                    self.add_candidate(c);
                }
            }
        }
    }

    /// Browsers hide host addresses behind mDNS names (`<uuid>.local`); str0m
    /// cannot resolve them and learns the browser as peer-reflexive instead.
    pub fn add_candidate(&mut self, c: &str) {
        let c = c.trim().trim_start_matches("a=");
        if c.is_empty() || c.split_whitespace().nth(4).is_some_and(|a| a.ends_with(".local")) {
            return;
        }
        if let Ok(cand) = Candidate::from_sdp_string(c) {
            self.rtc.add_remote_candidate(cand);
        }
    }

    pub fn accepts(&self, src: SocketAddr, data: &[u8]) -> bool {
        let Ok(contents) = data.try_into() else { return false };
        self.rtc.accepts(&Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source: src, destination: self.local, contents }))
    }

    pub fn input(&mut self, src: SocketAddr, data: &[u8], now: Instant) {
        if let Ok(contents) = data.try_into() {
            let _ = self.rtc.handle_input(Input::Receive(now, Receive { proto: Protocol::Udp, source: src, destination: self.local, contents }));
        }
    }

    pub fn timeout(&mut self, now: Instant) {
        let _ = self.rtc.handle_input(Input::Timeout(now));
    }

    /// Drain outputs: transmit packets, collect events; returns the next deadline.
    pub fn poll(&mut self, sock: &UdpSocket, block_udp: bool, evs: &mut Vec<RtcEv>) -> Instant {
        loop {
            if !self.rtc.is_alive() {
                evs.push(RtcEv::Closed("rtc closed".into()));
                return Instant::now() + Duration::from_secs(1);
            }
            match self.rtc.poll_output() {
                Ok(Output::Timeout(t)) => return t,
                Ok(Output::Transmit(t)) => {
                    if !block_udp {
                        if let Err(e) = sock.send_to(&t.contents, t.destination) {
                            if e.kind() != ErrorKind::WouldBlock {
                                // unreachable networks etc.: ICE copes
                            }
                        }
                    }
                }
                Ok(Output::Event(e)) => match e {
                    Event::ChannelOpen(id, _) => {
                        self.cid = Some(id);
                        self.open = true;
                        evs.push(RtcEv::Open);
                    }
                    Event::ChannelData(d) => evs.push(RtcEv::Data(d.data)),
                    Event::ChannelClose(_) => evs.push(RtcEv::Closed("channel closed".into())),
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => evs.push(RtcEv::Closed("ice disconnected".into())),
                    _ => {}
                },
                Err(e) => {
                    self.rtc.disconnect();
                    evs.push(RtcEv::Closed(format!("rtc: {e}")));
                }
            }
        }
    }

    pub fn writable(&mut self) -> bool {
        let Some(cid) = self.cid else { return false };
        self.open && self.rtc.channel(cid).is_some_and(|mut c| c.buffered_amount() < DC_HIGH)
    }

    pub fn write(&mut self, data: &[u8]) -> bool {
        let Some(cid) = self.cid else { return false };
        match self.rtc.channel(cid) {
            Some(mut c) => matches!(c.write(true, data), Ok(true)),
            None => false,
        }
    }

    pub fn close(&mut self) {
        self.rtc.disconnect();
    }
}

/// The UDP receive thread. Windows reports ICMP port-unreachable as
/// ConnectionReset on UDP; ignored.
pub(crate) fn udp_thread(sock: UdpSocket, post: impl Fn(Vec<u8>, SocketAddr) -> bool) {
    let mut buf = vec![0u8; 2048];
    sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
    loop {
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                if !post(buf[..n].to_vec(), src) {
                    return;
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if !post(vec![], SocketAddr::from(([0, 0, 0, 0], 0))) {
                    return; // engine gone: the empty packet is a liveness probe
                }
            }
            Err(_) => return,
        }
    }
}
