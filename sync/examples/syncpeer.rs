//! A scriptable desktop-side sync peer for the web app's tests
//! (web/tests/sync_flow.mjs): a real `gleanash_store::Store` in a folder
//! and the desktop driver (`native::Node`) over the real transport, driven
//! by JSON lines on stdin, answering with JSON lines on stdout. Records and
//! files arrive already sealed (the test seals them with the web app's own
//! Web Crypto code), so this peer needs no keys but the room secret.
//!
//! `cargo run -p gleanash-sync --features native --release --example syncpeer`
//!
//! Commands (`{"cmd": …}`), each answered by one event (`{"ev": …}`):
//!
//! - `open` {dir, app, lib, bundle: {salt, iter, wrapped_dk}, dk: hex, relay,
//!   role?: "archive", direct?: true, limit?: bytes, fetcher?: false,
//!   tomb_cap?, instance?, fast?: true, verify?: "trust" | "none"} — create or
//!   open the store, start the
//!   engine → `opened` {device}
//! - `commit` {ops: [{t: "put", id, kind, v, k?} | {t: "delete", id}]} → `committed` {device, counter}
//! - `blob` {id, kind: "thumb" | "original", path} — store a sealed file → `stored`
//! - `read` {id, kind, path} — write a held file to `path` → `read` {len | null}
//! - `status` → `status` {status (the engine's), v, digest, device, counter,
//!   items, originals, thumbs, counters, pending}
//! - `snapshot` → `snapshot` {snapshot} (the replica, sealed)
//! - `want` {id, kind} — the user opened it here → `ok`
//! - `set_direct` {on} → `ok`
//! - `fetch_reply` {n, error?, ops?, blobs?: [{kind, path}]} — answer a
//!   `fetch` event (the fake fetcher: blobs stored, ops committed) → `ok`
//! - `stop` — stop the engine, close the store, exit → `stopped`
//!
//! Events without a command: `note` {note} (errors, blobs ready, fetches),
//! `fetch` {n, url, id} (the engine asks this peer to fetch a web address:
//! the test answers with `fetch_reply`).

#[cfg(not(feature = "native"))]
fn main() {
    eprintln!("syncpeer needs --features native");
    std::process::exit(2);
}

#[cfg(feature = "native")]
fn main() {
    peer::main()
}

#[cfg(feature = "native")]
mod peer {
    use gleanash_net::{RoomSecrets, Timeouts};
    use gleanash_store::core::Op;
    use gleanash_store::{KeyBundle, Options, Store, ITEM};
    use gleanash_sync::native::{Node, NodeConfig};
    use gleanash_sync::*;
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::io::{BufRead, Write};
    use std::path::PathBuf;
    use std::sync::mpsc::{channel, Sender};

    /// The file key of item `id`'s merged record, opened with the library key
    /// (AES-256-GCM, nonce first, AAD "gleanash:item:<id>", as the apps seal).
    fn item_fk(store: &Store, dk: &[u8; 32], id: &str) -> Option<String> {
        use aes_gcm::aead::{Aead, KeyInit, Payload};
        use aes_gcm::{Aes256Gcm, Nonce};
        use gleanash_store::core::merge::{merge_item, ItemDoc};
        let c = Aes256Gcm::new(dk.into());
        let aad = format!("gleanash:item:{id}");
        let sibs: Option<Vec<(gleanash_store::core::Dot, ItemDoc)>> = store.with(|r| {
            let rec = r.record(id)?;
            rec.vers
                .iter()
                .map(|x| {
                    let b = gleanash_store::core::sha256::b64d(&x.v)?;
                    if b.len() < 28 {
                        return None;
                    }
                    let p = c.decrypt(Nonce::from_slice(&b[..12]), Payload { msg: &b[12..], aad: aad.as_bytes() }).ok()?;
                    Some((x.dot.clone(), serde_json::from_slice(&p).ok()?))
                })
                .collect()
        });
        merge_item(&sibs?).map(|d| d.file.fk).filter(|k| !k.is_empty())
    }
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn out(v: Value) {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    }

    fn unhex32(s: &str) -> Result<[u8; 32], String> {
        if s.len() != 64 {
            return Err("dk: 64 hex digits".into());
        }
        let mut k = [0u8; 32];
        for (i, b) in k.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
        }
        Ok(k)
    }

    fn kind_of(v: &Value) -> Result<BlobKind, String> {
        serde_json::from_value(v.clone()).map_err(|e| format!("kind: {e}"))
    }

    type Replies = Arc<Mutex<HashMap<u64, Sender<Value>>>>;

    struct Peer {
        store: Option<Arc<Store>>,
        node: Option<Node>,
        replies: Replies,
    }

    fn store_blob(store: &Store, id: &str, kind: BlobKind, path: &str) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        match kind {
            BlobKind::Original => store.put_original(id, &mut &bytes[..]).map(|_| ()),
            BlobKind::Thumb => store.put_preview(id, &bytes),
        }
        .map_err(|e| e.to_string())
    }

    impl Peer {
        fn open(&mut self, c: &Value) -> Result<Value, String> {
            let s = |k: &str| c[k].as_str().map(str::to_string).ok_or_else(|| format!("open: {k}"));
            let (dir, app) = (PathBuf::from(s("dir")?), PathBuf::from(s("app")?));
            let mut opts = Options::default();
            if let Some(n) = c["tomb_cap"].as_u64() {
                opts.tomb_cap = n as usize;
            }
            std::fs::create_dir_all(&app).map_err(|e| e.to_string())?;
            let store = if dir.join("journal").exists() || std::fs::read_dir(&dir).map(|mut d| d.next().is_some()).unwrap_or(false) {
                Store::open(&dir, &app, opts).map_err(|e| format!("open: {e}"))?
            } else {
                let bundle: KeyBundle = serde_json::from_value(c["bundle"].clone()).map_err(|e| format!("bundle: {e}"))?;
                Store::create(&dir, &app, &s("lib")?, &bundle, opts).map_err(|e| format!("create: {e}"))?
            };
            let store = Arc::new(store);
            let dk = unhex32(&s("dk")?)?;
            let mut nc = NodeConfig::new(&s("relay")?, RoomSecrets::from_dk(&dk));
            nc.stun = None;
            nc.direct = c["direct"].as_bool().unwrap_or(true);
            nc.instance = Some(c["instance"].as_str().map(str::to_string).unwrap_or_else(|| format!("syncpeer-{}", store.lib_id())));
            if c["fast"].as_bool().unwrap_or(true) {
                let ms = Duration::from_millis;
                nc.timeouts = Some(Timeouts { leave_grace: ms(1000), direct_retry: ms(1000), direct_retry_max: ms(4000), ice: ms(5000), reconnect_max: ms(2000), ..Default::default() });
            }
            let role = match c["role"].as_str().unwrap_or("archive") {
                "cache" => Role::Cache,
                _ => Role::Archive,
            };
            nc.sync = Config { role, tunnel_original_limit: c["limit"].as_u64().unwrap_or(20 * 1024 * 1024), ..Config::default() };
            nc.state_path = Some(app.join("sync-state.json"));
            // This test peer opens no records, so it cannot check files with
            // their keys. `verify: "trust"` (default) counts every copy as
            // checked, like a desktop whose checks pass; `"none"` behaves like
            // a device that cannot check (acknowledgments stay unverified).
            // The acknowledgment names the file key of the item's merged record
            // (blob_have.fk, A11): this peer has the library key and opens the
            // record for that (not the file).
            if c["verify"].as_str().unwrap_or("trust") == "trust" {
                let st = store.clone();
                nc.verify = Some(Arc::new(move |id: &str, _: BlobKind, _: gleanash_sync::native::BlobSrc| match item_fk(&st, &dk, id) {
                    Some(fk) => (gleanash_sync::Verdict::Good, gleanash_store::core::file_key_id(&fk)),
                    None => (gleanash_sync::Verdict::Unknown, String::new()),
                }));
            }
            if c["records_only"].as_bool().unwrap_or(false) {
                // Items here have no files (benches with record-only libraries):
                // nothing to back-fill.
                nc.has_kind = Some(Arc::new(|_: &str, _: BlobKind| false));
            }
            nc.notify = Some(Arc::new(|n: &Note| {
                if !matches!(n, Note::Status) {
                    out(json!({"ev": "note", "note": n}));
                }
            }));
            if c["fetcher"].as_bool().unwrap_or(false) {
                // The fake fetcher: the test fetches (seals the file and the
                // filled-in record with the web app's crypto) and replies.
                let replies = self.replies.clone();
                let st = store.clone();
                let next = Arc::new(std::sync::atomic::AtomicU64::new(1));
                nc.fetcher = Some(Arc::new(move |url: &str, id: &str| {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let (tx, rx) = channel();
                    replies.lock().unwrap().insert(n, tx);
                    out(json!({"ev": "fetch", "n": n, "url": url, "id": id}));
                    let r = rx.recv_timeout(Duration::from_secs(120)).map_err(|_| "no reply from the test".to_string())?;
                    if let Some(e) = r["error"].as_str() {
                        return Err(e.to_string());
                    }
                    for b in r["blobs"].as_array().cloned().unwrap_or_default() {
                        store_blob(&st, id, kind_of(&b["kind"])?, b["path"].as_str().unwrap_or(""))?;
                    }
                    let ops: Vec<Op> = serde_json::from_value(r["ops"].clone()).map_err(|e| format!("ops: {e}"))?;
                    if !ops.is_empty() {
                        st.commit(&ops).map_err(|e| e.to_string())?;
                    }
                    Ok(())
                }));
            }
            let node = Node::start(store.clone(), nc)?;
            let device = store.device();
            self.store = Some(store);
            self.node = Some(node);
            Ok(json!({"ev": "opened", "device": device}))
        }

        fn store(&self) -> Result<&Arc<Store>, String> {
            self.store.as_ref().ok_or_else(|| "not open".to_string())
        }

        fn command(&mut self, c: &Value) -> Result<Value, String> {
            match c["cmd"].as_str().unwrap_or("") {
                "open" => self.open(c),
                "commit" => {
                    let ops: Vec<Op> = serde_json::from_value(c["ops"].clone()).map_err(|e| format!("ops: {e}"))?;
                    let st = self.store()?;
                    st.commit(&ops).map_err(|e| e.to_string())?;
                    let (device, counter) = st.with(|r| (r.device().to_string(), r.counter()));
                    Ok(json!({"ev": "committed", "device": device, "counter": counter}))
                }
                "blob" => {
                    let st = self.store()?;
                    store_blob(st, c["id"].as_str().unwrap_or(""), kind_of(&c["kind"])?, c["path"].as_str().unwrap_or(""))?;
                    Ok(json!({"ev": "stored"}))
                }
                "has_blob" => {
                    let st = self.store()?;
                    let (id, kind) = (c["id"].as_str().unwrap_or(""), kind_of(&c["kind"])?);
                    Ok(json!({"ev": "has_blob", "has": st.has_blob(id, kind)}))
                }
                "read" => {
                    let st = self.store()?;
                    let (id, kind) = (c["id"].as_str().unwrap_or(""), kind_of(&c["kind"])?);
                    match st.blob_len(id, kind) {
                        Some(n) => {
                            let b = st.read_blob(id, kind, 0, n as usize).map_err(|e| e.to_string())?;
                            std::fs::write(c["path"].as_str().unwrap_or(""), &b).map_err(|e| e.to_string())?;
                            Ok(json!({"ev": "read", "len": b.len()}))
                        }
                        None => Ok(json!({"ev": "read", "len": null})),
                    }
                }
                "status" => {
                    let st = self.store()?;
                    let node = self.node.as_ref().ok_or("not running")?;
                    let status = node.status();
                    let k = node.counters();
                    let pending = node.query(|m, _| m.pending_wants()).unwrap_or(0);
                    let (v, digest, device, counter, items) = st.with(|r| (r.vector().clone(), r.digest(), r.device().to_string(), r.counter(), r.records().filter(|x| x.kind == ITEM && x.is_live()).map(|x| x.id.clone()).collect::<Vec<_>>()));
                    let originals = items.iter().filter(|id| st.has_blob(id, BlobKind::Original)).count();
                    let thumbs = items.iter().filter(|id| st.has_blob(id, BlobKind::Thumb)).count();
                    Ok(json!({"ev": "status", "status": status, "v": v, "digest": digest, "device": device, "counter": counter, "items": items.len(), "originals": originals, "thumbs": thumbs, "pending": pending,
                        "counters": {"msgs_out": k.msgs_out, "msgs_in": k.msgs_in, "blob_bytes_out": k.blob_bytes_out, "blob_bytes_in": k.blob_bytes_in, "tunnel_original_bytes_out": k.tunnel_original_bytes_out, "refused": k.refused, "reconnects": k.reconnects}}))
                }
                "snapshot" => {
                    let st = self.store()?;
                    Ok(json!({"ev": "snapshot", "snapshot": st.with(|r| r.snapshot())}))
                }
                "want" => {
                    let node = self.node.as_ref().ok_or("not running")?;
                    let id = c["id"].as_str().unwrap_or("").to_string();
                    match kind_of(&c["kind"])? {
                        BlobKind::Original => node.want_original(&id),
                        BlobKind::Thumb => node.want_previews(vec![id]),
                    }
                    Ok(json!({"ev": "ok"}))
                }
                "set_direct" => {
                    self.node.as_ref().ok_or("not running")?.set_direct(c["on"].as_bool().unwrap_or(true));
                    Ok(json!({"ev": "ok"}))
                }
                "fetch_reply" => {
                    let n = c["n"].as_u64().unwrap_or(0);
                    let tx = self.replies.lock().unwrap().remove(&n).ok_or_else(|| format!("no fetch {n} waiting"))?;
                    let _ = tx.send(c.clone());
                    Ok(json!({"ev": "ok"}))
                }
                "stop" => {
                    if let Some(n) = self.node.take() {
                        n.stop();
                    }
                    if let Some(s) = self.store.take() {
                        if let Ok(s) = Arc::try_unwrap(s) {
                            let _ = s.close();
                        }
                    }
                    Ok(json!({"ev": "stopped"}))
                }
                other => Err(format!("unknown command {other}")),
            }
        }
    }

    pub fn main() {
        let mut p = Peer { store: None, node: None, replies: Arc::new(Mutex::new(HashMap::new())) };
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let c: Value = match serde_json::from_str(&line) {
                Ok(c) => c,
                Err(e) => {
                    out(json!({"ev": "error", "error": format!("bad command: {e}")}));
                    continue;
                }
            };
            let stop = c["cmd"] == "stop";
            match p.command(&c) {
                Ok(mut v) => {
                    if let Some(tag) = c.get("tag") {
                        v["tag"] = tag.clone();
                    }
                    out(v)
                }
                Err(e) => out(json!({"ev": "error", "error": e, "tag": c.get("tag")})),
            }
            if stop {
                return;
            }
        }
        // stdin closed: stop cleanly.
        let _ = p.command(&json!({"cmd": "stop"}));
    }
}
