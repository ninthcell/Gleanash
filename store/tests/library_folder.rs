//! K1 (verify/SyncModel/Keys.lean `open_same`, `open_rotates`,
//! `open_keeps_id`): the library folder and the password suffice.
//!
//! A library is written (records of every kind, a vault record and a version
//! sealed under it, a deletion, originals and previews, a password change,
//! a compaction so that both snapshot and journal hold data), closed, and
//! opened again: once with its own app data, once with an empty app-data
//! folder (another computer, or app data lost). Both give the same records,
//! vector, horizon, checksum, `keys.json` and blobs. App data decides only
//! the device id: kept with the marker, rotated without it. The store
//! writes nothing to app data but the device marker.

use gleanash_store::core::{Op, Replica};
use gleanash_store::{BlobKind, KeyBundle, Options, Store};
use std::path::{Path, PathBuf};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gleanash-k1-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn put(id: &str, kind: &str, v: &str, k: Option<&str>) -> Op {
    Op::Put { id: id.into(), kind: kind.into(), v: v.into(), k: k.map(Into::into) }
}

type Snap = (Vec<gleanash_store::core::Record>, String, String, String, String);

fn snap(s: &Store) -> Snap {
    s.with(|r: &Replica| {
        let mut recs: Vec<_> = r.records().cloned().collect();
        recs.sort_by(|a, b| a.id.cmp(&b.id));
        (recs, format!("{:?}", r.vector()), format!("{:?}", r.horizon()), r.digest(), r.lib_id().to_string())
    })
}

fn blobs(s: &Store, ids: &[&str]) -> Vec<(String, Option<Vec<u8>>, Option<Vec<u8>>)> {
    let read = |id: &str, k: BlobKind| s.blob_len(id, k).map(|n| s.read_blob(id, k, 0, n as usize).unwrap());
    ids.iter().map(|id| (id.to_string(), read(id, BlobKind::Original), read(id, BlobKind::Thumb))).collect()
}

fn files_under(d: &Path) -> Vec<String> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(d) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files_under(&p).into_iter().map(|f| format!("{}/{f}", e.file_name().to_string_lossy())));
            } else {
                out.push(e.file_name().to_string_lossy().to_string());
            }
        }
    }
    out
}

#[test]
fn folder_and_password_suffice() {
    let (dir, app, other) = (tmp("lib"), tmp("app"), tmp("empty-app"));
    let opts = || Options { background: false, ..Options::default() };
    let k0 = KeyBundle { e: 0, eid: String::new(), salt: "c2FsdA==".into(), iter: 600_000, wrapped_dk: "b2xk".into(), ..Default::default() };
    let k1 = KeyBundle { e: 0, eid: String::new(), salt: "bmV3".into(), iter: 600_000, wrapped_dk: "bmV3ZGs=".into(), ..Default::default() };
    let s = Store::create(&dir, &app, "lib1", &k0, opts()).unwrap();
    let dev = s.device();
    s.commit(&[put("library", "n", "DK|{name,keys}", None), put("fold1", "f", "DK|folder", None)]).unwrap();
    s.commit(&[put("vlt1", "v", "DK|vault", None), put("itemx", "i", "vlt1|item", Some("vlt1")), put("itemy", "i", "DK|item", None)]).unwrap();
    s.put_original("itemx", &mut &b"original bytes of x"[..]).unwrap();
    s.put_preview("itemx", b"preview of x").unwrap();
    s.put_preview("itemy", b"preview of y").unwrap();
    s.flush_now().unwrap();
    s.compact().unwrap(); // snapshot holds the above, the journal what follows
    s.commit(&[put("itemy", "i", "DK|item edited", None), Op::Delete { id: "fold1".into() }]).unwrap();
    // A password change: the record field and keys.json.
    s.commit(&[put("library", "n", "DK|{name,keys:new}", None)]).unwrap();
    s.replace_keys(&k1).unwrap();
    s.flush_now().unwrap();
    let before = snap(&s);
    let blobs_before = blobs(&s, &["itemx", "itemy"]);
    s.close().unwrap();

    // Its own app data: the same, same device id.
    let s = Store::open(&dir, &app, opts()).unwrap();
    assert_eq!(snap(&s), before, "reopened with app data");
    assert_eq!(s.keys().unwrap(), k1);
    assert_eq!(blobs(&s, &["itemx", "itemy"]), blobs_before);
    assert_eq!((s.device(), s.rotated_on_open()), (dev.clone(), None));
    s.close().unwrap();

    // No app data at all: the same replica, keys and blobs; a new device id.
    let s = Store::open(&dir, &other, opts()).unwrap();
    assert_eq!(snap(&s), before, "opened without app data");
    assert_eq!(s.keys().unwrap(), k1, "keys.json is in the folder");
    assert_eq!(blobs(&s, &["itemx", "itemy"]), blobs_before, "blobs are in the folder");
    assert_eq!(s.rotated_on_open(), Some(dev.as_str()));
    assert_ne!(s.device(), dev);
    // The library keeps working: the next write is under the new id.
    s.commit(&[put("itemz", "i", "DK|new", None)]).unwrap();
    let now = s.device();
    assert!(s.with(|r| r.record("itemz").unwrap().vers[0].dot.dev == now));
    s.close().unwrap();
    // The store put nothing into app data but the device marker.
    for f in files_under(&other).into_iter().chain(files_under(&app)) {
        assert!(f.starts_with("devices/"), "app data holds {f}");
    }
    for d in [dir, app, other] {
        let _ = std::fs::remove_dir_all(d);
    }
}
