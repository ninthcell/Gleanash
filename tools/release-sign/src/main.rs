//! `release-sign`: the owner's update tool (docs/DESKTOP_UPDATE.md §5-1).
//!
//! ```text
//! release-sign keygen   --name K1 --out <key file> [--role primary|reserve] [--password-env VAR]
//! release-sign manifest --exe <exe> --seq N --version X --url <https url> --out stable.json.unsigned
//!                       [--rollout N] [--notes <md>] [--revoke K1]... [--min-seq N]
//!                       [--channel stable] [--platform windows-x86_64] [--issued <UTC time>]
//! release-sign sign     --key <key file> <stable.json.unsigned | stable.json>
//!                       [--out <file>] [--exe <exe>] [--password-env VAR]
//! release-sign verify   <stable.json> [--exe <exe>] [--keys <update-keys.json>]
//! ```
//!
//! The password is read from stdin (not shown on a Windows console);
//! `--password-env` takes it from an environment variable, for tests.

mod keyfile;

use gleanash_update::manifest::signing_input;
use gleanash_update::timeutil::{format_utc, parse_utc};
use gleanash_update::trust::{KeyEntry, TrustFile};
use gleanash_update::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

type Res<T> = Result<T, String>;

const USAGE: &str = "usage:
  release-sign keygen   --name K1 --out <key file> [--role primary|reserve] [--password-env VAR]
  release-sign manifest --exe <exe> --seq N --version X --url <https url> --out <file.unsigned>
                        [--rollout N] [--notes <md>] [--revoke K1]... [--min-seq N]
                        [--channel stable] [--platform windows-x86_64] [--issued YYYY-MM-DDTHH:MM:SSZ]
  release-sign sign     --key <key file> <file.unsigned | stable.json> [--out <file>] [--exe <exe>] [--password-env VAR]
  release-sign verify   <stable.json> [--exe <exe>] [--keys <update-keys.json>]";

struct Args {
    flags: HashMap<String, Vec<String>>,
    pos: Vec<String>,
}

impl Args {
    fn parse(raw: &[String], known: &[&str]) -> Res<Args> {
        let (mut flags, mut pos) = (HashMap::new(), Vec::new());
        let mut it = raw.iter();
        while let Some(a) = it.next() {
            let Some(name) = a.strip_prefix("--") else {
                pos.push(a.clone());
                continue;
            };
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (name, None),
            };
            if !known.contains(&name) {
                return Err(format!("unknown option --{name}\n{USAGE}"));
            }
            let value = match inline {
                Some(v) => v,
                None => it.next().cloned().ok_or(format!("--{name} needs a value"))?,
            };
            flags.entry(name.to_string()).or_insert_with(Vec::new).push(value);
        }
        Ok(Args { flags, pos })
    }

    fn opt(&self, name: &str) -> Res<Option<&str>> {
        match self.flags.get(name) {
            None => Ok(None),
            Some(v) if v.len() == 1 => Ok(Some(&v[0])),
            Some(_) => Err(format!("--{name} given twice")),
        }
    }

    fn req(&self, name: &str) -> Res<&str> {
        self.opt(name)?.ok_or(format!("--{name} is required\n{USAGE}"))
    }

    fn num<T: std::str::FromStr>(&self, name: &str) -> Res<Option<T>> {
        self.opt(name)?.map(|s| s.parse().map_err(|_| format!("--{name} {s:?} is not a whole number"))).transpose()
    }

    fn all(&self, name: &str) -> Vec<String> {
        self.flags.get(name).cloned().unwrap_or_default()
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&raw) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("release-sign: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn run(raw: &[String]) -> Res<()> {
    let Some((cmd, rest)) = raw.split_first() else { return Err(USAGE.to_string()) };
    match cmd.as_str() {
        "keygen" => keygen(&Args::parse(rest, &["name", "out", "role", "password-env"])?),
        "manifest" => make_manifest(&Args::parse(rest, &["exe", "seq", "version", "url", "out", "rollout", "notes", "revoke", "min-seq", "channel", "platform", "issued"])?),
        "sign" => sign_cmd(&Args::parse(rest, &["key", "out", "exe", "password-env"])?),
        "verify" => verify_cmd(&Args::parse(rest, &["exe", "keys"])?),
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {other:?}\n{USAGE}")),
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn read_file(p: &Path) -> Res<Vec<u8>> {
    std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()))
}

/// Write through a temporary file next to the target, so a failed write never
/// leaves half a manifest where a good one was.
fn write_file(p: &Path, bytes: &[u8]) -> Res<()> {
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let r = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, p));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map_err(|e| format!("cannot write {}: {e}", p.display()))
}

// ------------------------------------------------------------------ keygen

fn keygen(a: &Args) -> Res<()> {
    let name = a.req("name")?;
    let out = Path::new(a.req("out")?);
    keyfile::check_name(name)?;
    let role = match a.opt("role")? {
        None => None,
        // Left out of the entry for a primary key: that is what "no role" means.
        Some("primary") => None,
        Some("reserve") => Some("reserve"),
        Some(other) => return Err(format!("--role {other:?}: use primary or reserve")),
    };
    let password = keyfile::new_password(a.opt("password-env")?)?;
    let (sk, entry) = keyfile::generate(name, role)?;
    let file = keyfile::seal(&sk, name, &password, &entry.public)?;
    // Never overwrite an existing key file: that would destroy a key for good.
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(out).map_err(|e| format!("cannot create {}: {e} (an existing key file is never overwritten)", out.display()))?;
    f.write_all(file.as_bytes()).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    drop(f);
    // The file must open again with the password, and sign.
    let (back_name, back) = keyfile::open(&String::from_utf8_lossy(&read_file(out)?), &password)?;
    let probe = sign(&back, b"keygen self-test", &[7; 32]);
    if back_name != name || !back.public_key().verify(&signing_input(b"keygen self-test"), b"", &probe) {
        return Err("the new key file did not pass its self-test; delete it and run keygen again".into());
    }
    eprintln!("Key {name} written to {}.", out.display());
    eprintln!("  Keep two copies of the file on offline media, and remember the password: without both, this key is lost.");
    if role.is_some() {
        eprintln!("  This is a reserve key: no manifest can revoke it, so keep it for recovering from a leaked primary key (docs/DESKTOP_UPDATE.md §1-2).");
    }
    eprintln!("  Add this entry to \"keys\" in packaging/update-keys.json (the public key is not secret):");
    println!("{}", serde_json::to_string_pretty(&entry).expect("entry serializes"));
    Ok(())
}

// ---------------------------------------------------------------- manifest

fn sha256_of(path: &Path) -> Res<(String, u64)> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let (mut h, mut size, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 20]);
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        size += n as u64;
    }
    Ok((gleanash_pqc::hex(&h.finalize()), size))
}

/// Release notes from a Markdown file: sections under `## ko`, `## en`, `## ja`, `## zh`
/// (any short language code); text before the first such heading, or all of a file
/// without one, is stored as `default`.
fn parse_notes(text: &str) -> std::collections::BTreeMap<String, String> {
    let is_lang = |l: &str| {
        let t = l.trim();
        t.strip_prefix("## ").is_some_and(|c| {
            let c = c.trim();
            (2..=8).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        })
    };
    let mut out = std::collections::BTreeMap::new();
    let mut cur = "default".to_string();
    let mut buf = String::new();
    let flush = |cur: &str, buf: &mut String, out: &mut std::collections::BTreeMap<String, String>| {
        let t = buf.trim();
        if !t.is_empty() {
            out.insert(cur.to_string(), t.to_string());
        }
        buf.clear();
    };
    for line in text.lines() {
        if is_lang(line) {
            flush(&cur, &mut buf, &mut out);
            cur = line.trim().trim_start_matches('#').trim().to_string();
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    flush(&cur, &mut buf, &mut out);
    out
}

fn make_manifest(a: &Args) -> Res<()> {
    let exe = Path::new(a.req("exe")?);
    let out = Path::new(a.req("out")?);
    let (sha256, size) = sha256_of(exe)?;
    let issued = match a.opt("issued")? {
        Some(s) => parse_utc(s).map(|_| s.to_string()).ok_or("--issued must look like 2026-12-20T09:00:00Z")?,
        None => format_utc(now_unix()),
    };
    let notes = match a.opt("notes")? {
        Some(p) => parse_notes(&String::from_utf8(read_file(Path::new(p))?).map_err(|_| format!("{p} is not UTF-8"))?),
        None => Default::default(),
    };
    let m = Manifest {
        format: FORMAT,
        channel: a.opt("channel")?.unwrap_or("stable").to_string(),
        platform: a.opt("platform")?.unwrap_or("windows-x86_64").to_string(),
        seq: a.num("seq")?.ok_or(format!("--seq is required\n{USAGE}"))?,
        version: a.req("version")?.to_string(),
        issued,
        url: a.req("url")?.to_string(),
        size,
        sha256,
        rollout: a.num("rollout")?.unwrap_or(100),
        min_seq: a.num("min-seq")?,
        revoke: a.all("revoke"),
        notes,
    };
    m.validate().map_err(|f| format!("the manifest is not valid: {f}"))?;
    if url_host(&m.url).is_none() {
        return Err(format!("--url {:?} must be an https URL on a plain host name (no port, no user info)", m.url));
    }
    write_file(out, &SignedFile::unsigned(&m.to_payload()).to_json())?;
    eprintln!("Wrote {} ({} v{} seq {}, {} bytes, sha256 {}, rollout {}).", out.display(), m.platform, m.version, m.seq, m.size, m.sha256, m.rollout);
    Ok(())
}

// -------------------------------------------------------------------- sign

/// The exe next to a manifest, when there is exactly one.
fn exe_beside(file: &Path) -> Option<PathBuf> {
    let dir = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"))).collect();
    (found.len() == 1).then(|| found.remove(0))
}

fn check_exe(path: &Path, m: &Manifest) -> Res<()> {
    let (sha, size) = sha256_of(path)?;
    if size != m.size {
        return Err(format!("{} is {size} bytes, the manifest says {}", path.display(), m.size));
    }
    if sha != m.sha256 {
        return Err(format!("{} has sha256 {sha}, the manifest says {}", path.display(), m.sha256));
    }
    eprintln!("  exe {}: size and sha256 match", path.display());
    Ok(())
}

fn describe(m: &Manifest) -> String {
    let first = format!("  {} / {} / {}  seq {}  version {}  issued {}", m.channel, m.platform, m.url, m.seq, m.version, m.issued);
    let second = format!("  size {}  sha256 {}  rollout {}%{}{}", m.size, m.sha256, m.rollout, m.min_seq.map(|n| format!("  min_seq {n}")).unwrap_or_default(), if m.revoke.is_empty() { String::new() } else { format!("  REVOKES {}", m.revoke.join(", ")) });
    format!("{first}
{second}")
}

/// A trust of exactly the given keys, and the manifest's own host.
fn trust_of(entries: Vec<KeyEntry>, m: &Manifest) -> Res<Trust> {
    let host = url_host(&m.url).ok_or("the manifest's url is not an https URL on a plain host name")?;
    Trust::parse(&serde_json::to_string(&TrustFile { format: 1, keys: entries, hosts: vec![host] }).expect("serializes")).map_err(|e| e.to_string())
}

fn sign_cmd(a: &Args) -> Res<()> {
    let key_path = Path::new(a.req("key")?);
    let [input] = &a.pos[..] else { return Err(format!("sign takes one manifest file\n{USAGE}")) };
    let input = Path::new(input);
    let out: PathBuf = match a.opt("out")? {
        Some(o) => PathBuf::from(o),
        None => match input.to_str().and_then(|s| s.strip_suffix(".unsigned")) {
            Some(s) => PathBuf::from(s),
            // Adding a second signature to a signed file: in place.
            None => input.to_path_buf(),
        },
    };

    let bytes = read_file(input)?;
    let mut file = SignedFile::parse(&bytes).map_err(|e| format!("{} is not a manifest file ({e})", input.display()))?;
    let payload = file.payload_bytes().map_err(|e| format!("{}: {e}", input.display()))?;
    let m: Manifest = serde_json::from_slice(&payload).map_err(|e| format!("the payload is not a manifest: {e}"))?;
    if m.format != FORMAT {
        return Err(format!("manifest format {} is not {FORMAT}", m.format));
    }
    m.validate().map_err(|f| format!("the manifest is not valid: {f}"))?;

    let password = keyfile::existing_password(a.opt("password-env")?)?;
    let (name, sk) = keyfile::open(&String::from_utf8_lossy(&read_file(key_path)?), &password)?;
    if m.revoke.iter().any(|r| *r == name) {
        return Err(format!("the manifest revokes {name}: a key cannot sign its own revocation"));
    }
    eprintln!("Signing as {name}:");
    eprintln!("{}", describe(&m));

    let sig = sign(&sk, &payload, &gleanash_ident::random::<32>());
    file.set_sig(&name, &sig);

    // Check what we are about to write, from the file's own bytes, as the app would.
    let public = KeyEntry { name: name.clone(), public: base64_of(&sk.public_key().to_bytes()), role: None };
    let trust = trust_of(vec![public], &m)?;
    let out_bytes = file.to_json();
    let ctx = Context { platform: &m.platform, channel: &m.channel, own_seq: 0 };
    let signed = verify(&out_bytes, &trust, &State::new(), &ctx).map_err(|e| format!("the new signature does not verify ({e}); nothing written"))?;
    eprintln!("  signature of {name} verifies against its public key ({} bytes)", sig.len());
    match a.opt("exe")?.map(PathBuf::from).or_else(|| exe_beside(input)) {
        Some(p) => check_exe(&p, &signed)?,
        None => eprintln!("  WARNING: no exe given and none (or several) beside the manifest: its hash was NOT re-checked. Pass --exe."),
    }
    write_file(&out, &out_bytes)?;
    let names: Vec<&str> = file.sigs.iter().map(|s| s.key.as_str()).collect();
    eprintln!("Wrote {} (signed by {}).", out.display(), names.join(", "));
    Ok(())
}

fn base64_of(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(b)
}

// ------------------------------------------------------------------ verify

fn verify_cmd(a: &Args) -> Res<()> {
    let [input] = &a.pos[..] else { return Err(format!("verify takes one manifest file\n{USAGE}")) };
    let input = Path::new(input);
    let bytes = read_file(input)?;
    let sf = SignedFile::parse(&bytes).map_err(|e| format!("{} is not a manifest file ({e})", input.display()))?;
    // Platform and channel are read from the not yet trusted payload only to say which to check against.
    let peek: Option<Manifest> = sf.payload_bytes().ok().and_then(|p| serde_json::from_slice(&p).ok());
    let (platform, channel, url) = peek.map(|p| (p.platform, p.channel, p.url)).unwrap_or_default();

    let mut trust = match a.opt("keys")? {
        Some(p) => Trust::parse(&String::from_utf8_lossy(&read_file(Path::new(p))?)).map_err(|e| format!("{p}: {e}"))?,
        None => embedded_trust().map_err(|e| e.to_string())?,
    };
    if trust.keys.is_empty() {
        return Err("no update keys: packaging/update-keys.json has none yet; pass --keys <file>".into());
    }
    if trust.hosts.is_empty() {
        if let Some(h) = url_host(&url) {
            eprintln!("note: the key list names no hosts; checking against the manifest's own ({h})");
            trust.hosts.push(h);
        }
    }
    let ctx = Context { platform: &platform, channel: &channel, own_seq: 0 };
    let m = verify(&bytes, &trust, &State::new(), &ctx).map_err(|e| format!("REJECTED: {e}"))?;
    let s = verify_signed(&bytes, &trust, &State::new(), &ctx).map_err(|e| format!("REJECTED: {e}"))?;
    println!("OK: valid signature of {} (of the trusted keys {})", s.signers.join(", "), trust.keys.iter().map(|k| k.name.as_str()).collect::<Vec<_>>().join(", "));
    println!("{}", describe(&m));
    if is_frozen(&m, now_unix()) {
        println!("  note: issued more than {FREEZE_DAYS} days ago: apps would show \"update info is old\"; sign again");
    }
    if let Some(p) = a.opt("exe")? {
        check_exe(Path::new(p), &m)?;
    }
    Ok(())
}
