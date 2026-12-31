//! Time to "the player has what it needs for its first frame" for a video that another device holds
//! (PERF_NOTES.md "first frame of a video that is still arriving").
//!
//! Real engine, real store, real segment checks, a local relay and a real direct (WebRTC) path, as in
//! `live.rs`: device `a` (archive) holds the video; device `b` (cache, like the web app) is asked for it
//! by a user request (`want_original`, the viewer opening it). The clock starts at that request.
//! There is no player here: the harness asks for the plaintext ranges a player asks for before it can
//! draw its first frame and notes when they are all readable:
//!
//! * `moov` first (fast start): bytes `[0, end of moov + 2 MiB)`, the head, the `moov` box and the first
//!   chunk of the media data;
//! * `moov` last: the head `[0, 64 KiB)`, then the `moov` box at the end of the file, then the first
//!   2 MiB of the media data (a player that does not find `moov` in the head asks for the end of the file).
//!
//! `FF_MODE=after` (default on this branch) reads each range as soon as it can be read: from the part
//! (`Store::part_reader`, the verified front) while the file arrives, from the placed file once it is
//! there. `FF_MODE=before` waits for the placed file and then reads the ranges: what the code did
//! before originals could be read while they arrive (play only after the whole file is in place); it uses only
//! calls that exist at 6ac805e, so the same file runs there with the `AFTER` block cut out
//! (`tools/ff-measure.mjs` does that).
//!
//! ```text
//! FF_VIDEO=<plain mp4> FF_TRIALS=3 FF_MODE=after FF_PORT=<free port> FF_TMP=<scratch dir> \
//!   cargo test -p gleanash-sync --features native --release --test first_frame -- --ignored --nocapture
//! ```
//! Prints one `FF {json}` line per trial. Make the videos with `tools/ff-video.mjs`.

use gleanash_net::RoomSecrets;
use gleanash_store::core::Op;
use gleanash_store::{new_id, BlobKind, KeyBundle, Options, Store};
use gleanash_sync::native::{Node, NodeConfig, SegFeed};
use gleanash_sync::*;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path as FsPath, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ID: &str = "ffvideo1";
/// The first chunk of media data a player reads (the desktop answers ranges in pieces of 2 MiB).
const FIRST_MEDIA: u64 = 2 << 20;
const HEAD: u64 = 64 << 10;

struct Relay {
    child: Child,
    ws: String,
}

impl Relay {
    fn start(port: u16, tmp: &FsPath) -> Relay {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let dev = root.join("relay").join("test").join("dev.mjs").canonicalize().expect("relay/test/dev.mjs");
        let launcher = tmp.join("relay-launch.mjs");
        std::fs::write(
            &launcher,
            r#"import { pathToFileURL } from "node:url";
const { startRelay } = await import(pathToFileURL(process.argv[2]).href);
const r = await startRelay({ port: +process.argv[3], vars: { RATE_PER_SEC: "100000", RATE_BURST: "200000" } });
console.log("ready " + r.ws);
process.stdin.on("end", async () => { await r.stop(); process.exit(0); });
process.stdin.resume();
"#,
        )
        .unwrap();
        let mut child = Command::new("node").arg(&launcher).arg(&dev).arg(port.to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("node");
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ws = loop {
            match lines.next() {
                Some(Ok(l)) if l.starts_with("ready ") => break l[6..].to_string(),
                Some(Ok(_)) => continue,
                _ => panic!("relay did not start"),
            }
        };
        Relay { child, ws }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.stdin.take().map(|mut s| s.flush());
        if cfg!(windows) {
            let pid = self.child.id().to_string();
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        } else {
            // The launcher stops the relay when its input ends, and only it can: wrangler has a process group of its
            // own, and killed first the launcher would leave a relay behind that answers on this port.
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(15) && matches!(self.child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn seal_key(id: &str) -> [u8; 32] {
    let mut k = [0u8; 32];
    for (i, b) in id.bytes().enumerate() {
        k[i % 32] ^= b.wrapping_mul(31).wrapping_add(i as u8);
    }
    k
}

struct Feed(gleanash_fileseal::PrefixVerifier);
impl SegFeed for Feed {
    fn feed(&mut self, d: &[u8]) -> Result<Option<u64>, ()> {
        self.0.feed(d).map_err(|_| ())
    }
    fn more_follows(&mut self) -> Result<Option<u64>, ()> {
        self.0.more_follows().map_err(|_| ())
    }
}

fn dk_for(tag: &str) -> [u8; 32] {
    let seed = format!("{tag}{}{}", new_id(), std::process::id());
    let mut dk = [0u8; 32];
    for (i, b) in seed.bytes().enumerate() {
        dk[i % 32] = dk[i % 32].wrapping_mul(31).wrapping_add(b);
    }
    dk
}

struct Dev {
    store: Arc<Store>,
    node: Option<Node>,
}

impl Drop for Dev {
    fn drop(&mut self) {
        if let Some(n) = self.node.take() {
            n.stop();
        }
    }
}

fn create(base: &FsPath, name: &str, lib: &str) -> (Arc<Store>, PathBuf) {
    let (dir, app) = (base.join(name).join("lib"), base.join(name).join("app"));
    let keys = KeyBundle { salt: "cw==".into(), iter: 1, wrapped_dk: "dw==".into(), ..Default::default() };
    let s = Store::create(&dir, &app, lib, &keys, Options::default()).unwrap();
    std::fs::create_dir_all(&app).unwrap();
    (Arc::new(s), app)
}

fn start(store: Arc<Store>, app: &FsPath, ws: &str, dk: &[u8; 32], role: Role) -> Dev {
    let mut c = NodeConfig::new(ws, RoomSecrets::from_dk(dk));
    c.stun = None;
    c.direct = true;
    let ms = Duration::from_millis;
    c.timeouts = Some(gleanash_net::Timeouts { leave_grace: ms(1000), direct_retry: ms(1000), direct_retry_max: ms(4000), ice: ms(5000), ..Default::default() });
    c.instance = Some(format!("inst-{}", app.to_string_lossy().bytes().map(|b| b as usize).sum::<usize>()));
    c.sync = Config { role, tunnel_original_limit: 20 << 20, ..Config::default() };
    c.state_path = Some(app.join("sync-state.json"));
    // What the desktop session does: the whole file is verified when it is complete (the authority),
    // and the segments are checked as they arrive (the verified front that a reader may read).
    c.verify = Some(Arc::new(|id: &str, _: BlobKind, src: gleanash_sync::native::BlobSrc| {
        use gleanash_sync::native::BlobSrc;
        let ok = match src {
            BlobSrc::File(f, _) => gleanash_fileseal::verify(f, &seal_key(id), &format!("gleanash:original:{id}")).is_ok(),
            _ => true,
        };
        (if ok { gleanash_sync::Verdict::Good } else { gleanash_sync::Verdict::Bad }, format!("fk-{id}"))
    }));
    c.seg_check = Some(Arc::new(|id: &str, kind: BlobKind| {
        (kind == BlobKind::Original && id == ID).then(|| Box::new(Feed(gleanash_fileseal::PrefixVerifier::new(&seal_key(id), &format!("gleanash:original:{id}")))) as Box<dyn SegFeed>)
    }));
    c.notify = Some(Arc::new(|n: &Note| {
        if let Note::Error { text } = n {
            eprintln!("  note: {text}");
        }
    }));
    let node = Node::start(store.clone(), c).unwrap();
    Dev { store, node: Some(node) }
}

fn wait_until(what: &str, limit: Duration, mut f: impl FnMut() -> bool) -> Duration {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "timed out after {limit:?}: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
    t.elapsed()
}

// ------------------------------------------------------------------ the video's boxes

/// What the harness needs of the plain file: where `moov` and the media data are.
#[derive(Clone, Copy, Debug)]
struct Boxes {
    len: u64,
    moov: (u64, u64),
    mdat_payload: u64,
    moov_first: bool,
}

fn boxes_of(path: &FsPath) -> Boxes {
    let mut f = std::fs::File::open(path).unwrap();
    let len = f.metadata().unwrap().len();
    let (mut at, mut moov, mut mdat, mut mdat_seen, mut moov_first) = (0u64, None, None, false, false);
    while at + 8 <= len {
        let mut h = [0u8; 16];
        f.seek(SeekFrom::Start(at)).unwrap();
        let n = f.read(&mut h).unwrap();
        assert!(n >= 8);
        let (mut size, mut hl) = (u32::from_be_bytes(h[0..4].try_into().unwrap()) as u64, 8);
        if size == 1 {
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
            hl = 16;
        } else if size == 0 {
            size = len - at;
        }
        match &h[4..8] {
            b"moov" => {
                moov = Some((at, at + size));
                moov_first = !mdat_seen;
            }
            b"mdat" if mdat.is_none() => {
                mdat = Some(at + hl);
                mdat_seen = true;
            }
            _ => {}
        }
        at += size;
    }
    Boxes { len, moov: moov.expect("a moov box"), mdat_payload: mdat.expect("an mdat box"), moov_first }
}

/// The plaintext ranges a player needs before its first frame, in the order it asks.
fn needed(b: &Boxes) -> Vec<(&'static str, u64, u64)> {
    if b.moov_first {
        vec![("front", 0, (b.moov.1 + FIRST_MEDIA).min(b.len))]
    } else {
        vec![("head", 0, HEAD.min(b.len)), ("moov", b.moov.0, b.moov.1 - b.moov.0), ("media", b.mdat_payload, FIRST_MEDIA.min(b.len - b.mdat_payload))]
    }
}

// ------------------------------------------------------------------ reading

/// A placed file as sealed bytes at positions.
struct PlacedSrc {
    store: Arc<Store>,
    len: u64,
}
impl gleanash_fileseal::ReadAt for PlacedSrc {
    fn size(&self) -> std::io::Result<u64> {
        Ok(self.len)
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        let b = self.store.read_blob(ID, BlobKind::Original, off, buf.len())?;
        if b.len() != buf.len() {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf.copy_from_slice(&b);
        Ok(())
    }
}

// AFTER:begin
/// A partial download as sealed bytes at positions.
struct PartSrc(Arc<gleanash_store::PartReader>);
impl gleanash_fileseal::ReadAt for PartSrc {
    fn size(&self) -> std::io::Result<u64> {
        Ok(self.0.size())
    }
    fn read_exact_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        self.0.read_exact_at(buf, off)
    }
}

/// The sealed length that must be readable (verified) for the plaintext `[0, end)`: the segments
/// that hold it. The last segment of the file is only readable once the file is placed.
fn sealed_front_for(end: u64) -> u64 {
    let seg = 1u64 << gleanash_fileseal::SEG_LOG;
    gleanash_fileseal::HEADER_LEN as u64 + end.div_ceil(seg) * (seg + gleanash_fileseal::TAG_LEN as u64)
}
// AFTER:end

#[derive(Default, Debug)]
struct Times {
    /// From the request: the download exists (a part is published).
    started: Option<f64>,
    /// Each needed range readable and read, in order.
    ranges: Vec<(&'static str, f64)>,
    /// The whole file placed.
    done: f64,
    /// Sealed bytes that came ahead into memory (`Counters::range_bytes_in`), and the windows asked for.
    range_bytes: u64,
    windows: u32,
}

fn trial(base: &FsPath, ws: &str, video: &FsPath, boxes: &Boxes, after: bool, bprime: bool) -> Times {
    let dk = dk_for("ff");
    let (sa, aa) = create(base, "a", "lib-ff");
    let key = seal_key(ID);
    let aad = format!("gleanash:original:{ID}");
    let mut sealer = gleanash_fileseal::SealReader::new(&key, &aad, std::fs::File::open(video).unwrap());
    sa.put_original(ID, &mut sealer).unwrap();
    let sealed_len = gleanash_fileseal::sealed_len(boxes.len);
    sa.commit(&[Op::Put { id: ID.into(), kind: "i".into(), v: "sealed-ff".into(), k: None }]).unwrap();
    let a = start(sa, &aa, ws, &dk, Role::Archive);
    let (sb, ab) = create(base, "b", "lib-ff");
    let b = start(sb.clone(), &ab, ws, &dk, Role::Cache);
    wait_until("peers up", Duration::from_secs(60), || {
        let (x, y) = (a.node.as_ref().unwrap().status(), b.node.as_ref().unwrap().status());
        x.peers.len() == 1 && y.peers.len() == 1 && x.peers[0].role.is_some() && y.peers[0].role.is_some() && y.peers[0].path == Path::Direct
    });
    wait_until("record on b", Duration::from_secs(60), || sa_state(&a) == sa_state(&b));
    // Let the holder's announcements and the first reconcile settle: the request then goes out on its own.
    std::thread::sleep(Duration::from_millis(1500));
    let plan = needed(boxes);
    let mut t = Times::default();
    let t0 = Instant::now();
    b.node.as_ref().unwrap().want_original(ID);
    let limit = Duration::from_secs(900);
    let mut next = 0usize;
    let _ = (after, bprime);
    // AFTER:begin
    let mut reader: Option<Arc<gleanash_store::PartReader>> = None;
    // AFTER:end
    while next < plan.len() {
        assert!(t0.elapsed() < limit, "no download in {limit:?} (range {next})");
        let placed = sb.has_blob(ID, BlobKind::Original);
        if placed && t.done == 0.0 {
            t.done = t0.elapsed().as_secs_f64();
        }
        let (name, off, len) = plan[next];
        let mut read_ok = false;
        if placed {
            let o = gleanash_fileseal::Opener::new(PlacedSrc { store: sb.clone(), len: sealed_len }, &key, &aad).unwrap();
            let got = o.read_range(off, len).unwrap();
            assert_eq!(got.len() as u64, len);
            read_ok = true;
        }
        // AFTER:begin
        if after && !placed {
            if t.started.is_none() && sb.part_pub(ID).is_some() {
                t.started = Some(t0.elapsed().as_secs_f64());
            }
            if reader.is_none() {
                reader = sb.part_reader(ID).ok().map(|r| Arc::new(r.with_tag(Some("ff".into()))));
            }
            if let Some(r) = &reader {
                match r.readable() {
                    Ok(ready) if ready >= sealed_front_for(off + len).min(u64::MAX) && off + len < boxes.len.saturating_sub(1 << gleanash_fileseal::SEG_LOG) => {
                        let o = gleanash_fileseal::Opener::new(PartSrc(r.clone()), &key, &aad).unwrap();
                        match o.read_range(off, len) {
                            Ok(got) => {
                                assert_eq!(got.len() as u64, len);
                                read_ok = true;
                            }
                            Err(e) => panic!("range {name} was announced readable: {e:?}"),
                        }
                    }
                    Ok(_) if bprime => {
                        // Not all in the front: the segments that hold it, each from the front or from memory.
                        let g = gleanash_fileseal::Geometry::of_sealed(gleanash_fileseal::SEG_LOG, sealed_len).unwrap();
                        let seg = g.seg_size();
                        let missing = (off / seg..=(off + len - 1) / seg).find(|&i| !r.can_read(g.segment_offset(i), g.segment_plain_len(i) + gleanash_fileseal::TAG_LEN as u64));
                        match missing {
                            Some(i) => {
                                if let Some((woff, wlen)) = gleanash_store::range_window(sealed_len, g.seg_log, g.segment_offset(i)).filter(|(o, _)| r.share().range_is_far(*o)) {
                                    if let gleanash_store::RangeClaim::Ask { off: ao, len: al } = r.share().range_claim(r.tag(), woff, wlen) {
                                        b.node.as_ref().unwrap().want_range(ID, ao, al);
                                        t.windows += 1;
                                    }
                                }
                            }
                            None => {
                                let o = gleanash_fileseal::Opener::new(PartSrc(r.clone()), &key, &aad).unwrap();
                                match o.read_range(off, len) {
                                    Ok(got) => {
                                        assert_eq!(got.len() as u64, len);
                                        read_ok = true;
                                    }
                                    Err(e) => panic!("range {name} was readable (front or memory) but did not read: {e:?}"),
                                }
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(_) => reader = None,
                }
            }
        }
        // AFTER:end
        if read_ok {
            t.ranges.push((name, t0.elapsed().as_secs_f64()));
            next += 1;
            continue;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // Let the download finish (the time of the whole file, for the record), then leave.
    wait_until("file placed", Duration::from_secs(900), || sb.has_blob(ID, BlobKind::Original));
    if t.done == 0.0 {
        t.done = t0.elapsed().as_secs_f64();
    }
    // AFTER:begin
    t.range_bytes = b.node.as_ref().unwrap().counters().range_bytes_in;
    // AFTER:end
    drop(b);
    drop(a);
    t
}

fn sa_state(d: &Dev) -> (gleanash_store::core::VClock, String) {
    d.store.with(|r| (r.vector().clone(), r.digest()))
}

#[test]
#[ignore = "a measurement: needs FF_VIDEO (tools/ff-video.mjs), see the top of the file"]
fn first_frame() {
    let video = PathBuf::from(std::env::var("FF_VIDEO").expect("FF_VIDEO=<plain mp4>"));
    let port: u16 = std::env::var("FF_PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(8871);
    let trials: usize = std::env::var("FF_TRIALS").ok().and_then(|s| s.parse().ok()).unwrap_or(3);
    let mode = std::env::var("FF_MODE").unwrap_or_else(|_| "after".into());
    let (after, bprime) = (mode != "before", mode == "bprime");
    let tmp = PathBuf::from(std::env::var("FF_TMP").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned())).join(format!("gl-ff-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let boxes = boxes_of(&video);
    eprintln!("video {:.1} MB, moov {} at {}..{}, media from {}", boxes.len as f64 / 1e6, if boxes.moov_first { "first" } else { "last" }, boxes.moov.0, boxes.moov.1, boxes.mdat_payload);
    let relay = Relay::start(port, &tmp);
    let ws = relay.ws.clone();
    for k in 0..trials {
        let base = tmp.join(format!("t{k}"));
        std::fs::create_dir_all(&base).unwrap();
        let t = trial(&base, &ws, &video, &boxes, after, bprime);
        let first = t.ranges.last().map(|r| r.1).unwrap_or(f64::NAN);
        let ranges: Vec<String> = t.ranges.iter().map(|(n, s)| format!("\"{n}\":{s:.3}")).collect();
        println!(
            "FF {{\"mode\":\"{mode}\",\"mb\":{:.0},\"moov\":\"{}\",\"trial\":{k},\"first_frame_s\":{first:.3},\"started_s\":{},\"ranges\":{{{}}},\"done_s\":{:.3},\"mb_per_s\":{:.1},\"range_mb\":{:.2},\"windows\":{}}}",
            boxes.len as f64 / 1e6,
            if boxes.moov_first { "first" } else { "last" },
            t.started.map_or("null".into(), |s| format!("{s:.3}")),
            ranges.join(","),
            t.done,
            boxes.len as f64 / 1e6 / t.done,
            t.range_bytes as f64 / 1e6,
            t.windows
        );
        let _ = std::fs::remove_dir_all(&base);
    }
    drop(relay);
    let _ = std::fs::remove_dir_all(&tmp);
}
