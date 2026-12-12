//! The store in a real process, killed without warning (like the server's
//! `tests/crash.rs`). The test binary runs itself as the child: it opens the
//! library with the background writer (fsync every 50 ms, frequent snapshots so
//! kills also land in compactions), writes blobs and commits in a burst and
//! reports each confirmed commit; the parent kills it at once. After every
//! restart: every confirmed commit and its blobs are there, the folder
//! continues under a new device id (VERIFY_FINDINGS A9: only a clean close
//! keeps the id, Identity.lean `cleanRule`), and the killed id's entry in the
//! vector is not below what the child reported as durable (and so possibly
//! shown to peers). Each kill costs one vector entry.

use gleanash_store::core::{Op, VClock};
use gleanash_store::{BlobKind, KeyBundle, Options, Store, ITEM};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const CHILD: &str = "GLEANASH_STORE_KILL_CHILD";

fn blob(round: u64, k: u64) -> Vec<u8> {
    (0..3000 + k * 7).map(|i| (i * 31 + round * 7 + k) as u8).collect()
}

fn child(dir: PathBuf, app: PathBuf, round: u64) {
    let opts = Options { snapshot_min: 4000, fsync_every: std::time::Duration::from_millis(50), ..Options::default() };
    let s = Store::open(&dir, &app, opts).unwrap();
    let dev = s.device();
    for k in 0.. {
        let id = format!("r{round:02}k{k:03}");
        let b = blob(round, k);
        s.put_original(&id, &mut &b[..]).unwrap();
        s.put_preview(&id, &b[..100]).unwrap();
        s.commit(&[Op::Put { id: id.clone(), kind: ITEM.into(), v: format!("c2VhbGVk{round}{k}"), k: None }]).unwrap();
        if k % 5 == 0 {
            s.flush_now().unwrap();
        }
        let durable = s.with(|r| r.durable());
        println!("@@ {id} {dev} {} {durable}", s.with(|r| r.counter()));
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

#[test]
fn killed_after_confirmed_commits() {
    if let Ok(dir) = std::env::var(CHILD) {
        let app = std::env::var(format!("{CHILD}_APP")).unwrap();
        let round = std::env::var(format!("{CHILD}_ROUND")).unwrap().parse().unwrap();
        child(dir.into(), app.into(), round);
        return;
    }
    let base = std::env::temp_dir().join(format!("gleanash-store-kill-{}", std::process::id()));
    let (dir, app) = (base.join("lib"), base.join("app"));
    let keys = KeyBundle { salt: "cw==".into(), iter: 1, wrapped_dk: "dw==".into(), ..Default::default() };
    let s = Store::create(&dir, &app, "lib1", &keys, Options::default()).unwrap();
    let mut dev = s.device();
    s.close().unwrap();
    let mut confirmed: Vec<(String, u64, u64)> = vec![];
    let mut rounds_with_snapshot = 0;
    for round in 0..12u64 {
        let mut c = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "killed_after_confirmed_commits", "--nocapture", "--test-threads=1"])
            .env(CHILD, &dir)
            .env(format!("{CHILD}_APP"), &app)
            .env(format!("{CHILD}_ROUND"), round.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let want = 1 + (round * 7) % 23; // kill after this many confirmed commits
        let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
        let mut got = 0;
        let mut floor = 0;
        while got < want {
            let Some(Ok(l)) = lines.next() else { panic!("round {round}: child ended early") };
            let Some(rest) = l.strip_prefix("@@ ") else { continue };
            let f: Vec<&str> = rest.split(' ').collect();
            assert_eq!(f[1], dev, "round {round}: the child runs under the same device id");
            confirmed.push((f[0].to_string(), round, f[0][4..].parse().unwrap()));
            floor = f[3].parse().unwrap();
            got += 1;
        }
        // Killed the moment the last commit returned: no chance to save anything.
        c.kill().unwrap();
        c.wait().unwrap();
        if std::fs::metadata(dir.join("library.json")).map_or(0, |m| m.len()) > 1000 {
            rounds_with_snapshot += 1;
        }
        let s = Store::open(&dir, &app, Options { background: false, ..Options::default() }).unwrap();
        assert_eq!(s.rotated_on_open(), Some(dev.as_str()), "round {round}: a killed process keeps no id");
        assert!(s.with(|r| r.vector().get(&dev)) >= floor, "round {round}: lost a durable (possibly shown) dot");
        assert_eq!(s.with(|r| r.vector().iter().count()), round as usize + 1, "round {round}: one vector entry per kill");
        dev = s.device();
        for (id, r, k) in &confirmed {
            assert!(s.with(|x| x.record(id).is_some_and(|x| x.is_live())), "round {round}: confirmed commit {id} lost");
            let b = blob(*r, *k);
            assert_eq!(s.read_blob(id, BlobKind::Original, 0, 1 << 20).unwrap(), b, "round {round}: original of {id}");
            assert_eq!(s.read_blob(id, BlobKind::Thumb, 0, 1 << 20).unwrap(), &b[..100], "round {round}: preview of {id}");
        }
        assert_eq!(s.with(|r| r.vector().get(&dev)), s.with(|r| r.counter()));
        assert_ne!(s.with(|r| r.vector().clone()), VClock::new());
        s.close().unwrap();
    }
    assert!(rounds_with_snapshot > 0, "compaction never happened during the bursts");
    let _ = std::fs::remove_dir_all(&base);
}
