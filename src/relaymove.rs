//! Moving a library to another relay: the address
//! rules, the record's `relay_old` list, and the pre-check that runs before a
//! new address is saved. The record fields, the effective-relay rule and the
//! notices are in `session_relay.rs`.

use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// How long a library stays on an old relay after a move.
pub const OLD_RELAY_MS: u64 = 90 * 24 * 3600 * 1000;
/// Most old relays the record keeps.
pub const MAX_OLD_RELAYS: usize = 4;
/// The pre-check as a whole (§3.3 step 3).
pub const PRECHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// One entry of the library record's `relay_old`: a relay the library left,
/// and until when (ms) devices still on it may be met there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OldRelay {
    pub url: String,
    pub until: u64,
}

/// Why an address was not accepted (the three pre-check errors of §3.3 and §4,
/// the `ws://` rule, and a malformed address).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayError {
    /// Not an address (not `wss://host[:port][/path]`).
    Invalid(String),
    /// `ws://` that is not a loopback address: Gleanash Go (an `https` page) cannot connect to it.
    InsecureWs,
    /// `/health` did not answer as a Gleanash relay.
    NotRelay(String),
    /// The relay refuses the Go origin (its `ALLOWED_ORIGINS`).
    OriginRefused(String),
    /// Nothing answered: dead address, no network, no welcome in time.
    Unreachable(String),
    /// A pasted relay link whose `m` does not belong to this library (or that has no `r`/`m`): another
    /// library's link, a mistyped one.
    NotLibraryLink,
}

impl RelayError {
    /// The text shown under the address field.
    pub fn message(&self) -> String {
        match self {
            RelayError::Invalid(r) => trf!("릴레이 주소가 올바르지 않습니다: {0}", r),
            RelayError::InsecureWs => tr("Gleanash Go는 ws:// 릴레이에 연결할 수 없습니다. wss:// 주소를 쓰세요").to_string(),
            RelayError::NotRelay(why) => trf!("Gleanash 릴레이가 아닙니다: {0}", why),
            RelayError::OriginRefused(origin) => trf!("이 릴레이는 Gleanash Go({0})의 접속을 허용하지 않습니다. 릴레이의 ALLOWED_ORIGINS에 이 주소를 넣어 주세요", origin),
            RelayError::Unreachable(why) => trf!("릴레이에 연결할 수 없습니다: {0}", why),
            RelayError::NotLibraryLink => tr("이 스크랩북의 링크가 아닙니다").to_string(),
        }
    }
    /// A short machine name (`relay_check` error details, tests).
    pub fn kind(&self) -> &'static str {
        match self {
            RelayError::Invalid(_) => "invalid",
            RelayError::InsecureWs => "insecure_ws",
            RelayError::NotRelay(_) => "not_relay",
            RelayError::OriginRefused(_) => "origin_refused",
            RelayError::Unreachable(_) => "unreachable",
            RelayError::NotLibraryLink => "not_library_link",
        }
    }
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// The host part of an authority (`host`, `host:port`, `[v6]`, `[v6]:port`).
fn host_of(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    authority.rsplit_once(':').map_or(authority, |(h, _)| h)
}

fn is_loopback(host: &str) -> bool {
    host == "localhost" || host == "::1" || host.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback())
}

/// The address as the library stores it (§3.3 step 2): spaces and the trailing
/// `/` gone, scheme and host in lower case. `ws://` is accepted for loopback
/// only. An empty address stays empty (offline). The path, if any, is kept.
pub fn normalize(raw: &str) -> Result<String, RelayError> {
    let r = raw.trim();
    if r.is_empty() {
        return Ok(String::new());
    }
    let bad = || RelayError::Invalid(r.to_string());
    let (scheme, rest) = r.split_once("://").ok_or_else(bad)?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "ws" && scheme != "wss" {
        return Err(bad());
    }
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if authority.is_empty() || authority.contains(['@', ' ', '\t']) || path.contains(['?', '#', ' ', '\t']) {
        return Err(bad());
    }
    let host = host_of(authority);
    if host.is_empty() {
        return Err(bad());
    }
    // `host:port` / `[v6]:port`: the port must be a number.
    let port = if authority.starts_with('[') { authority.split_once("]:").map(|x| x.1) } else { authority.rsplit_once(':').map(|x| x.1) };
    if port.is_some_and(|p| p.parse::<u16>().is_err()) {
        return Err(bad());
    }
    if scheme == "ws" && !is_loopback(&host.to_ascii_lowercase()) {
        return Err(RelayError::InsecureWs);
    }
    Ok(format!("{scheme}://{}{}", authority.to_ascii_lowercase(), path.trim_end_matches('/')))
}

/// What messages and the settings show of an address: `wss://` taken off.
pub fn display_host(relay: &str) -> String {
    relay.split_once("://").map_or(relay, |x| x.1).trim_end_matches('/').to_string()
}

/// The same relay under two spellings (compared after [`normalize`]).
pub fn same_relay(a: &str, b: &str) -> bool {
    let n = |x: &str| normalize(x).unwrap_or_else(|_| x.trim().to_string());
    n(a) == n(b)
}

/// The record's `relay_old` value read leniently: entries that are not
/// `{url, until}` are skipped, at most [`MAX_OLD_RELAYS`] are taken.
pub fn old_from_value(v: Option<&serde_json::Value>) -> Vec<OldRelay> {
    let Some(serde_json::Value::Array(a)) = v else { return vec![] };
    a.iter().filter_map(|x| serde_json::from_value::<OldRelay>(x.clone()).ok()).filter(|o| !o.url.trim().is_empty()).take(MAX_OLD_RELAYS).collect()
}

/// The `relay_old` list to write when the library moves from `cur` to `new`
/// (§3.1): the relay left goes first with its deadline, entries past their
/// deadline or equal to `new` go, four stay at most.
pub fn next_old(cur: &str, old: &[OldRelay], new: &str, now: u64) -> Vec<OldRelay> {
    let mut out: Vec<OldRelay> = vec![];
    if !cur.trim().is_empty() && !same_relay(cur, new) {
        out.push(OldRelay { url: cur.trim().to_string(), until: now + OLD_RELAY_MS });
    }
    for o in old {
        if o.until > now && !same_relay(&o.url, new) && !out.iter().any(|x| same_relay(&x.url, &o.url)) {
            out.push(o.clone());
        }
    }
    out.truncate(MAX_OLD_RELAYS);
    out
}

/// Old relays whose deadline has not passed.
pub fn unexpired(old: &[OldRelay], now: u64) -> Vec<OldRelay> {
    old.iter().filter(|o| o.until > now).cloned().collect()
}

// ---------------------------------------------------------------- relay links

/// What a relay link carries (§5.1): the relay as an address (`wss://` in front of a bare host) and its tag `m`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayLink {
    pub relay: String,
    pub tag: String,
}

/// Percent decoding of one link parameter (`%XX`; a `+` stays a `+`).
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Is the text of the relay field a link (`<Go origin>/#r=<relay>&m=<tag>`, or a pairing link `#j=…&r=…&m=…`)?
/// An address never holds a `#`, so a `#` makes it a link. `None`: an address as typed.
/// `Some(Err)`: a link without a usable `r` and `m`, which cannot be this library's.
pub fn parse_link(raw: &str) -> Option<Result<RelayLink, RelayError>> {
    let raw = raw.trim();
    let frag = raw.split_once('#')?.1;
    let (mut r, mut m) = (None, None);
    for kv in frag.split('&') {
        match kv.split_once('=') {
            Some(("r", v)) => r = Some(pct_decode(v)),
            Some(("m", v)) => m = Some(pct_decode(v)),
            _ => {}
        }
    }
    let ok_tag = |m: &str| m.len() == 12 && m.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
    Some(match (r.and_then(|r| gleanash_net::keys::relay_from_qr(&r)), m) {
        (Some(relay), Some(tag)) if ok_tag(&tag) => Ok(RelayLink { relay, tag }),
        _ => Err(RelayError::NotLibraryLink),
    })
}

/// The relay link of a library on `relay` (§5.1): `<web origin>/#r=<relay>&m=<tag>`, with `r` always there (a
/// device that lost its relay must be able to learn it). `None`: no usable address.
pub fn relay_link(web_origin: &str, relay: &str, psk: &gleanash_net::keys::Psk) -> Option<String> {
    let params = gleanash_net::keys::relay_qr_params(relay, psk)?;
    Some(format!("{}/#{params}", web_origin.trim().trim_end_matches('/')))
}

// ---------------------------------------------------------------- pre-check

/// `scheme://authority/prefix` of the relay as a web address: `wss` → `https`, `ws` → `http`.
fn http_base(relay: &str) -> String {
    let r = relay.trim_end_matches('/');
    match r.split_once("://") {
        Some(("wss", rest)) => format!("https://{rest}"),
        Some((_, rest)) => format!("http://{rest}"),
        None => r.to_string(),
    }
}

/// `scheme://authority` of a web address (the form of an `Origin` header).
fn origin_of(web: &str) -> String {
    let w = web.trim();
    let Some((scheme, rest)) = w.split_once("://") else { return String::new() };
    format!("{}://{}", scheme.to_ascii_lowercase(), rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase())
}

fn random_hex(n: usize) -> String {
    let b: [u8; 16] = crate::crypto::random();
    b.iter().take(n).map(|x| format!("{x:02x}")).collect()
}

/// The pre-check (§3.3 step 3) of an address already passed through
/// [`normalize`]: `/health` answers as a Gleanash relay, and a WebSocket opened
/// with `Origin: <Go origin>` into a random room gets a `welcome` (so the
/// relay's `ALLOWED_ORIGINS` lets Gleanash Go in). `go_origin` empty: the
/// origin is not checked. The whole check takes `timeout` at most.
pub fn precheck(relay: &str, go_origin: &str, timeout: Duration) -> Result<(), RelayError> {
    let t0 = Instant::now();
    let left = || timeout.saturating_sub(t0.elapsed()).max(Duration::from_millis(500));
    if relay.starts_with("ws://") && !is_loopback(host_of(relay.split_once("://").map_or("", |x| x.1).split('/').next().unwrap_or(""))) {
        return Err(RelayError::InsecureWs);
    }
    // 1. /health
    let url = format!("{}/health", http_base(relay));
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(left())).http_status_as_error(false).build().into();
    let resp = agent.get(&url).call().map_err(|e| RelayError::Unreachable(e.to_string()))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(RelayError::NotRelay(format!("http {status}")));
    }
    let v: serde_json::Value = resp.into_body().read_json().map_err(|_| RelayError::NotRelay(tr("응답이 Gleanash 릴레이의 것이 아닙니다").to_string()))?;
    if v.get("service").and_then(|s| s.as_str()) != Some("gleanash-relay") {
        return Err(RelayError::NotRelay(v.get("service").and_then(|s| s.as_str()).map(String::from).unwrap_or_else(|| tr("응답이 Gleanash 릴레이의 것이 아닙니다").to_string())));
    }
    if v.get("protocol").and_then(|p| p.as_u64()) != Some(1) {
        return Err(RelayError::NotRelay(format!("protocol {}", v.get("protocol").map_or("?".to_string(), |p| p.to_string()))));
    }
    // 2. a WebSocket with the Go origin.
    let origin = origin_of(go_origin);
    ws_welcome(relay, &origin, left())
}

fn ws_welcome(relay: &str, origin: &str, timeout: Duration) -> Result<(), RelayError> {
    use tungstenite::client::IntoClientRequest;
    let unreachable = |why: String| RelayError::Unreachable(why);
    let url = format!("{}/v1/room/{}?id=check-{}&inst={}", relay.trim_end_matches('/'), random_hex(16), random_hex(4), random_hex(8));
    let rest = url.split_once("://").map(|x| x.1).ok_or_else(|| RelayError::Invalid(relay.to_string()))?;
    let tls = url.starts_with("wss://");
    let hostport = rest.split('/').next().unwrap_or("");
    let hostport = if hostport.starts_with('[') && !hostport.contains("]:") || !hostport.starts_with('[') && !hostport.contains(':') { format!("{hostport}:{}", if tls { 443 } else { 80 }) } else { hostport.to_string() };
    let addrs: Vec<_> = hostport.to_socket_addrs().map_err(|e| unreachable(format!("resolve: {e}")))?.collect();
    let mut req = url.as_str().into_client_request().map_err(|e| unreachable(e.to_string()))?;
    if !origin.is_empty() {
        if let Ok(v) = tungstenite::http::HeaderValue::from_str(origin) {
            req.headers_mut().insert("Origin", v);
        }
    }
    let t0 = Instant::now();
    let mut last = String::from("no address");
    let mut stream = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout.saturating_sub(t0.elapsed()).max(Duration::from_millis(300))) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = format!("connect: {e}"),
        }
    }
    let s = stream.ok_or_else(|| unreachable(last))?;
    let rem = timeout.saturating_sub(t0.elapsed()).max(Duration::from_millis(300));
    s.set_read_timeout(Some(rem)).ok();
    s.set_write_timeout(Some(rem)).ok();
    s.set_nodelay(true).ok();
    let max = Some(gleanash_net::RELAY_MAX_MESSAGE);
    let ws_config = tungstenite::protocol::WebSocketConfig::default().max_message_size(max).max_frame_size(max);
    let mut ws = match tungstenite::client_tls_with_config(req, s, Some(ws_config), None) {
        Ok((ws, _)) => ws,
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r))) => {
            return Err(if r.status().as_u16() == 403 { RelayError::OriginRefused(origin.to_string()) } else { unreachable(format!("http {}", r.status().as_u16())) })
        }
        Err(e) => return Err(unreachable(format!("handshake: {e}"))),
    };
    let r = loop {
        match ws.read() {
            Ok(tungstenite::Message::Text(t)) => {
                if serde_json::from_str::<serde_json::Value>(t.as_str()).ok().and_then(|v| v.get("t").and_then(|x| x.as_str()).map(|x| x == "welcome")) == Some(true) {
                    break Ok(());
                }
            }
            Ok(tungstenite::Message::Close(_)) => break Err(unreachable(tr("릴레이가 연결을 닫았습니다").to_string())),
            Ok(_) => {}
            Err(e) => break Err(unreachable(e.to_string())),
        }
    };
    let _ = ws.close(None);
    let _ = ws.flush();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn addresses_are_cleaned_and_ws_is_loopback_only() {
        assert_eq!(normalize("  WSS://Relay.Example.COM/ ").unwrap(), "wss://relay.example.com");
        assert_eq!(normalize("wss://relay.example:8443///").unwrap(), "wss://relay.example:8443");
        assert_eq!(normalize("wss://r.example/Prefix/").unwrap(), "wss://r.example/Prefix", "the path keeps its case");
        assert_eq!(normalize("ws://127.0.0.1:8811").unwrap(), "ws://127.0.0.1:8811");
        assert_eq!(normalize("ws://LOCALHOST:1/").unwrap(), "ws://localhost:1");
        assert_eq!(normalize("ws://[::1]:9").unwrap(), "ws://[::1]:9");
        assert_eq!(normalize("").unwrap(), "");
        assert_eq!(normalize("ws://relay.example"), Err(RelayError::InsecureWs));
        assert_eq!(normalize("ws://192.168.0.5:8787"), Err(RelayError::InsecureWs));
        for bad in ["relay.example", "https://relay.example", "wss://", "wss://:443", "wss://a b", "wss://host:notaport", "wss://u@host", "wss://host?x=1"] {
            assert!(matches!(normalize(bad), Err(RelayError::Invalid(_))), "{bad}");
        }
        assert!(same_relay("WSS://A.example/", "wss://a.example"));
        assert_eq!(display_host("wss://relay.example/"), "relay.example");
    }

    #[test]
    fn old_list_follows_the_rule() {
        let day = 24 * 3600 * 1000;
        let now = 1_000 * day;
        // R1 -> R2: R1 first, 90 days.
        let l1 = next_old("wss://r1.example", &[], "wss://r2.example", now);
        assert_eq!(l1, vec![OldRelay { url: "wss://r1.example".into(), until: now + OLD_RELAY_MS }]);
        // R2 -> R3: R2 in front, R1 kept while its time is not over.
        let l2 = next_old("wss://r2.example", &l1, "wss://r3.example", now + day);
        assert_eq!(l2.iter().map(|o| o.url.as_str()).collect::<Vec<_>>(), ["wss://r2.example", "wss://r1.example"]);
        // Back to R1: R1 leaves the list (it is the relay now), R3 enters.
        let l3 = next_old("wss://r3.example", &l2, "wss://r1.example", now + 2 * day);
        assert_eq!(l3.iter().map(|o| o.url.as_str()).collect::<Vec<_>>(), ["wss://r3.example", "wss://r2.example"]);
        // Past their time: dropped.
        let l4 = next_old("wss://r3.example", &l1, "wss://r4.example", now + 91 * day);
        assert_eq!(l4.iter().map(|o| o.url.as_str()).collect::<Vec<_>>(), ["wss://r3.example"]);
        // Four at most.
        let mut l = vec![];
        for i in 0..8 {
            l = next_old(&format!("wss://r{i}.example"), &l, &format!("wss://r{}.example", i + 1), now);
        }
        assert_eq!(l.len(), MAX_OLD_RELAYS);
        assert_eq!(l[0].url, "wss://r7.example");
        // No relay before: nothing to remember.
        assert!(next_old("", &[], "wss://r1.example", now).is_empty());
        // Read back leniently.
        let v = serde_json::json!([{"url": "wss://a.example", "until": 5}, {"nope": 1}, "x", {"url": "", "until": 1}]);
        assert_eq!(old_from_value(Some(&v)), vec![OldRelay { url: "wss://a.example".into(), until: 5 }]);
        assert!(old_from_value(None).is_empty() && old_from_value(Some(&serde_json::json!("x"))).is_empty());
        assert_eq!(unexpired(&l1, now + OLD_RELAY_MS), vec![]);
        assert_eq!(unexpired(&l1, now + OLD_RELAY_MS - 1).len(), 1);
    }

    /// A tiny stand-in relay: `/health` answers `health`, a WebSocket gets a
    /// `welcome`, unless its `Origin` is not `allow` (403).
    fn fake(health: &'static str, allow: Option<&'static str>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut peek = [0u8; 16];
                    let n = s.peek(&mut peek).unwrap_or(0);
                    if peek[..n].starts_with(b"GET /health") {
                        let mut s = s;
                        let mut buf = [0u8; 2048];
                        let _ = s.read(&mut buf);
                        let _ = write!(s, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{health}", health.len());
                        return;
                    }
                    let cb = |req: &tungstenite::handshake::server::Request, resp: tungstenite::handshake::server::Response| {
                        let origin = req.headers().get("origin").and_then(|v| v.to_str().ok()).map(String::from);
                        match (allow, origin) {
                            (Some(a), Some(o)) if o != a => Err(tungstenite::http::Response::builder().status(403).body(Some("origin not allowed".to_string())).unwrap()),
                            _ => Ok(resp),
                        }
                    };
                    if let Ok(mut ws) = tungstenite::accept_hdr(s, cb) {
                        let _ = ws.send(tungstenite::Message::text(r#"{"t":"welcome","you":"x","peers":[]}"#));
                        let _ = ws.read();
                    }
                });
            }
        });
        format!("ws://127.0.0.1:{port}")
    }

    #[test]
    fn relay_links_are_read_and_checked() {
        let psk = [7u8; 48];
        // The link of a relay (§5.1): `r` always there, the host form for a plain `wss://` address.
        let link = relay_link("https://go.example/", "wss://Relay.Example.COM/", &psk).unwrap();
        assert!(link.starts_with("https://go.example/#r=relay.example.com&m="), "{link}");
        let l = parse_link(&link).unwrap().unwrap();
        assert_eq!(l.relay, "wss://relay.example.com");
        assert_eq!(l.tag.len(), 12);
        assert!(gleanash_net::keys::relay_qr_ok(&psk, &l.relay, &l.tag));
        assert!(!gleanash_net::keys::relay_qr_ok(&[8u8; 48], &l.relay, &l.tag), "another library's key");
        // A pairing link with `r` and `m` names the relay as well; the code is ignored here.
        let p = parse_link("https://go.example/#j=K7QM2XPA9RTD&r=relay.example.com&m=AAAAAAAAAAAA").unwrap().unwrap();
        assert_eq!((p.relay.as_str(), p.tag.as_str()), ("wss://relay.example.com", "AAAAAAAAAAAA"));
        // A local test relay: `ws://`, written with `/` percent-encoded.
        let local = relay_link("http://127.0.0.1:8080", "ws://127.0.0.1:8811", &psk).unwrap();
        assert!(local.contains("#r=ws:%2F%2F127.0.0.1:8811&m="), "{local}");
        assert_eq!(parse_link(&local).unwrap().unwrap().relay, "ws://127.0.0.1:8811");
        // An address as typed is not a link; a link without a usable `r` or `m` is not this library's.
        assert!(parse_link("wss://relay.example.com").is_none());
        assert!(parse_link("  ").is_none());
        for bad in ["https://go.example/#j=K7QM2XPA9RTD", "https://go.example/#r=relay.example.com", "https://go.example/#r=relay.example.com&m=short", "https://go.example/#r=&m=AAAAAAAAAAAA", "#r=a b&m=AAAAAAAAAAAA"] {
            assert_eq!(parse_link(bad), Some(Err(RelayError::NotLibraryLink)), "{bad}");
        }
        assert_eq!(RelayError::NotLibraryLink.kind(), "not_library_link");
    }

    #[test]
    fn precheck_tells_three_failures_apart() {
        let t = Duration::from_secs(5);
        let ok = r#"{"ok":true,"service":"gleanash-relay","protocol":1}"#;
        // A Gleanash relay that lets the Go origin in.
        let good = fake(ok, Some("https://go.example"));
        assert_eq!(precheck(&good, "https://go.example/", t), Ok(()));
        assert_eq!(precheck(&good, "", t), Ok(()), "no origin to check");
        // Another service answers /health.
        let other = fake(r#"{"ok":true,"service":"something-else"}"#, None);
        assert_eq!(precheck(&other, "https://go.example", t).unwrap_err().kind(), "not_relay");
        let old = fake(r#"{"ok":true,"service":"gleanash-relay","protocol":2}"#, None);
        assert_eq!(precheck(&old, "https://go.example", t).unwrap_err().kind(), "not_relay");
        // A Gleanash relay that does not list the Go origin.
        let strict = fake(ok, Some("https://other.example"));
        assert_eq!(precheck(&strict, "https://go.example", t), Err(RelayError::OriginRefused("https://go.example".into())));
        // Nothing listens.
        let dead = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port())
        };
        assert_eq!(precheck(&dead, "https://go.example", t).unwrap_err().kind(), "unreachable");
        // The messages carry what the person needs.
        let m = precheck(&strict, "https://go.example", t).unwrap_err().message();
        assert!(m.contains("https://go.example") && m.contains("ALLOWED_ORIGINS"), "{m}");
        assert!(RelayError::InsecureWs.message().contains("wss://"));
    }
}
