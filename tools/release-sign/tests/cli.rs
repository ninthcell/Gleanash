//! The tool end to end, as the owner uses it: keygen, manifest, sign (K1 then K2), verify.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_release-sign");
const PW: &str = "correct horse battery staple";

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("release-sign-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn path(&self, f: &str) -> PathBuf {
        self.0.join(f)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[&str], password: &str) -> Output {
    Command::new(BIN).args(args).env("RS_TEST_PW", password).output().unwrap()
}

fn ok(args: &[&str]) -> Output {
    let o = run(args, PW);
    assert!(o.status.success(), "{args:?} failed: {}", String::from_utf8_lossy(&o.stderr));
    o
}

fn fails(args: &[&str], password: &str, needle: &str) {
    let o = run(args, password);
    assert!(!o.status.success(), "{args:?} should fail");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains(needle), "{args:?}: wanted {needle:?} in {err}");
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn keygen_manifest_sign_twice_and_verify() {
    let d = Dir::new("flow");
    let (k1, k2) = (d.path("k1.key"), d.path("k2.key"));
    // Keys: the public entry goes to stdout, the private key to an encrypted file.
    let mut entries = Vec::new();
    for (name, path) in [("K1", &k1), ("K2", &k2)] {
        let o = ok(&["keygen", "--name", name, "--out", s(path), "--password-env", "RS_TEST_PW"]);
        let e: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(e["name"], name);
        entries.push(e);
    }
    let text = std::fs::read_to_string(&k1).unwrap();
    assert!(!text.contains("seed") && text.contains("\"sealed\""));
    fails(&["keygen", "--name", "K1", "--out", s(&k1), "--password-env", "RS_TEST_PW"], PW, "never overwritten");
    fails(&["keygen", "--name", "K3", "--out", s(&d.path("k3.key")), "--password-env", "RS_TEST_PW"], "short", "at least 12");
    let keys = d.path("update-keys.json");
    std::fs::write(&keys, serde_json::json!({"format": 1, "keys": entries, "hosts": ["dl.example.com"]}).to_string()).unwrap();

    // A release exe and its manifest.
    let rel = d.path("release");
    std::fs::create_dir_all(&rel).unwrap();
    let exe = rel.join("gleanash-0.2.0-12.exe");
    std::fs::write(&exe, vec![0x4du8; 100_000]).unwrap();
    let notes = d.path("notes.md");
    std::fs::write(&notes, "## en\nFirst line.\n\n## ko\n첫 줄.\n").unwrap();
    let unsigned = rel.join("stable.json.unsigned");
    let make = |extra: &[&str]| {
        let mut a = vec!["manifest", "--exe", s(&exe), "--seq", "12", "--version", "0.2.0", "--url", "https://dl.example.com/windows/0.2.0-12/gleanash.exe", "--out", s(&unsigned), "--notes", s(&notes)];
        a.extend_from_slice(extra);
        run(&a, PW)
    };
    let o = make(&["--rollout", "10", "--issued", "2026-12-20T09:00:00Z"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    // Sign with K1 (output name from the input), then add K2 in place.
    let o = ok(&["sign", "--key", s(&k1), s(&unsigned), "--password-env", "RS_TEST_PW"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("exe") && String::from_utf8_lossy(&o.stderr).contains("match"));
    let stable = rel.join("stable.json");
    assert!(stable.exists());
    ok(&["verify", s(&stable), "--keys", s(&keys), "--exe", s(&exe)]);
    ok(&["sign", "--key", s(&k2), s(&stable), "--password-env", "RS_TEST_PW"]);
    let o = ok(&["verify", s(&stable), "--keys", s(&keys), "--exe", s(&exe)]);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(out.contains("K1, K2") && out.contains("rollout 10%"), "{out}");

    // The file has the documented shape: payload bytes in base64, two sigs.
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&stable).unwrap()).unwrap();
    assert_eq!(v["sigs"].as_array().unwrap().len(), 2);
    let payload = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(v["payload"].as_str().unwrap()).unwrap()
    };
    let m: serde_json::Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!((m["seq"].as_u64(), m["rollout"].as_u64(), m["size"].as_u64()), (Some(12), Some(10), Some(100_000)));
    assert_eq!(m["platform"], "windows-x86_64");
    assert_eq!(m["notes"]["en"], "First line.");
    assert_eq!(m["notes"]["ko"], "첫 줄.");

    // Failures: a different exe, a flipped byte in the manifest, the wrong password, a wrong key list.
    let other = d.path("other.exe");
    std::fs::write(&other, vec![0x4du8; 99_999]).unwrap();
    fails(&["verify", s(&stable), "--keys", s(&keys), "--exe", s(&other)], PW, "bytes");
    let mut bytes = std::fs::read(&stable).unwrap();
    let at = bytes.windows(9).position(|w| w == b"\"payload\"").unwrap() + 20;
    bytes[at] = if bytes[at] == b'A' { b'B' } else { b'A' };
    let bad = d.path("bad.json");
    std::fs::write(&bad, &bytes).unwrap();
    fails(&["verify", s(&bad), "--keys", s(&keys)], PW, "REJECTED");
    fails(&["sign", "--key", s(&k1), s(&unsigned), "--out", s(&d.path("x.json")), "--password-env", "RS_TEST_PW"], "wrong password!", "wrong password");
    assert!(!d.path("x.json").exists());
    let k3 = d.path("k3.key");
    let o = ok(&["keygen", "--name", "K3", "--out", s(&k3), "--password-env", "RS_TEST_PW"]);
    let e3: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let only3 = d.path("keys3.json");
    std::fs::write(&only3, serde_json::json!({"format": 1, "keys": [e3], "hosts": []}).to_string()).unwrap();
    fails(&["verify", s(&stable), "--keys", s(&only3)], PW, "bad_signature");
    fails(&["verify", s(&stable), "--keys", s(&d.path("missing.json"))], PW, "cannot read");

    // sign re-checks the exe: a changed exe stops it, and nothing is written.
    std::fs::write(&exe, vec![0x4eu8; 100_000]).unwrap();
    let before = std::fs::read(&stable).unwrap();
    fails(&["sign", "--key", s(&k1), s(&unsigned), "--password-env", "RS_TEST_PW"], PW, "sha256");
    assert_eq!(std::fs::read(&stable).unwrap(), before);

    // A key cannot sign its own revocation.
    std::fs::write(&exe, vec![0x4du8; 100_000]).unwrap();
    let o = make(&["--revoke", "K1"]);
    assert!(o.status.success());
    fails(&["sign", "--key", s(&k1), s(&unsigned), "--out", s(&d.path("y.json")), "--password-env", "RS_TEST_PW"], PW, "revokes K1");
    ok(&["sign", "--key", s(&k2), s(&unsigned), "--out", s(&d.path("y.json")), "--password-env", "RS_TEST_PW"]);
    ok(&["verify", s(&d.path("y.json")), "--keys", s(&keys)]);
}

#[test]
fn manifest_rejects_bad_input() {
    let d = Dir::new("bad");
    let exe = d.path("a.exe");
    std::fs::write(&exe, b"exe").unwrap();
    let out = d.path("o.unsigned");
    let base = |extra: &[&str]| {
        let mut a = vec!["manifest", "--exe", s(&exe), "--seq", "1", "--version", "1.0.0", "--out", s(&out)];
        a.extend_from_slice(extra);
        run(&a, PW)
    };
    let o = base(&["--url", "http://dl.example.com/a.exe"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("https"));
    let o = base(&["--url", "https://dl.example.com/a.exe", "--rollout", "101"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("rollout"));
    let o = base(&["--url", "https://dl.example.com/a.exe", "--bogus", "1"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("unknown option"));
    assert!(!out.exists());
    let o = base(&["--url", "https://dl.example.com/a.exe"]);
    assert!(o.status.success());
}

#[test]
fn keygen_role_goes_into_the_entry() {
    let d = Dir::new("role");
    let entry = |name: &str, extra: &[&str]| {
        let out = d.path(&format!("{name}.key"));
        let mut a = vec!["keygen", "--name", name, "--out", s(&out), "--password-env", "RS_TEST_PW"];
        a.extend_from_slice(extra);
        run(&a, PW)
    };
    let o = entry("K2", &["--role", "reserve"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let e: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!((e["name"].as_str(), e["role"].as_str()), (Some("K2"), Some("reserve")));
    assert!(String::from_utf8_lossy(&o.stderr).contains("reserve key"));
    // A primary key's entry carries no role (the default).
    let o = entry("K1", &["--role", "primary"]);
    assert!(o.status.success());
    let e: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(e.get("role").is_none(), "{e}");
    let o = entry("K3", &["--role", "spare"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("primary or reserve"));
    assert!(!d.path("K3.key").exists());
}
