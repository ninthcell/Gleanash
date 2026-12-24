//! On-disk formats: the snapshot file, journal units, atomic file writes and
//! the device marker kept outside the library folder.
//!
//! Journal: one unit per local commit, applied remote delta, full reconcile
//! or device-id rotation, written with one `write`:
//!
//! ```text
//! {"seq":812,"u":{"t":"local","dev":"k3x…","n":40,"ops":[…]}}
//! {"c":812}
//! ```
//!
//! The second line is the commit marker. Replay applies a unit only when its
//! marker is complete, so a unit is either fully there or not at all; units
//! are replayed in `seq` order on top of the snapshot (which records the last
//! `seq` it contains) by running the same core operation again. The core is
//! deterministic, so replay reproduces the state exactly, vector and horizon
//! included.

use crate::kept::{KeepList, Kept};
use gleanash_core::member::carry::Edit;
use gleanash_core::{Delta, Listing, Op, Record, Replica, SharedSnapshot, Snapshot, VClock};
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const FORMAT: u32 = 1;

/// `library.json`
#[derive(Serialize, Deserialize)]
pub struct SnapFile {
    pub format: u32,
    /// Last journal unit contained.
    pub seq: u64,
    pub rep: Snapshot,
    /// Key epoch of the replica and the cuts that closed the earlier ones
    /// (§13; `Replica::set_epoch`), and the fingerprints of the epochs of
    /// its path (VERIFY_FINDINGS G4; missing in a store from before them,
    /// see `Store::set_epoch`). Epoch 0 omitted.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub epoch: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cuts: BTreeMap<u32, VClock>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fps: BTreeMap<u32, String>,
    /// This device's own-edit log (§13.4, `member::carry`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<Edit>,
    /// "Recently deleted" (`kept.rs`), up to `seq`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<Kept>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// `library.json` as written from a snapshot that shares the records with the
/// replica (taken under the lock, serialized outside it): the same JSON.
#[derive(Serialize)]
pub struct SnapOut<'a> {
    pub format: u32,
    pub seq: u64,
    pub rep: &'a SharedSnapshot,
    #[serde(skip_serializing_if = "is_zero")]
    pub epoch: u32,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub cuts: &'a BTreeMap<u32, VClock>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fps: &'a BTreeMap<u32, String>,
    #[serde(skip_serializing_if = "<[Edit]>::is_empty")]
    pub log: &'a [Edit],
    #[serde(skip_serializing_if = "<[Kept]>::is_empty")]
    pub kept: &'a [Kept],
}

#[derive(Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum UnitRef<'a> {
    /// A local commit by device `dev` whose counter was `n` before it, with
    /// the own-edit log entries it made (§13.4: an entry is in the log iff
    /// its commit is in the journal).
    Local {
        dev: &'a str,
        n: u64,
        ops: &'a [Op],
        #[serde(skip_serializing_if = "<[Edit]>::is_empty")]
        log: &'a [Edit],
    },
    Delta { d: &'a Delta },
    Full { l: &'a Listing, f: &'a [Record] },
    /// Versions lost here taken back from a peer at equal vectors
    /// (`Replica::restore_lost`, VERIFY_FINDINGS A7).
    Restore { l: &'a Listing, f: &'a [Record] },
    Rotate { dev: &'a str },
    /// The replica moved to key epoch `e` (the issuer of a rekey, §13.3).
    /// `cuts` and `fps` (the path's fingerprints, G4) as pairs: integer map
    /// keys do not survive the tagged enum.
    Epoch {
        e: u32,
        cuts: &'a [(u32, VClock)],
        #[serde(skip_serializing_if = "<[(u32, String)]>::is_empty")]
        fps: &'a [(u32, String)],
    },
    /// "Delete now" in recently deleted (`kept.rs`).
    Forget { ids: &'a [String] },
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Unit {
    Local {
        dev: String,
        n: u64,
        ops: Vec<Op>,
        #[serde(default)]
        log: Vec<Edit>,
    },
    Delta { d: Delta },
    Full { l: Listing, f: Vec<Record> },
    Restore { l: Listing, f: Vec<Record> },
    Rotate { dev: String },
    Epoch {
        e: u32,
        cuts: Vec<(u32, VClock)>,
        #[serde(default)]
        fps: Vec<(u32, String)>,
    },
    Forget { ids: Vec<String> },
}

#[derive(Serialize)]
struct BodyRef<'a> {
    seq: u64,
    /// When the unit was applied (ms; 0 omitted: units from before this
    /// field replay at the time of the open). Dates "recently deleted".
    #[serde(skip_serializing_if = "is_zero64")]
    at: u64,
    u: &'a UnitRef<'a>,
}
#[derive(Deserialize)]
struct Body {
    seq: u64,
    #[serde(default)]
    at: u64,
    u: Unit,
}

fn is_zero64(n: &u64) -> bool {
    *n == 0
}
#[derive(Deserialize)]
struct Commit {
    c: u64,
}

pub fn encode(seq: u64, u: &UnitRef) -> Vec<u8> {
    encode_at(seq, 0, u)
}

pub fn encode_at(seq: u64, at: u64, u: &UnitRef) -> Vec<u8> {
    let mut out = serde_json::to_vec(&BodyRef { seq, at, u }).expect("journal unit serializes");
    out.push(b'\n');
    out.extend_from_slice(format!("{{\"c\":{seq}}}\n").as_bytes());
    out
}

pub struct Parsed {
    pub units: Vec<(u64, Unit)>,
    /// Each unit's `at` (0: not recorded).
    pub ats: Vec<u64>,
    /// End of the last complete unit before the first break; anything after
    /// it is a torn or garbled tail.
    pub valid_end: usize,
}

/// The complete units up to the first break. A break is anything that is not
/// "body line, then its commit line": a line that is neither, a body without
/// its commit, a commit of another unit. Every unit is written with one
/// `write` and fsynced as a prefix, so after a power cut the unfsynced tail
/// may be cut short (torn) or hold garbage in the middle (zeros, stale
/// sectors) with whole units after it; both are cut off at the first break
/// (VERIFY_FINDINGS D7: the garbled case used to refuse to open with
/// "journal skips"). Units after a break are never replayed: they might
/// follow a lost one.
pub fn parse(bytes: &[u8]) -> Parsed {
    let mut units = vec![];
    let mut ats = vec![];
    let mut pending: Option<Body> = None;
    let mut valid_end = 0;
    let mut pos = 0;
    while let Some(nl) = bytes[pos..].iter().position(|b| *b == b'\n') {
        let line = &bytes[pos..pos + nl];
        pos += nl + 1;
        if pending.is_none() {
            match serde_json::from_slice::<Body>(line) {
                Ok(b) => pending = Some(b),
                Err(_) => break,
            }
        } else {
            match serde_json::from_slice::<Commit>(line) {
                Ok(c) if pending.as_ref().is_some_and(|b| b.seq == c.c) => {
                    let b = pending.take().unwrap();
                    ats.push(b.at);
                    units.push((b.seq, b.u));
                    valid_end = pos;
                }
                _ => break,
            }
        }
    }
    Parsed { units, ats, valid_end }
}

/// Run a unit again. Errors mean the journal does not belong to this state.
/// A local commit's log entries are appended to `log`.
pub fn replay(rep: &mut Replica, log: &mut Vec<Edit>, kept: &mut KeepList, at: u64, u: Unit) -> Result<(), String> {
    let r = replay_unit(rep, log, kept, u);
    kept.capture(rep.take_deaths(), at);
    r
}

fn replay_unit(rep: &mut Replica, log: &mut Vec<Edit>, kept: &mut KeepList, u: Unit) -> Result<(), String> {
    match u {
        Unit::Forget { ids } => {
            kept.forget(&ids);
            Ok(())
        }
        Unit::Local { dev, n, ops, log: l } => {
            if rep.device() != dev || rep.counter() != n {
                return Err(format!("local commit by {dev} at {n}, but the store is {} at {}", rep.device(), rep.counter()));
            }
            rep.commit(&ops).map_err(|e| e.to_string())?;
            log.extend(l);
            Ok(())
        }
        Unit::Epoch { e, cuts, fps } => {
            rep.set_epoch(e, fps.into_iter().collect(), cuts.into_iter().collect());
            Ok(())
        }
        // Applied once already, after the epoch guard of that time (a unit
        // journaled before G1 may hold a tomb today's guard refuses; the
        // store drops those after the replay).
        Unit::Delta { d } => rep.replaying(|r| r.apply_delta(&d)).map(|_| ()).map_err(|e| e.to_string()),
        Unit::Full { l, f } => rep.replaying(|r| r.apply_full(&l, &f)).map(|_| ()).map_err(|e| e.to_string()),
        Unit::Restore { l, f } => rep.replaying(|r| r.restore_lost(&l, &f)).map(|_| ()).map_err(|e| e.to_string()),
        Unit::Rotate { dev } => rep.rotate(dev).map_err(|e| e.to_string()),
    }
}

/// Make a rename or a new file inside `dir` durable (POSIX needs the folder
/// itself flushed; Windows has no such step).
pub fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Write `name` inside `dir` so that it is either the old or the new content,
/// never a mix: temp file, fsync, optional `.bak` of the old one, rename,
/// flush the folder.
pub fn write_atomic(dir: &Path, name: &str, bytes: &[u8], backup: bool, sync: bool) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    let path = dir.join(name);
    // A write that fails (no space) leaves nothing behind: a half temp file
    // would only take more of the little space there is.
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        crate::space::write_all(&mut f, &tmp, bytes)?;
        if sync {
            crate::space::check_fsync(&tmp)?;
            f.sync_all()?;
        }
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if backup && path.exists() {
        // Whole or not at all (a half `.bak` is a trap for a manual repair);
        // a failure keeps the previous `.bak`.
        let bak_tmp = dir.join(format!("{name}.bak.tmp"));
        let ok = std::fs::read(&path).and_then(|old| {
            let mut f = std::fs::File::create(&bak_tmp)?;
            crate::space::write_all(&mut f, &bak_tmp, &old)?;
            if sync {
                f.sync_all()?;
            }
            drop(f);
            rename(&bak_tmp, &dir.join(format!("{name}.bak")))
        });
        if ok.is_err() {
            let _ = std::fs::remove_file(&bak_tmp);
        }
    }
    rename(&tmp, &path)?;
    if sync {
        sync_dir(dir);
    }
    Ok(())
}

// ---------------------------------------------------------------- device marker (§11, §2.6-2)

/// Kept in the app's own data folder, not in the library: "the store at this
/// path, of this library, ran as `device` and may have shown its dots up to
/// `counter` to others". A library folder that was copied (to another path
/// or computer) finds no marker; one restored from an older copy finds a
/// higher counter. Both must continue under a new device id.
///
/// `clean` (verify/SyncModel/Identity.lean `cleanRule`): written true only by
/// a clean close, after the last flush, when nothing more will be written;
/// cleared (durably) by the open that keeps the id, before anything is
/// written. The id is kept only when the last session at this path closed
/// cleanly: after a kill or power cut the folder's files may have been copied
/// with an unfsynced tail the original then lost, so the original must not
/// write those dots again (`copy_elsewhere_breaks_u1`, `restore_breaks_u1`).
/// A marker without the field (older versions) reads as not clean.
///
/// `host`: a value of the computer the store runs on, for a platform
/// that offers one (the Mac: a hash of its hardware UUID and the library id; iOS: of values made on the
/// device that no copy of the app's data carries along). A marker written on
/// another computer (a migrated user folder, a restored volume) shows a different value, and the id is
/// replaced. Empty = this platform keeps none (Windows): the field is then not written and not read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub path: String,
    pub lib: String,
    pub device: String,
    pub counter: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clean: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
}

fn fnv64(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

pub fn marker_dir(app_data: &Path) -> PathBuf {
    app_data.join("devices")
}

fn marker_name(path: &str, lib: &str) -> String {
    format!("{:016x}.json", fnv64(&format!("{path}\n{lib}")))
}

pub fn read_marker(app_data: &Path, path: &str, lib: &str) -> Option<Marker> {
    let b = std::fs::read(marker_dir(app_data).join(marker_name(path, lib))).ok()?;
    serde_json::from_slice::<Marker>(&b).ok().filter(|m| m.path == path && m.lib == lib)
}

pub fn write_marker(app_data: &Path, m: &Marker, sync: bool) -> std::io::Result<()> {
    let dir = marker_dir(app_data);
    std::fs::create_dir_all(&dir)?;
    write_atomic(&dir, &marker_name(&m.path, &m.lib), &serde_json::to_vec(m).unwrap_or_default(), false, sync)
}

/// The folder's path as it stays from one start of the app to the next: its real path, and on iOS its
/// place in the app's container (`~/…`). iOS moves the container with every update of the app; named by
/// its whole path, the library would look like a copy of itself after each.
pub fn lasting_path(dir: &Path) -> PathBuf {
    let p = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !cfg!(target_os = "ios") {
        return p;
    }
    std::env::home_dir().and_then(|home| in_container(&p, &home)).unwrap_or(p)
}

/// `p` named from the container `home` it is in; `None` when it is not in it.
pub(crate) fn in_container(p: &Path, home: &Path) -> Option<PathBuf> {
    // The home the system gives goes through a link (`/var` is `/private/var`).
    let real = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let rest = p.strip_prefix(&real).or_else(|_| p.strip_prefix(home)).ok()?;
    Some(Path::new("~").join(rest))
}

/// The identity of a library folder for its marker.
pub fn path_key(dir: &Path) -> String {
    let s = lasting_path(dir).to_string_lossy().to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// `rename`, retried briefly: on Windows a virus scanner or the search
/// indexer may hold a file that was just written, and the rename is refused
/// for a moment.
pub fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut wait = 1;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && wait <= 256 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
            }
            r => return r,
        }
    }
}
