//! Adding a device over `gleanash_net::pairing`:
//! the existing device shows a 12-character code (and a QR code of the web
//! link) and hands the library bundle to the first device that proves it
//! knows the code; the new device then needs the library password too.

use crate::i18n::tr;
use gleanash_net::pairing::{self, Bundle, PairConfig, PairError};
use gleanash_store::KeyBundle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the existing device sends after the pairing code matched (§5.2 step 3).
#[derive(Clone, Debug, Default)]
pub struct JoinOffer {
    pub lib: String,
    /// The relay the library's devices meet at (adopted by the new device).
    pub relay: String,
    /// The identity this device made before saying hello: the versioned stored
    /// form (`src/member.rs` `Ident::stored`).
    pub ident: Option<Vec<u8>>,
    pub keys: KeyBundle,
    /// Membership fields of the bundle (docs/PROTOCOL.md §9.4): `card` (this
    /// device's certificate) and `chain`, `rekeys`, `admits`, `path`, `links`.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl JoinOffer {
    fn from_bundle(b: Bundle, relay: &str) -> JoinOffer {
        JoinOffer { lib: b.lib, relay: if b.relay.trim().is_empty() { relay.trim().to_string() } else { b.relay }, keys: KeyBundle { salt: b.salt, iter: b.iter, wrapped_dk: b.wrapped_dk, e: b.extra.get("e").and_then(|v| v.as_u64()).unwrap_or(0) as u32, eid: b.extra.get("eid").and_then(|v| v.as_str()).unwrap_or("").into(), ..Default::default() }, extra: b.extra, ident: None }
    }
}

/// Normalise a typed pairing code: 12 letters/digits, shown as `XXXX-XXXX-XXXX`.
pub fn clean_code(s: &str) -> Option<String> {
    let c: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    (c.len() == 12).then(|| format!("{}-{}-{}", &c[..4], &c[4..8], &c[8..]))
}

/// Where an error happened, for the words of [`PairError::RelayDown`].
#[derive(Clone, Copy, PartialEq)]
enum At {
    /// Offering: the library's relay.
    Offer,
    /// Joining with a typed code (the build's relay).
    JoinCode,
    /// Joining by a link whose `r` named the relay.
    JoinLink,
}

fn pair_error(e: PairError, relay: &str, at: At) -> String {
    match e {
        PairError::RelayDown => {
            let host = crate::relaymove::display_host(relay);
            match at {
                At::Offer => trf!("릴레이({0})에 연결할 수 없어 기기를 추가할 수 없습니다. 동기화 설정에서 릴레이를 확인하세요", host),
                At::JoinCode => tr("공식 릴레이에 연결할 수 없습니다. PC의 '기기 추가' 화면의 링크를 복사해 코드 칸에 붙여 넣으세요").into(),
                At::JoinLink => trf!("릴레이({0})에 연결할 수 없습니다. PC의 동기화 설정에서 릴레이가 켜져 있는지 확인하세요", host),
            }
        }
        PairError::BadCode => tr("연결 코드는 12자입니다 (예: K7QM-2XPA-9RTD)").into(),
        PairError::Expired => tr("코드의 10분이 지났습니다. 새 코드를 만들어 주세요").into(),
        PairError::NoOffer => tr("이 코드를 기다리는 기기가 없습니다. 코드가 틀렸거나, 10분이 지났거나, 이미 쓰인 코드입니다. 그 기기에서 '기기 추가'를 다시 눌러 새 코드를 받으세요").into(),
        PairError::NotFound => tr("이 코드를 보여 주는 기기를 찾지 못했습니다 (코드가 틀렸거나, 만료되었거나, 이미 쓰였습니다)").into(),
        PairError::Used => tr("이미 쓰인 코드입니다. 새 코드를 만들어 주세요").into(),
        PairError::TooManyAttempts => tr("틀린 시도가 많아 코드를 거두었습니다").into(),
        PairError::Cancelled => tr("취소했습니다").into(),
        PairError::Protocol(s) => trf!("연결하지 못했습니다: {0}", s),
        PairError::Net(e) => trf!("연결하지 못했습니다: {0}", format!("{e:?}")),
    }
}

/// New device: fetch the library bundle from the device showing `code`
/// (through `relay`). Blocks up to a minute.
pub fn join(relay: &str, code: &str) -> Result<JoinOffer, String> {
    join_via(relay, code, false)
}

/// [`join`]; `from_link`: the relay came from a pairing link's `r`, which only changes the words
/// of "the relay does not answer".
pub fn join_via(relay: &str, code: &str, from_link: bool) -> Result<JoinOffer, String> {
    if relay.trim().is_empty() {
        return Err(tr("릴레이 주소가 없어 다른 기기를 찾을 수 없습니다").into());
    }
    let cfg = PairConfig::new(relay.trim(), crate::session::DEVICE_KIND, &crate::session::computer_name());
    // My identity first (§13.7): the offering device certifies these keys.
    let id = crate::member::Ident::generate();
    let hello = crate::member::hello_keys(&id);
    let b = pairing::join_with(cfg, code, hello).map_err(|e| pair_error(e, relay, if from_link { At::JoinLink } else { At::JoinCode }))?;
    // Only a library of this format (docs/PQC_DESIGN.md §6).
    if !gleanash_core::member::is_current_lib(&b.lib) {
        return Err(tr("이 기기는 이전 형식이라 연결할 수 없습니다. 두 기기를 모두 최신판으로 업데이트해 주세요").into());
    }
    let mut o = JoinOffer::from_bundle(b, relay);
    o.ident = Some(id.stored().to_vec());
    Ok(o)
}

/// Where an offer on screen stands.
#[derive(Clone, Debug, PartialEq)]
pub enum OfferState {
    Starting,
    /// The code is shown until `until`. `build_down`: the room on the build relay is not up
    /// (§3.9.5), so a typed code does not work yet; a link does.
    Showing { code: String, until: Instant, build_down: bool },
    /// A device took the bundle (its name, as it said).
    Paired(String),
    Failed(String),
}

/// "Add device": a pairing offer running in the background.
pub struct OfferUi {
    pub state: Arc<Mutex<OfferState>>,
    cancel: Arc<AtomicBool>,
}

impl OfferUi {
    /// Start offering `bundle`; `wake` is called on every change (repaint). With membership (§13.7): `member` certifies the new
    /// device's keys (`Session::pair_member`). `also`: more relays that get a pairing room with the same code
    /// the first device in any of the rooms is the only one served.
    pub fn start_member(relay: &str, also: &[String], bundle: Bundle, member: Option<pairing::MemberFn>, wake: impl Fn() + Send + 'static) -> OfferUi {
        let state = Arc::new(Mutex::new(OfferState::Starting));
        let cancel = Arc::new(AtomicBool::new(false));
        let (st, stop) = (state.clone(), cancel.clone());
        let cfg = PairConfig::new(relay.trim(), crate::session::DEVICE_KIND, &crate::session::computer_name());
        let expiry = cfg.expiry;
        let also = also.to_vec();
        let relay = relay.trim().to_string();
        std::thread::spawn(move || {
            let set = |s: OfferState| {
                *st.lock().unwrap_or_else(|e| e.into_inner()) = s;
                wake();
            };
            let offer = match pairing::offer_rooms(cfg, &also, bundle, &gleanash_net::keys::new_code(), member) {
                Ok(o) => o,
                Err(e) => return set(OfferState::Failed(pair_error(e, &relay, At::Offer))),
            };
            let (code, until) = (offer.code(), Instant::now() + expiry);
            let mut down = offer.extra_down();
            set(OfferState::Showing { code: code.clone(), until, build_down: down });
            loop {
                if stop.load(Ordering::Relaxed) {
                    offer.cancel();
                    return;
                }
                match offer.wait(Duration::from_millis(200)) {
                    Some(Ok(j)) => return set(OfferState::Paired(if j.name.is_empty() { tr("새 기기").into() } else { j.name })),
                    Some(Err(e)) => return set(OfferState::Failed(pair_error(e, &relay, At::Offer))),
                    None => {}
                }
                if offer.extra_down() != down {
                    down = !down;
                    set(OfferState::Showing { code: code.clone(), until, build_down: down });
                }
            }
        });
        OfferUi { state, cancel }
    }

    pub fn state(&self) -> OfferState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for OfferUi {
    /// Closing the dialog withdraws the code.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// A QR code as rows of dark modules.
pub struct Qr {
    pub size: usize,
    pub dark: Vec<bool>,
}

pub fn qr(text: &str) -> Option<Qr> {
    let q = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let n = q.size() as usize;
    let dark = (0..n * n).map(|i| q.get_module((i % n) as i32, (i / n) as i32)).collect();
    Some(Qr { size: n, dark })
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes() {
        assert_eq!(super::clean_code("k7qm 2xpa-9rtd").as_deref(), Some("K7QM-2XPA-9RTD"));
        assert_eq!(super::clean_code("short"), None);
    }

    #[test]
    fn link_and_qr() {
        let l = crate::sync::pairing_link("https://ex.pages.dev/", "K7QM-2XPA-9RTD");
        assert_eq!(l, "https://ex.pages.dev/#j=K7QM2XPA9RTD");
        let q = super::qr(&l).unwrap();
        assert!(q.size >= 21 && q.dark.len() == q.size * q.size);
        // Finder pattern corner.
        assert!(q.dark[0] && q.dark[6] && !q.dark[q.size + 1]);
    }

    /// A library on the build relay has the old link, byte for byte;
    /// one on another relay adds `&r=…&m=…` (tag made with the library's PSK); a 125-byte link is QR version 8.
    #[test]
    fn link_with_the_librarys_relay() {
        use gleanash_net::keys::relay_qr_ok;
        let psk = [3u8; 48];
        let (origin, code) = ("https://ex.pages.dev", "K7QM-2XPA-9RTD");
        let old = crate::sync::pairing_link(origin, code);
        for same in ["wss://relay.build.example", "WSS://Relay.Build.example/"] {
            assert_eq!(crate::sync::pairing_link(origin, code) + &crate::sync::pairing_link_extra(same, "wss://relay.build.example", &psk), old, "{same}: the old link");
        }
        let extra = crate::sync::pairing_link_extra("wss://gleanash-relay.myname.workers.dev", "wss://relay.build.example", &psk);
        assert!(extra.starts_with("&r=gleanash-relay.myname.workers.dev&m="), "{extra}");
        let m = extra.rsplit("&m=").next().unwrap();
        assert_eq!(m.len(), 12);
        assert!(relay_qr_ok(&psk, "gleanash-relay.myname.workers.dev", m));
        assert!(!relay_qr_ok(&[4u8; 48], "gleanash-relay.myname.workers.dev", m), "another library's key");
        // Without a build relay (placeholder build) every library carries its relay.
        assert!(crate::sync::pairing_link_extra("wss://a.example", "", &psk).starts_with("&r=a.example&m="));
        assert_eq!(crate::sync::pairing_link_extra("", "wss://relay.build.example", &psk), "", "no relay: nothing to say");
        // A long own domain: 125 bytes, QR version 8 (size 49).
        let host = format!("relay.{}.example.com", "x".repeat(65 - "relay.".len() - ".example.com".len()));
        let link = crate::sync::pairing_link("https://gleanash.pages.dev", code) + &crate::sync::pairing_link_extra(&format!("wss://{host}"), "wss://relay.build.example", &psk);
        assert_eq!(link.len(), 125);
        assert_eq!(super::qr(&link).unwrap().size, 49);
    }
}
