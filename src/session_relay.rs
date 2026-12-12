//! The library's relay as its record says: the
//! record's `relay` and `relay_old` fields, the move made on this computer, the
//! follow of a move made elsewhere, the device record's `relay`, the progress
//! "devices on the new relay n/m", and the notices.
//!
//! The rule: the library record's `relay` wins over everything stored on this
//! device (`SyncOpts::for_library`); `LibSync.relay` is a cache of it. Every
//! re-merge that may bring a changed record (`Session::refresh`) runs
//! [`Session::follow_relay`].

use super::*;
use crate::relaymove::{self, same_relay, OldRelay};
use crate::sync::{relay_ok, LibSync, SyncOpts};
use gleanash_sync::PeerSync;

/// How long the main relay may stay silent before the person is told.
pub const RELAY_DOWN_AFTER: Duration = Duration::from_secs(30 * 60);

/// The main relay has said no `welcome` since `since` (one outage; a `welcome` ends it).
#[derive(Clone, Debug)]
pub struct RelayDown {
    url: String,
    since: std::time::Instant,
    /// The toast of this outage was shown.
    told: bool,
}

/// What the settings show of an outage that lasted past [`RELAY_DOWN_AFTER`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayOutage {
    /// Whole minutes without a `welcome`.
    pub minutes: u64,
    /// The relay as the messages write it (`wss://` taken off).
    pub host: String,
}

/// "Devices on the new relay n/m" (§4): members counted, not device ids (§3.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayProgress {
    pub moved: usize,
    pub total: usize,
    /// Names of the members that have not confirmed the new relay.
    pub left: Vec<String>,
}

impl Session {
    /// `relay_old` of the library record as written (expired entries included).
    pub fn library_relay_old(&self) -> Vec<OldRelay> {
        relaymove::old_from_value(lock(&self.merger).view().meta.get(LIBRARY).and_then(|m| m.get("relay_old")))
    }

    /// The stamp of the record's `relay` field ("" when it has none).
    fn library_relay_stamp(&self) -> String {
        lock(&self.merger).view().meta.get(LIBRARY).and_then(|m| m.h.get("relay")).cloned().unwrap_or_default()
    }

    /// The `relay` values of the library record's sibling versions: more than
    /// one distinct value means two devices changed it at the same time.
    fn library_relay_siblings(&self) -> Vec<String> {
        let keys = self.keys();
        self.store.with(|rep| {
            let Some(r) = rep.record(LIBRARY).filter(|r| r.is_live()) else { return vec![] };
            merge::decode::<MetaDoc>(r, &mut |rec, v| self.open_ver(&keys, rec, v))
                .map(|s| s.iter().filter_map(|(_, d)| d.get("relay").and_then(|v| v.as_str()).map(String::from)).collect())
                .unwrap_or_default()
        })
    }

    /// Write a move from `cur` to `new` into the library record (§3.1): `relay`
    /// and `relay_old` in one edit, with one stamp, so of two concurrent edits
    /// one takes both fields (§3.7).
    pub fn change_library_relay(&self, new: &str, cur: &str) -> Res<()> {
        let new = new.trim().to_string();
        if new.is_empty() {
            return Ok(());
        }
        self.edit_meta(LIBRARY, kind::META, &mut |m, c, now| {
            let list = relaymove::next_old(cur, &relaymove::old_from_value(m.get("relay_old")), &new, now);
            m.set("relay", new.clone().into(), c, now);
            let stamp = m.h.get("relay").cloned().unwrap_or_default();
            m.fields.insert("relay_old".into(), serde_json::to_value(&list).unwrap_or_default());
            m.h.insert("relay_old".into(), stamp);
            Ok(())
        })?;
        self.refresh();
        Ok(())
    }

    /// A relay change made on this computer (§3.3 step 4), after the
    /// pre-check passed: the record gets `relay` and `relay_old`, the local
    /// cache the new address, and the person the notice. `cur` is the relay
    /// this library used until now. The engine is moved by the caller with
    /// [`Session::move_engine_to`]; until then merges of this very change
    /// start no second move and no notice.
    pub fn record_relay_move(&self, app: &Path, new: &str, cur: &str) -> Res<()> {
        let new = new.trim().to_string();
        *lock(&self.live.relay_target) = Some(new.clone());
        *lock(&self.live.relay_superseded) = None;
        if let Err(e) = self.change_library_relay(&new, cur) {
            *lock(&self.live.relay_target) = None;
            return Err(e);
        }
        let key = format!("{new}|{}", self.library_relay_stamp());
        LibSync::update(app, &self.dir(), |l| {
            l.relay = Some(new.clone());
            l.mine = Some(new.clone());
            l.relay_noticed = key;
            l.prev.retain(|p| !same_relay(&p.url, &new));
        });
        self.emit(crate::backend::Reply::Notice(tr("릴레이를 바꿨습니다. 다른 기기는 연결되면 따라옵니다").into()));
        Ok(())
    }

    /// Restart the engine with `o` (its relay is the new one). With `wait`, give
    /// the record a moment to reach the devices connected now through the old
    /// relay: this computer leaves it with the restart. Ends the move
    /// marker either way.
    pub fn move_engine_to(&self, o: SyncOpts, wait: bool) {
        if wait {
            std::thread::sleep(Duration::from_millis(300));
            let t0 = std::time::Instant::now();
            while t0.elapsed() < Duration::from_secs(5) {
                if self.sync_status().peers.iter().all(|p| p.sync == PeerSync::InSync) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        // A move made here can lose to another device's change made at the same time (§3.7): the merge
        // that brought the winner has already sent this computer to the winner's relay (`follow_relay`).
        // This older restart, still waiting or sleeping, must not take it back to the relay it lost with.
        if wait && lock(&self.live.relay_superseded).take().is_some_and(|p| same_relay(&p, &o.relay)) {
            return;
        }
        if let Err(e) = self.start_sync(o) {
            eprintln!("sync: {e}");
        }
        *lock(&self.live.relay_target) = None;
    }

    /// After a re-merge that may have brought a changed record (§3.2): the
    /// record's `relay` is the relay of this device. A different one in the
    /// engine moves it (restart), a different one in the local cache is
    /// replaced; the person is told once per move (§4).
    pub(crate) fn follow_relay(&self) {
        let Some(rec) = self.library_relay().filter(|r| relay_ok(r)) else { return };
        let Some(cur) = self.sync_opts().map(|o| o.relay) else { return };
        let (app, dir) = (self.app.clone(), self.dir());
        let cache = LibSync::load(&app, &dir).relay.filter(|r| !r.trim().is_empty());
        let moved = !same_relay(&cur, &rec);
        let cache_other = cache.as_deref().is_some_and(|c| !same_relay(c, &rec));
        if lock(&self.live.relay_target).as_deref().is_some_and(|t| same_relay(t, &rec)) {
            return; // this computer is moving there itself
        }
        if !moved && !cache_other {
            if cache.is_none() {
                LibSync::update(&app, &dir, |l| l.relay = Some(rec.clone())); // the record's address, kept for the next start
            }
            return;
        }
        let key = format!("{rec}|{}", self.library_relay_stamp());
        // Did another device's change beat one made here at the same time (§3.7)?
        let mine = LibSync::load(&app, &dir).mine;
        let lost = mine.as_deref().is_some_and(|m| !same_relay(m, &rec) && self.library_relay_siblings().iter().any(|x| same_relay(x, m)));
        let now = now_ms();
        let told = LibSync::update(&app, &dir, |l| {
            l.relay = Some(rec.clone());
            if lost {
                if let Some(m) = l.mine.take() {
                    l.prev.retain(|p| !same_relay(&p.url, &m));
                    l.prev.insert(0, OldRelay { url: m, until: now + relaymove::OLD_RELAY_MS });
                    l.prev.truncate(relaymove::MAX_OLD_RELAYS);
                }
            }
            let first = l.relay_noticed != key;
            if first {
                l.relay_noticed = key.clone();
            }
            first
        });
        if moved {
            // A restart of ours towards another relay that is still on its way has lost: it must not start the engine.
            let prev = lock(&self.live.relay_target).replace(rec.clone());
            *lock(&self.live.relay_superseded) = prev.filter(|p| !same_relay(p, &rec));
        }
        if told {
            let host = relaymove::display_host(&rec);
            let text = if lost { trf!("다른 기기에서 같은 때에 릴레이를 {0}(으)로 바꿔 그쪽을 따릅니다", host) } else { trf!("다른 기기에서 릴레이를 {0}(으)로 바꿔 이 기기도 옮겼습니다", host) };
            self.emit(crate::backend::Reply::Notice(text));
        }
        if moved {
            if let Some(mut o) = self.sync_opts() {
                o.relay = rec;
                let me = self.me.clone();
                std::thread::spawn(move || {
                    if let Some(s) = me.upgrade() {
                        s.move_engine_to(o, false);
                    }
                });
            } else {
                *lock(&self.live.relay_target) = None;
            }
        }
    }

    /// Once the engine has finished a first sync with another device on its
    /// relay (past the first hello), the device record says so (§3.1,
    /// `relay`): "this device is on that relay". Counted per member.
    pub(crate) fn note_device_relay(&self) {
        let Some(relay) = self.sync_opts().map(|o| o.relay) else { return };
        let mut up = false;
        self.with_node(|n| up = n.status().peers.iter().any(|p| p.sync != PeerSync::Hello));
        if relay.trim().is_empty() || !up {
            return;
        }
        let dev = self.store.device();
        {
            let mut w = lock(&self.live.device_relay);
            if w.0 == dev && w.1 == relay {
                return;
            }
            if !self.info_devices().iter().any(|d| d.this) {
                return; // the device record is not here yet
            }
            *w = (dev.clone(), relay.clone());
        }
        let _ = self.edit_meta(&dev, kind::DEVICE, &mut |m, c, now| {
            if m.get("relay").and_then(|v| v.as_str()) != Some(relay.as_str()) {
                m.set("relay", relay.clone().into(), c, now);
            }
            Ok(())
        });
    }

    /// "Devices on the new relay n/m" (§4) while a move is under way: the
    /// record has an unexpired `relay_old`. A member has moved when its newest
    /// device record names the record's `relay`. None: no move under way.
    pub fn relay_move_state(&self) -> Option<RelayProgress> {
        let rec = self.library_relay()?;
        if relaymove::unexpired(&self.library_relay_old(), now_ms()).is_empty() {
            return None;
        }
        let me = self.member_file().me();
        let rows = self.info_devices();
        // Checking the members' chains is not cheap, and this runs after every merge for
        // 90 days after a move: recompute only when one of its inputs changed.
        let digest = format!("{rec}|{me}|{}|{}", self.epoch_id().n, rows.iter().map(|d| format!("{}={}@{}", d.member.clone().unwrap_or_default(), d.relay, d.relay_stamp)).collect::<Vec<_>>().join(","));
        if let Some((d, r)) = lock(&self.live.move_memo).as_ref() {
            if *d == digest {
                return r.clone();
            }
        }
        let members = self.members();
        let name_of = |id: &str| rows.iter().filter(|d| d.member.as_deref() == Some(id)).map(|d| d.doc.name.clone()).find(|n| !n.is_empty()).unwrap_or_else(|| tr("다른 기기").to_string());
        let (mut moved, mut left) = (0, vec![]);
        for id in members.keys() {
            let newest = rows.iter().filter(|d| d.member.as_deref() == Some(id.as_str()) && !d.relay.is_empty()).max_by(|a, b| a.relay_stamp.cmp(&b.relay_stamp));
            if *id == me || newest.is_some_and(|d| same_relay(&d.relay, &rec)) {
                moved += 1;
            } else {
                left.push(name_of(id));
            }
        }
        let r = (!members.is_empty()).then_some(RelayProgress { moved, total: members.len(), left });
        *lock(&self.live.move_memo) = Some((digest, r.clone()));
        r
    }

    /// The move is under way and not every member is on the new relay yet.
    pub fn relay_progress(&self) -> Option<RelayProgress> {
        self.relay_move_state().filter(|p| p.moved < p.total)
    }

    /// The old relays this computer still stays on (the value the net engine's stay uses):
    /// the record's `relay_old`
    /// and the address a lost concurrent change left, until their deadline,
    /// and not any more once every member is on the new relay.
    pub fn linger_relays(&self) -> Vec<OldRelay> {
        let Some(rec) = self.library_relay() else { return vec![] };
        let now = now_ms();
        let mut v = relaymove::unexpired(&self.library_relay_old(), now);
        v.extend(relaymove::unexpired(&LibSync::load(&self.app, &self.dir()).prev, now));
        let mut out: Vec<OldRelay> = vec![];
        for o in v {
            if !same_relay(&o.url, &rec) && !out.iter().any(|x| same_relay(&x.url, &o.url)) {
                out.push(o);
            }
        }
        if self.relay_move_state().is_some_and(|p| p.moved >= p.total) {
            return vec![];
        }
        out
    }

    /// The library's room keys of every epoch on this device's path, as the PSKs a relay link's `m` is made with.
    fn relay_psks(&self) -> Vec<gleanash_net::keys::Psk> {
        let k = self.keys();
        std::iter::once(k.dk).chain(k.ring.iter().copied()).map(|d| gleanash_net::RoomSecrets::from_dk(&d).psk).collect()
    }

    /// What the relay field of the settings holds, as an address: an address stays as typed;
    /// a relay link (`<Go origin>/#r=<relay>&m=<tag>`) gives its `r` once `m` is right for one of this library's
    /// key generations. Another library's link, or one without `r` and `m`, is [`RelayError::NotLibraryLink`].
    /// The address then goes the usual way: cleaned, pre-checked, written to the record.
    pub fn relay_from_field(&self, raw: &str) -> Result<String, relaymove::RelayError> {
        match relaymove::parse_link(raw) {
            None => Ok(raw.to_string()),
            Some(Err(e)) => Err(e),
            Some(Ok(l)) => {
                if self.relay_psks().iter().any(|psk| gleanash_net::keys::relay_qr_ok(psk, &l.relay, &l.tag)) {
                    Ok(l.relay)
                } else {
                    Err(relaymove::RelayError::NotLibraryLink)
                }
            }
        }
    }

    /// The relay QR and the link behind "Copy link" (§5.1): `<web origin>/#r=<relay>&m=<tag>` for the library's relay now,
    /// made with the current key. `None` while the library has no relay.
    pub fn relay_link(&self, web_origin: &str, relay: &str) -> Option<String> {
        relaymove::relay_link(web_origin, relay, &gleanash_net::RoomSecrets::from_dk(&self.dk()).psk)
    }

    /// The engine stays on exactly the relays `linger_relays` names now (§3.4):
    /// a relay whose deadline passed, or that every member has left, is left; one
    /// that came in with the record (a move made elsewhere) is joined. Runs after
    /// every re-merge and when the nearest deadline passes.
    pub(crate) fn sync_lingers(&self) {
        let stay = self.linger_relays();
        self.live.linger_due.store(stay.iter().map(|o| o.until).min().unwrap_or(0), Ordering::Relaxed);
        let urls: Vec<String> = stay.into_iter().map(|o| o.url).collect();
        {
            let mut cur = lock(&self.live.lingering);
            if *cur == urls {
                return;
            }
            *cur = urls.clone();
        }
        self.with_node(|n| n.set_linger_relays(urls));
    }

    /// The relay connections of the engine now (the main one first), for the device
    /// list and tests: empty while no engine runs.
    pub fn relay_states(&self) -> Vec<gleanash_net::RelayInfo> {
        let mut v = vec![];
        self.with_node(|n| v = n.relay_info());
        v
    }

    /// The main relay's last close was a limit of the room and it is not over: `(4008 | 4030, ms since the Unix
    /// epoch)`. It has its own words (the page says them); the generic "cannot reach the relay" does not apply.
    pub fn relay_cap(&self) -> Option<(u16, u64)> {
        self.relay_states().into_iter().find(|r| r.main).and_then(|r| r.cap).map(|c| (c.code, c.at_ms))
    }

    fn relay_down_after(&self) -> Duration {
        match self.live.relay_down_after_ms.load(Ordering::Relaxed) {
            0 => RELAY_DOWN_AFTER,
            ms => Duration::from_millis(ms),
        }
    }

    /// Shorten the outage threshold (tests, and the screenshot flow).
    pub fn set_relay_down_after(&self, d: Duration) {
        self.live.relay_down_after_ms.store((d.as_millis() as u64).max(1), Ordering::Relaxed);
    }

    /// Run by the events thread about twice a second: counts how long the main relay has
    /// said no `welcome` (a failed start counts from the engine's start; the relays the
    /// engine only stays on do not count) and tells once per outage when it passes
    /// [`RELAY_DOWN_AFTER`]. A `welcome` ends the outage: the next one is told again (§3.9.4).
    pub(crate) fn watch_relay_outage(&self) {
        let main = self.relay_states().into_iter().find(|r| r.main);
        let tell = {
            let mut g = lock(&self.live.relay_down);
            match main {
                // A relay that says why it turns us away (room full, daily limit) is not "cannot reach": the page names it.
                Some(r) if !r.welcomed && r.cap.is_none() => {
                    if g.as_ref().is_none_or(|d| !same_relay(&d.url, &r.url)) {
                        *g = Some(RelayDown { url: r.url, since: std::time::Instant::now(), told: false });
                    }
                    let after = self.relay_down_after();
                    match g.as_mut() {
                        Some(d) if !d.told && d.since.elapsed() >= after => {
                            d.told = true;
                            true
                        }
                        _ => false,
                    }
                }
                _ => {
                    *g = None;
                    false
                }
            }
        };
        if tell {
            self.emit(crate::backend::Reply::Notice(tr("릴레이에 30분째 연결할 수 없습니다. 동기화 설정을 확인하세요").into()));
        }
    }

    /// The main relay has said no `welcome` for [`RELAY_DOWN_AFTER`] or more, right now
    /// (the settings' `relay_down_min`); `None` while it is up, or not yet that long.
    pub fn relay_outage(&self) -> Option<RelayOutage> {
        let main = self.relay_states().into_iter().find(|r| r.main).filter(|r| !r.welcomed)?;
        let g = lock(&self.live.relay_down);
        // `told` is set by `watch_relay_outage` when the threshold passes: the status line
        // and the toast come out of the same tick.
        let d = g.as_ref().filter(|d| d.told && same_relay(&d.url, &main.url))?;
        Some(RelayOutage { minutes: d.since.elapsed().as_secs() / 60, host: relaymove::display_host(&main.url) })
    }

    /// After a re-merge: tell once that every member has moved (§4).
    pub(crate) fn after_relay_merge(&self) {
        let Some(rec) = self.library_relay() else { return };
        let Some(p) = self.relay_move_state() else { return };
        if p.total <= 1 || p.moved < p.total {
            return;
        }
        let key = format!("{rec}|{}", self.library_relay_stamp());
        let first = LibSync::update(&self.app, &self.dir(), |l| {
            let f = l.moved_noticed != key;
            if f {
                l.moved_noticed = key;
            }
            f
        });
        if first {
            self.emit(crate::backend::Reply::Notice(tr("모든 기기가 새 릴레이로 옮겨 왔습니다").into()));
        }
    }
}
