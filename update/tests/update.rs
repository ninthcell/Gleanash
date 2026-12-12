//! The update crate's rules: what is accepted and what is refused, and why.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use gleanash_pqc::sign::{PrivateKey, PK_LEN, SIG_LEN};
use gleanash_update::manifest::{signing_input, MAX_FILE};
use gleanash_update::timeutil::{format_utc, parse_utc};
use gleanash_update::trust::{KeyEntry, TrustFile};
use gleanash_update::*;
use std::sync::OnceLock;

const NOW: u64 = 1_796_428_800; // 2026-12-05T00:00:00Z

/// Test-only keys: K1, K2, K3 are fixed, not secret.
fn keys() -> &'static [PrivateKey; 3] {
    static K: OnceLock<[PrivateKey; 3]> = OnceLock::new();
    K.get_or_init(|| [1u8, 2, 3].map(|n| PrivateKey::from_seed(&[n; 32])))
}

fn k(n: usize) -> &'static PrivateKey {
    &keys()[n - 1]
}

fn trust_json(names: &[(&str, usize)], hosts: &[&str]) -> String {
    let f = TrustFile {
        format: 1,
        keys: names.iter().map(|(n, i)| KeyEntry { name: n.to_string(), public: B64.encode(k(*i).public_key().to_bytes()), role: None }).collect(),
        hosts: hosts.iter().map(|h| h.to_string()).collect(),
    };
    serde_json::to_string(&f).unwrap()
}

fn trust() -> Trust {
    static T: OnceLock<Trust> = OnceLock::new();
    T.get_or_init(|| Trust::parse(&trust_json(&[("K1", 1), ("K2", 2)], &["dl.example.com"])).unwrap()).clone()
}

fn manifest(seq: u64) -> Manifest {
    Manifest {
        format: 1,
        channel: "stable".into(),
        platform: "windows-x86_64".into(),
        seq,
        version: "0.2.0".into(),
        issued: "2026-12-01T09:00:00Z".into(),
        url: "https://dl.example.com/windows/0.2.0-12/gleanash.exe".into(),
        size: 21_000_000,
        sha256: "ab".repeat(32),
        rollout: 100,
        min_seq: None,
        revoke: vec![],
        notes: Default::default(),
    }
}

/// The file for `payload`, signed as `(name, key)` pairs.
fn file_of(payload: &[u8], signers: &[(&str, usize)]) -> Vec<u8> {
    let mut f = SignedFile::unsigned(payload);
    for (name, i) in signers {
        f.set_sig(name, &sign(k(*i), payload, &[*i as u8; 32]));
    }
    f.to_json()
}

fn signed_by(m: &Manifest, signers: &[(&str, usize)]) -> Vec<u8> {
    file_of(&m.to_payload(), signers)
}

fn ctx(own_seq: u64) -> Context<'static> {
    Context { platform: "windows-x86_64", channel: "stable", own_seq }
}

fn check(file: &[u8], state: &State, own_seq: u64) -> Result<Manifest, Reject> {
    verify(file, &trust(), state, &ctx(own_seq))
}

#[test]
fn accepts_a_good_manifest_with_either_or_both_keys() {
    let m = manifest(12);
    for signers in [vec![("K1", 1)], vec![("K2", 2)], vec![("K1", 1), ("K2", 2)]] {
        let got = check(&signed_by(&m, &signers), &State::new(), 11).unwrap();
        assert_eq!(got, m);
    }
    // An unknown extra signature does not hurt a good one.
    assert!(check(&signed_by(&m, &[("K9", 3), ("K1", 1)]), &State::new(), 11).is_ok());
}

#[test]
fn refuses_wrong_or_missing_signatures() {
    let m = manifest(12);
    let st = State::new();
    // Signed by a key that is not trusted, under a trusted name.
    assert_eq!(check(&signed_by(&m, &[("K1", 3)]), &st, 11), Err(Reject::BadSignature));
    // Signed by an untrusted key under its own name; and no signature at all.
    assert_eq!(check(&signed_by(&m, &[("K3", 3)]), &st, 11), Err(Reject::BadSignature));
    assert_eq!(check(&signed_by(&m, &[]), &st, 11), Err(Reject::BadSignature));
    // K2's signature under K1's name.
    let payload = m.to_payload();
    let mut f = SignedFile::unsigned(&payload);
    f.set_sig("K1", &sign(k(2), &payload, &[0; 32]));
    assert_eq!(check(&f.to_json(), &st, 11), Err(Reject::BadSignature));
    // One flipped bit in the signature (start and end).
    for at in [10usize, SIG_LEN - 2] {
        let mut f = SignedFile::unsigned(&payload);
        let mut sig = sign(k(1), &payload, &[1; 32]);
        sig[at] ^= 1;
        f.set_sig("K1", &sig);
        assert_eq!(check(&f.to_json(), &st, 11), Err(Reject::BadSignature), "bit at {at}");
    }
    // Garbage in the signature field and a truncated signature.
    let mut f = SignedFile::unsigned(&payload);
    f.sigs.push(SigEntry { key: "K1".into(), sig: "!!not base64!!".into() });
    assert_eq!(check(&f.to_json(), &st, 11), Err(Reject::BadSignature));
    let mut f = SignedFile::unsigned(&payload);
    let sig = sign(k(1), &payload, &[1; 32]);
    f.set_sig("K1", &sig[..sig.len() - 1]);
    assert_eq!(check(&f.to_json(), &st, 11), Err(Reject::BadSignature));
}

#[test]
fn one_changed_payload_byte_is_refused_wherever_it_is() {
    let m = manifest(12);
    let payload = m.to_payload();
    let sig = sign(k(1), &payload, &[1; 32]);
    for at in [0, payload.len() / 2, payload.len() - 1] {
        let mut bad = payload.clone();
        bad[at] ^= 1;
        let mut f = SignedFile::unsigned(&bad);
        f.set_sig("K1", &sig);
        assert_eq!(check(&f.to_json(), &State::new(), 11), Err(Reject::BadSignature), "byte {at}");
    }
    // Same JSON content, different bytes (extra whitespace): the signature covers bytes, not meaning.
    let mut spaced = payload.clone();
    spaced.push(b' ');
    let mut f = SignedFile::unsigned(&spaced);
    f.set_sig("K1", &sig);
    assert_eq!(check(&f.to_json(), &State::new(), 11), Err(Reject::BadSignature));
}

#[test]
fn signatures_are_bound_to_the_update_domain() {
    let m = manifest(12);
    let payload = m.to_payload();
    // A signature over the bare payload, without the domain string.
    let bare = k(1).sign(&payload, b"", &[1; 32]).unwrap();
    let mut f = SignedFile::unsigned(&payload);
    f.set_sig("K1", &bare);
    assert_eq!(check(&f.to_json(), &State::new(), 11), Err(Reject::BadSignature));
    assert!(signing_input(&payload).starts_with(b"gleanash-update-v1\0"));
}

#[test]
fn the_payload_is_read_only_after_the_signature_checked() {
    let st = State::new();
    // Signed garbage: authentic but not a manifest.
    let f = file_of(b"not json at all", &[("K1", 1)]);
    assert_eq!(check(&f, &st, 0), Err(Reject::Malformed("manifest json")));
    // The same garbage unsigned is a signature failure, not a parse failure.
    let f = file_of(b"not json at all", &[]);
    assert_eq!(check(&f, &st, 0), Err(Reject::BadSignature));
}

#[test]
fn refuses_a_seq_that_is_not_newer() {
    let m = manifest(12);
    let f = signed_by(&m, &[("K1", 1)]);
    let mut st = State::new();
    assert!(check(&f, &st, 11).is_ok());
    assert_eq!(check(&f, &st, 12), Err(Reject::NotNewer), "same as the app's own seq");
    assert_eq!(check(&f, &st, 13), Err(Reject::NotNewer), "older than the app");
    st.accept_seq(12);
    assert_eq!(check(&f, &st, 11), Err(Reject::NotNewer), "same as the accepted seq");
    st.accept_seq(5);
    assert_eq!(st.max_seq, 12, "accept_seq never lowers");
    st.accept_seq(11);
    assert_eq!(check(&signed_by(&manifest(13), &[("K1", 1)]), &st, 11).map(|m| m.seq), Ok(13));
    // The own seq is still readable from a not-newer manifest: signed, so authentic.
    let s = verify_signed(&f, &trust(), &st, &ctx(12)).unwrap();
    assert_eq!(s.manifest.seq, 12);
}

#[test]
fn refuses_other_platform_or_channel() {
    let st = State::new();
    let mut m = manifest(12);
    m.platform = "macos-aarch64".into();
    assert_eq!(check(&signed_by(&m, &[("K1", 1)]), &st, 11), Err(Reject::WrongPlatform));
    let mut m = manifest(12);
    m.channel = "beta".into();
    assert_eq!(check(&signed_by(&m, &[("K1", 1)]), &st, 11), Err(Reject::WrongChannel));
}

#[test]
fn refuses_a_host_that_is_not_allowed() {
    let st = State::new();
    for url in [
        "https://evil.example.org/gleanash.exe",
        "http://dl.example.com/gleanash.exe",
        "https://dl.example.com.evil.org/gleanash.exe",
        "https://dl.example.com@evil.org/gleanash.exe",
        "https://dl.example.com:8443/gleanash.exe",
        "https://127.0.0.1/gleanash.exe",
    ] {
        let mut m = manifest(12);
        m.url = url.into();
        assert_eq!(check(&signed_by(&m, &[("K1", 1)]), &st, 11), Err(Reject::HostNotAllowed), "{url}");
    }
    let mut m = manifest(12);
    m.url = "https://DL.example.com/x.exe".into();
    assert!(check(&signed_by(&m, &[("K1", 1)]), &st, 11).is_ok(), "host match ignores case");
}

#[test]
fn an_empty_key_list_refuses_everything() {
    let none = Trust::parse(&trust_json(&[], &["dl.example.com"])).unwrap();
    let f = signed_by(&manifest(12), &[("K1", 1)]);
    assert_eq!(verify(&f, &none, &State::new(), &ctx(11)), Err(Reject::NoKeys));
    assert_eq!(verify_signed(&f, &none, &State::new(), &ctx(11)), Err(Reject::NoKeys));
    assert_eq!(verify(&f, &Trust::default(), &State::new(), &ctx(11)), Err(Reject::NoKeys));
    assert!(!none.configured());
    assert!(!Trust::parse(&trust_json(&[("K1", 1)], &[])).unwrap().configured());
    assert!(trust().configured());
}

#[test]
fn a_revoked_key_no_longer_counts() {
    let m = manifest(12);
    let mut st = State::new();
    st.revoked.insert("K1".into());
    assert_eq!(check(&signed_by(&m, &[("K1", 1)]), &st, 11), Err(Reject::KeyRevoked));
    assert!(check(&signed_by(&m, &[("K1", 1), ("K2", 2)]), &st, 11).is_ok(), "K2's signature still counts");
    assert!(check(&signed_by(&m, &[("K2", 2)]), &st, 11).is_ok());
    // A bad signature stays a bad signature, even when its key is revoked.
    assert_eq!(check(&signed_by(&m, &[("K1", 3)]), &st, 11), Err(Reject::BadSignature));
}

#[test]
fn k2_revokes_k1_and_k1_alone_is_refused_afterwards() {
    let mut st = State::new();
    // K1 is leaked. The owner ships seq 12 signed by K2, revoking K1.
    let mut m12 = manifest(12);
    m12.revoke = vec!["K1".into()];
    let f12 = signed_by(&m12, &[("K2", 2)]);
    let signed = verify_signed(&f12, &trust(), &st, &ctx(11)).unwrap();
    assert_eq!(signed.signers, vec!["K2".to_string()]);
    assert!(st.apply_revocations(&signed), "the set grew");
    assert!(!st.apply_revocations(&signed), "again: nothing new");
    assert!(st.revoked.contains("K1"));
    st.accept_seq(12);
    // The attacker, with K1, offers seq 13.
    assert_eq!(check(&signed_by(&manifest(13), &[("K1", 1)]), &st, 12), Err(Reject::KeyRevoked));
    // The owner's seq 13, signed by K2, is fine.
    assert!(check(&signed_by(&manifest(13), &[("K2", 2)]), &st, 12).is_ok());
    // The revocation survives the file round trip.
    let st2 = State::from_json(&st.to_json()).unwrap();
    assert_eq!(check(&signed_by(&manifest(13), &[("K1", 1)]), &st2, 12), Err(Reject::KeyRevoked));
}

#[test]
fn a_key_cannot_vouch_for_its_own_revocation() {
    let mut m = manifest(12);
    m.revoke = vec!["K1".into()];
    let st = State::new();
    assert_eq!(check(&signed_by(&m, &[("K1", 1)]), &st, 11), Err(Reject::KeyRevoked));
    let s = verify_signed(&signed_by(&m, &[("K1", 1), ("K2", 2)]), &trust(), &st, &ctx(11)).unwrap();
    assert_eq!(s.signers, vec!["K2".to_string()]);
    // Both revoked by one manifest signed by both: nobody is left to vouch.
    m.revoke = vec!["K1".into(), "K2".into()];
    assert_eq!(check(&signed_by(&m, &[("K1", 1), ("K2", 2)]), &st, 11), Err(Reject::KeyRevoked));
}

#[test]
fn malformed_files_are_refused() {
    let st = State::new();
    let t = trust();
    let c = ctx(0);
    for (bytes, name) in [(&b""[..], "empty"), (b"{", "truncated"), (b"[]", "array"), (b"{\"sigs\":[]}", "no payload"), (b"\xff\xfe", "binary")] {
        assert!(matches!(verify(bytes, &t, &st, &c), Err(Reject::Malformed(_))), "{name}");
    }
    let f = br#"{"payload":"@@@@","sigs":[]}"#;
    assert_eq!(verify(f, &t, &st, &c), Err(Reject::Malformed("payload base64")));
    let big = vec![b' '; MAX_FILE + 1];
    assert_eq!(verify(&big, &t, &st, &c), Err(Reject::Malformed("size")));
    let mut too_many = SignedFile::unsigned(b"x");
    for _ in 0..9 {
        too_many.sigs.push(SigEntry { key: "K1".into(), sig: String::new() });
    }
    assert_eq!(verify(&too_many.to_json(), &t, &st, &c), Err(Reject::Malformed("too many signatures")));
}

#[test]
fn signed_but_invalid_manifests_are_refused() {
    let st = State::new();
    let mut m = manifest(12);
    m.format = 2;
    assert_eq!(check(&signed_by(&m, &[("K1", 1)]), &st, 11), Err(Reject::UnsupportedFormat(2)));
    let cases: Vec<(&str, Box<dyn Fn(&mut Manifest)>)> = vec![
        ("sha256", Box::new(|m| m.sha256 = "AB".repeat(32))),
        ("sha256", Box::new(|m| m.sha256 = "ab".repeat(31))),
        ("rollout", Box::new(|m| m.rollout = 101)),
        ("issued", Box::new(|m| m.issued = "yesterday".into())),
        ("size", Box::new(|m| m.size = 0)),
        ("seq", Box::new(|m| m.seq = 0)),
        ("version", Box::new(|m| m.version = String::new())),
        ("min_seq", Box::new(|m| m.min_seq = Some(99))),
        ("revoke", Box::new(|m| m.revoke = vec!["K 1".into()])),
        ("platform", Box::new(|m| m.platform = String::new())),
    ];
    for (why, edit) in cases {
        let mut m = manifest(12);
        edit(&mut m);
        assert_eq!(check(&signed_by(&m, &[("K1", 1)]), &st, 0), Err(Reject::Malformed(why)), "{why}");
    }
}

#[test]
fn freeze_boundary_is_180_days() {
    let issued = parse_utc("2026-06-08T12:00:00Z").unwrap();
    let mut m = manifest(12);
    m.issued = format_utc(issued);
    let d = 86_400;
    assert!(!is_frozen(&m, issued));
    assert!(!is_frozen(&m, issued + 179 * d));
    assert!(!is_frozen(&m, issued + 180 * d), "exactly 180 days is not frozen");
    assert!(is_frozen(&m, issued + 180 * d + 1));
    assert!(is_frozen(&m, issued + 400 * d));
    assert!(!is_frozen(&m, issued - 5 * d), "an issued time in the future is not frozen");
    assert_eq!(FREEZE_DAYS, 180);
    assert!(!is_frozen(&manifest(12), NOW));
}

#[test]
fn rollout_boundaries() {
    let r = [7u8; 16];
    for seq in 1..200 {
        assert!(!rollout_allows(&r, seq, 0), "0 lets nobody in");
        assert!(rollout_allows(&r, seq, 100), "100 lets everybody in");
        let b = rollout_bucket(&r, seq);
        assert!(b < 100);
        assert!(!rollout_allows(&r, seq, b), "bucket < rollout is strict");
        assert!(rollout_allows(&r, seq, b + 1));
    }
    // Deterministic, and different seqs reshuffle the profiles.
    assert_eq!(rollout_bucket(&r, 12), rollout_bucket(&r, 12));
    assert!((1..40).any(|s| rollout_bucket(&r, s) != rollout_bucket(&r, s + 1)));
    // Roughly uniform: 10% of 2000 random profiles are in at rollout 10.
    let mut x = 0x1234_5678_9abc_def0u64;
    let mut inside = 0;
    for _ in 0..2000 {
        let mut rnd = [0u8; 16];
        for b in rnd.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
        inside += rollout_allows(&rnd, 12, 10) as u32;
    }
    assert!((140..260).contains(&inside), "{inside} of 2000 at 10%");
}

#[test]
fn state_json_and_profile_value() {
    let mut st = State::new();
    assert!(!st.in_rollout(12, 100), "no profile value yet: nobody is in");
    assert!(st.ensure_profile_random([9; 16]));
    assert!(!st.ensure_profile_random([1; 16]), "made once");
    assert_eq!(st.profile_random, "09".repeat(16));
    assert!(st.in_rollout(12, 100) && !st.in_rollout(12, 0));
    st.accept_seq(12);
    st.mark_failed(13);
    st.revoked.insert("K1".into());
    let back = State::from_json(&st.to_json()).unwrap();
    assert_eq!(back, st);
    assert!(back.has_failed(13) && !back.has_failed(12));
    // Unknown and missing fields are tolerated; a different format is not.
    assert_eq!(State::from_json("{}").unwrap(), State::new());
    assert_eq!(State::from_json(r#"{"max_seq": 4, "future": true}"#).unwrap().max_seq, 4);
    assert!(State::from_json(r#"{"format": 2}"#).is_none());
    assert!(State::from_json("nonsense").is_none());
    // A damaged profile value is replaced.
    let mut bad = State { profile_random: "zz".into(), ..State::new() };
    assert!(bad.ensure_profile_random([3; 16]));
    // The failed list is bounded.
    for s in 0..100 {
        st.mark_failed(s);
    }
    assert!(st.failed_seqs.len() <= 32 && st.has_failed(99) && !st.has_failed(0));
}

#[test]
fn trust_file_checks() {
    assert!(Trust::parse("{}").is_err());
    assert_eq!(Trust::parse(r#"{"format":2,"keys":[]}"#).unwrap_err(), TrustError::Format(2));
    assert!(matches!(Trust::parse(r#"{"format":1,"keys":[{"name":"K1","public":"AAAA"}]}"#), Err(TrustError::KeyBytes(_))));
    assert!(matches!(Trust::parse(&trust_json(&[("K1", 1), ("K1", 2)], &[])), Err(TrustError::DuplicateKey(_))));
    assert!(matches!(Trust::parse(&trust_json(&[("K 1", 1)], &[])), Err(TrustError::KeyName(_))));
    assert!(matches!(Trust::parse(&trust_json(&[("K1", 1)], &["https://x.example"])), Err(TrustError::Host(_))));
    assert!(matches!(Trust::parse(&trust_json(&[("K1", 1)], &["a.example/b"])), Err(TrustError::Host(_))));
    let t = Trust::parse(&trust_json(&[("K1", 1)], &["DL.Example.com"])).unwrap();
    assert_eq!(t.hosts, vec!["dl.example.com".to_string()]);
}

/// The committed `packaging/update-keys.json` must always parse. While it holds
/// no key or no host, updates are off (the owner fills it in later: U7).
#[test]
fn the_embedded_trust_parses_and_gates_updates() {
    let t = embedded_trust().expect("packaging/update-keys.json parses");
    assert_eq!(updates_configured(), t.configured());
}

#[test]
fn key_and_signature_sizes() {
    let pk = k(1).public_key().to_bytes();
    assert_eq!(pk.len(), PK_LEN);
    let sig = sign(k(1), b"x", &[1; 32]);
    assert_eq!(sig.len(), SIG_LEN);
    let one = signed_by(&manifest(12), &[("K1", 1)]);
    let two = signed_by(&manifest(12), &[("K1", 1), ("K2", 2)]);
    eprintln!("public key {} bytes ({} base64); signature {} bytes ({} base64); stable.json: {} bytes with one signature, {} with two", pk.len(), B64.encode(&pk).len(), sig.len(), B64.encode(&sig).len(), one.len(), two.len());
    assert!(two.len() < 20_000);
}

// ------------------------------------------------- reserve keys

/// K1 primary, K2 reserve, K3 primary.
fn trust_with_reserve() -> Trust {
    let entry = |n: &str, i: usize, role: Option<&str>| KeyEntry { name: n.into(), public: B64.encode(k(i).public_key().to_bytes()), role: role.map(String::from) };
    let f = TrustFile { format: 1, keys: vec![entry("K1", 1, None), entry("K2", 2, Some("reserve")), entry("K3", 3, Some("primary"))], hosts: vec!["dl.example.com".into()] };
    Trust::parse(&serde_json::to_string(&f).unwrap()).unwrap()
}

#[test]
fn a_primary_key_cannot_revoke_the_reserve_key() {
    let t = trust_with_reserve();
    assert!(t.is_reserve("K2") && !t.is_reserve("K1") && !t.is_reserve("K3") && !t.is_reserve("K9"));
    // K1 leaks; the attacker signs seq 12 with K1 revoking K2 (and K3, a primary).
    let mut m = manifest(12);
    m.revoke = vec!["K2".into(), "K3".into()];
    let mut st = State::new();
    let signed = verify_signed(&signed_by(&m, &[("K1", 1)]), &t, &st, &ctx(11)).unwrap();
    assert_eq!(signed.revoke, vec!["K3".to_string()], "the entry naming the reserve key is dropped");
    assert!(st.apply_revocations(&signed));
    assert!(st.revoked.contains("K3") && !st.revoked.contains("K2"));
    // The recovery path stays open: K2 signs seq 13, revoking K1.
    let mut m13 = manifest(13);
    m13.revoke = vec!["K1".into()];
    let signed = verify_signed(&signed_by(&m13, &[("K2", 2)]), &t, &st, &ctx(12)).unwrap();
    assert_eq!(signed.signers, vec!["K2".to_string()]);
    assert!(st.apply_revocations(&signed));
    assert_eq!(verify(&signed_by(&manifest(14), &[("K1", 1)]), &t, &st, &ctx(13)), Err(Reject::KeyRevoked));
    assert!(verify(&signed_by(&manifest(14), &[("K2", 2)]), &t, &st, &ctx(13)).is_ok());
}

#[test]
fn a_reserve_key_signature_still_counts_when_a_manifest_names_it() {
    let t = trust_with_reserve();
    let mut m = manifest(12);
    m.revoke = vec!["K2".into()];
    // The revocation is void, so K2 signing it is not "vouching for its own revocation".
    let s = verify_signed(&signed_by(&m, &[("K2", 2)]), &t, &State::new(), &ctx(11)).unwrap();
    assert_eq!((s.signers, s.revoke), (vec!["K2".to_string()], vec![]));
    // Even a state that somehow lists the reserve key as revoked does not silence it.
    let mut st = State::new();
    st.revoked.insert("K2".into());
    assert!(verify(&signed_by(&manifest(12), &[("K2", 2)]), &t, &st, &ctx(11)).is_ok());
}

#[test]
fn a_reserve_key_can_revoke_a_primary_and_primaries_revoke_primaries() {
    let t = trust_with_reserve();
    let mut m = manifest(12);
    m.revoke = vec!["K1".into()];
    // K3 (primary) revokes K1 (primary): as before.
    assert_eq!(verify_signed(&signed_by(&m, &[("K3", 3)]), &t, &State::new(), &ctx(11)).unwrap().revoke, vec!["K1".to_string()]);
    // K1 alone still cannot revoke itself.
    assert_eq!(verify_signed(&signed_by(&m, &[("K1", 1)]), &t, &State::new(), &ctx(11)), Err(Reject::KeyRevoked));
}

#[test]
fn roles_in_the_key_file() {
    let entry = |role: &str| format!(r#"{{"format":1,"keys":[{{"name":"K1","public":"{}","role":{role}}}],"hosts":[]}}"#, B64.encode(k(1).public_key().to_bytes()));
    assert!(!Trust::parse(&entry("\"primary\"")).unwrap().is_reserve("K1"));
    assert!(Trust::parse(&entry("\"reserve\"")).unwrap().is_reserve("K1"));
    for bad in ["\"spare\"", "\"RESERVE\"", "\"\""] {
        assert!(matches!(Trust::parse(&entry(bad)), Err(TrustError::KeyRole(n)) if n == "K1"), "{bad}");
    }
    // Left out means primary, and writing a file without a role writes no role.
    assert!(!trust().is_reserve("K1"));
    assert!(!trust_json(&[("K1", 1)], &[]).contains("role"));
}

// ------------------------------------------------- replayed manifests

fn issued_at(seq: u64, issued: &str, rollout: u32) -> Vec<u8> {
    let mut m = manifest(seq);
    m.issued = issued.into();
    m.rollout = rollout;
    signed_by(&m, &[("K1", 1)])
}

/// What the desktop does with a downloaded file: authentic, remember, then judge.
fn fetch(file: &[u8], st: &mut State, own_seq: u64) -> Result<Manifest, Reject> {
    let signed = verify_signed(file, &trust(), st, &ctx(own_seq))?;
    st.apply_revocations(&signed);
    st.note_seen(&signed);
    verify(file, &trust(), st, &ctx(own_seq))
}

#[test]
fn an_older_manifest_of_the_same_seq_is_a_replay() {
    let mut st = State::new();
    // The owner halts the release (rollout 0), then lets it go (rollout 100).
    let halted = issued_at(12, "2026-12-01T09:00:00Z", 0);
    let released = issued_at(12, "2026-12-02T09:00:00Z", 100);
    assert_eq!(fetch(&halted, &mut st, 11).unwrap().rollout, 0);
    assert_eq!(fetch(&released, &mut st, 11).unwrap().rollout, 100);
    assert_eq!((st.seen_seq, st.seen_issued), (12, parse_utc("2026-12-02T09:00:00Z").unwrap()));
    // The host puts the halted file back: refused, and the record does not go back.
    assert_eq!(fetch(&halted, &mut st, 11), Err(Reject::StaleReplay));
    assert_eq!(st.seen_issued, parse_utc("2026-12-02T09:00:00Z").unwrap());
    // The newest file again, the very same manifest, is no replay.
    assert!(fetch(&released, &mut st, 11).is_ok());
    // The same seq re-signed later is fine (a new rollout step).
    assert!(fetch(&issued_at(12, "2026-12-03T09:00:00Z", 100), &mut st, 11).is_ok());
    assert_eq!(Reject::StaleReplay.code(), "stale_replay");
}

#[test]
fn a_larger_seq_is_taken_whatever_its_issued_says() {
    let mut st = State::new();
    assert!(fetch(&issued_at(12, "2026-12-02T09:00:00Z", 100), &mut st, 11).is_ok());
    // The owner's clock was wrong: seq 13 claims an earlier time. It must still go through.
    assert!(fetch(&issued_at(13, "2026-11-01T09:00:00Z", 100), &mut st, 12).is_ok());
    assert_eq!((st.seen_seq, st.seen_issued), (13, parse_utc("2026-11-01T09:00:00Z").unwrap()));
}

#[test]
fn an_older_seq_than_one_seen_is_stale_even_when_never_installed() {
    let mut st = State::new();
    // 12 went out at 10%, a bug was found, 13 fixes it; the app saw 13 but has not installed it.
    assert!(fetch(&issued_at(13, "2026-12-03T09:00:00Z", 100), &mut st, 11).is_ok());
    assert_eq!(st.max_seq, 0, "nothing was accepted for installing");
    // The host offers the bad 12 (a genuine, signed, newer-than-the-app manifest).
    assert_eq!(fetch(&issued_at(12, "2026-12-02T09:00:00Z", 100), &mut st, 11), Err(Reject::StaleReplay));
}

#[test]
fn seen_survives_the_state_file_and_old_files_have_none() {
    let mut st = State::new();
    fetch(&issued_at(12, "2026-12-02T09:00:00Z", 100), &mut st, 11).unwrap();
    let back = State::from_json(&st.to_json()).unwrap();
    assert_eq!(back, st);
    assert_eq!(fetch(&issued_at(12, "2026-12-01T09:00:00Z", 100), &mut back.clone(), 11), Err(Reject::StaleReplay));
    // A file from before this field: nothing seen, so nothing is stale.
    let old = State::from_json(r#"{"format": 1, "max_seq": 3}"#).unwrap();
    assert_eq!((old.seen_seq, old.seen_issued), (0, 0));
    assert!(fetch(&issued_at(12, "2026-12-01T09:00:00Z", 100), &mut old.clone(), 11).is_ok());
}

#[test]
fn the_up_to_date_manifest_is_remembered_too() {
    // The app runs seq 12 and the host serves 12: NotNewer, but it is the newest seen.
    let mut st = State::new();
    assert_eq!(fetch(&issued_at(12, "2026-12-02T09:00:00Z", 100), &mut st, 12), Err(Reject::NotNewer));
    assert_eq!(st.seen_seq, 12);
}

// ------------------------------------------------- a leaked primary key

/// The desktop's steps with the K1/K2r/K3 list: authentic, remember, judge, and (as after a download) accept.
fn take(file: &[u8], st: &mut State, own_seq: u64) -> Result<Manifest, Reject> {
    let t = trust_with_reserve();
    let signed = verify_signed(file, &t, st, &ctx(own_seq))?;
    st.apply_revocations(&signed);
    st.note_seen(&signed);
    let m = verify(file, &t, st, &ctx(own_seq))?;
    st.accept_seq(m.seq);
    Ok(m)
}

fn dated(seq: u64, issued: &str, signers: &[(&str, usize)]) -> Vec<u8> {
    let mut m = manifest(seq);
    m.issued = issued.into();
    signed_by(&m, signers)
}

#[test]
fn a_huge_seq_of_a_leaked_key_does_not_stop_the_reserve_key() {
    // K1 leaks. The attacker signs the largest `seq` and the latest `issued` there are, and the app even accepts it.
    let attack = dated(u64::MAX, "9999-12-31T23:59:59Z", &[("K1", 1)]);
    let mut st = State::new();
    assert!(take(&attack, &mut st, 12).is_ok());
    assert_eq!((st.seen_seq, st.max_seq), (u64::MAX, u64::MAX));
    // K1 and K3 releases are shut out (that is the damage) ...
    assert_eq!(take(&dated(13, "2026-12-03T09:00:00Z", &[("K3", 3)]), &mut st, 12), Err(Reject::NotNewer));
    // ... but the reserve key's release, with the ordinary next number and revoking K1, is taken.
    let mut m = manifest(13);
    m.revoke = vec!["K1".into()];
    let recovery = signed_by(&m, &[("K2", 2)]);
    assert_eq!(take(&recovery, &mut st, 12).unwrap().seq, 13);
    assert_eq!((st.seen_seq, st.reserve_seq, st.max_seq), (13, 13, 13));
    // K1 is out, and the file survives the state file.
    let mut st = State::from_json(&st.to_json()).unwrap();
    assert_eq!(take(&attack, &mut st, 12), Err(Reject::KeyRevoked));
    // The recovery release again is simply accepted already, and the next K3 release goes through.
    assert_eq!(take(&recovery, &mut st, 13), Err(Reject::NotNewer));
    assert!(take(&dated(14, "2026-12-04T09:00:00Z", &[("K3", 3)]), &mut st, 13).is_ok());
}

#[test]
fn the_reserve_key_overrides_every_time_even_without_a_revocation() {
    let attack = dated(1000, "2030-01-01T00:00:00Z", &[("K1", 1)]);
    let recovery = dated(13, "2026-12-03T09:00:00Z", &[("K2", 2)]);
    let mut st = State::new();
    for _ in 0..2 {
        assert!(take(&attack, &mut st, 12).is_ok());
        assert!(take(&recovery, &mut st, 12).is_ok());
    }
    // The same number: a far future `issued` of a primary key does not make the reserve key's manifest stale.
    let mut st = State::new();
    assert!(take(&dated(13, "9999-01-01T00:00:00Z", &[("K1", 1)]), &mut st, 12).is_ok());
    let t = trust_with_reserve();
    let signed = verify_signed(&recovery, &t, &st, &ctx(12)).unwrap();
    assert!(signed.reserve && !st.is_stale(&signed));
    assert!(st.note_seen(&signed));
    assert_eq!(st.seen_issued, parse_utc("2026-12-03T09:00:00Z").unwrap());
}

#[test]
fn reserve_manifests_are_replay_guarded_among_themselves() {
    let old = dated(13, "2026-12-01T09:00:00Z", &[("K2", 2)]);
    let new = dated(14, "2026-12-02T09:00:00Z", &[("K2", 2)]);
    // Co-signed counts as the reserve key's.
    let both = dated(15, "2026-12-03T09:00:00Z", &[("K1", 1), ("K2", 2)]);
    let mut st = State::new();
    assert!(take(&new, &mut st, 12).is_ok());
    assert_eq!(take(&old, &mut st, 12), Err(Reject::NotNewer));
    st.max_seq = 0;
    assert_eq!(take(&old, &mut st, 12), Err(Reject::StaleReplay));
    assert!(take(&both, &mut st, 12).is_ok());
    assert_eq!((st.reserve_seq, st.seen_seq), (15, 15));
    // A primary key's manifest moves only the primary pair.
    assert!(take(&dated(16, "2026-12-04T09:00:00Z", &[("K3", 3)]), &mut st, 12).is_ok());
    assert_eq!((st.reserve_seq, st.seen_seq), (15, 16));
}

#[test]
fn a_revocation_of_a_name_that_is_not_trusted_is_refused() {
    // The leaked K1 tries to revoke in advance the names a later key list will use.
    let mut m = manifest(12);
    m.revoke = vec!["K3".into(), "K4".into(), "K5".into()];
    let mut st = State::new();
    let signed = verify_signed(&signed_by(&m, &[("K1", 1)]), &trust(), &st, &ctx(11)).unwrap();
    assert!(signed.revoke.is_empty());
    assert!(!st.apply_revocations(&signed));
    assert!(st.revoked.is_empty());
}
