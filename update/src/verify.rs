//! Checking a downloaded manifest file against the trusted keys.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use std::collections::BTreeSet;

use crate::manifest::{signing_input, url_host, Manifest, SignedFile, FORMAT, MAX_SIGS};
use crate::state::State;
use crate::trust::{Role, Trust};

/// Why a manifest file was refused. [`Reject::code`] is a stable slug for the
/// settings screen's status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reject {
    /// The build has no update key (or no host): updates are off.
    NoKeys,
    /// Not a manifest file: the reason names the part (envelope, size, base64, JSON, a field).
    Malformed(&'static str),
    /// A manifest `format` this build does not know.
    UnsupportedFormat(u32),
    /// No valid signature of a trusted key.
    BadSignature,
    /// Valid signatures exist, but only of revoked keys (revoked earlier, or by this very manifest).
    KeyRevoked,
    WrongPlatform,
    WrongChannel,
    /// `seq` is not larger than the app's own and the accepted `seq`. Equal to the own `seq` means "up to date".
    NotNewer,
    /// The `url` is not `https` on an allowed host.
    HostNotAllowed,
    /// An older manifest than one already seen: a smaller `seq`, or the same
    /// `seq` with an earlier `issued` (a host replaying, say, the `rollout: 0`
    /// file after the `rollout: 100` one). A reserve key's manifest is compared
    /// with the reserve keys' earlier ones only ([`State::is_stale`]).
    StaleReplay,
}

impl Reject {
    pub fn code(&self) -> &'static str {
        match self {
            Reject::NoKeys => "no_keys",
            Reject::Malformed(_) => "malformed",
            Reject::UnsupportedFormat(_) => "unsupported_format",
            Reject::BadSignature => "bad_signature",
            Reject::KeyRevoked => "key_revoked",
            Reject::WrongPlatform => "wrong_platform",
            Reject::WrongChannel => "wrong_channel",
            Reject::NotNewer => "not_newer",
            Reject::HostNotAllowed => "host_not_allowed",
            Reject::StaleReplay => "stale_replay",
        }
    }
}

impl std::fmt::Display for Reject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reject::Malformed(why) => write!(f, "malformed ({why})"),
            Reject::UnsupportedFormat(n) => write!(f, "unsupported_format ({n})"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for Reject {}

/// What the running app is, for the checks that compare against it.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// For example `windows-x86_64`.
    pub platform: &'a str,
    /// For example `stable`.
    pub channel: &'a str,
    /// The `seq` baked into the running exe.
    pub own_seq: u64,
}

/// A manifest whose signature checked (and platform and channel match),
/// not yet judged for `seq` or host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub manifest: Manifest,
    /// Names of the keys whose valid signature counts (trusted, not revoked).
    pub signers: Vec<String>,
    /// The manifest's `revoke` entries that count: only names of trusted primary
    /// keys. A reserve key cannot be revoked, and a name that is not in the key
    /// list is dropped (else a leaked key could revoke, in advance, the name a
    /// later key will get). [`State::apply_revocations`] stores these.
    pub revoke: Vec<String>,
    /// One of `signers` is a reserve key: this manifest outranks what primary
    /// keys' manifests left in the state ([`State::note_seen`]).
    pub reserve: bool,
}

/// Signature, format, platform, channel and revocation, but not `seq` or
/// host. The desktop calls this first: even a manifest with the app's own
/// `seq` (nothing new) tells when it was issued ([`crate::is_frozen`]) and
/// may carry a revocation ([`State::apply_revocations`]).
///
/// A signature counts when its key is trusted, not in `state.revoked` and not
/// in the manifest's own `revoke` list: a key cannot vouch for its own
/// revocation. One counting signature is enough.
///
/// A reserve key ([`crate::trust::Role::Reserve`]) is never revoked: a `revoke`
/// entry naming it is ignored (it is left out of [`Signed::revoke`] and does
/// not stop that key's signature from counting), and so is a name of a reserve
/// key found in `state.revoked`. A `revoke` entry naming a key that is not
/// trusted is ignored too.
pub fn verify_signed(file: &[u8], trust: &Trust, state: &State, ctx: &Context) -> Result<Signed, Reject> {
    if trust.keys.is_empty() {
        return Err(Reject::NoKeys);
    }
    let file = SignedFile::parse(file).map_err(Reject::Malformed)?;
    if file.sigs.len() > MAX_SIGS {
        return Err(Reject::Malformed("too many signatures"));
    }
    let payload = file.payload_bytes().map_err(Reject::Malformed)?;
    let msg = signing_input(&payload);

    // Each trusted key is tried once, whatever the file lists.
    let mut valid: BTreeSet<&str> = BTreeSet::new();
    let mut tried: BTreeSet<&str> = BTreeSet::new();
    for e in &file.sigs {
        let Some(key) = trust.key(&e.key) else { continue };
        if !tried.insert(key.name.as_str()) {
            continue;
        }
        let Ok(sig) = B64.decode(&e.sig) else { continue };
        if key.public.verify(&msg, b"", &sig) {
            valid.insert(key.name.as_str());
        }
    }
    if valid.is_empty() {
        return Err(Reject::BadSignature);
    }
    let active: Vec<&str> = valid.iter().copied().filter(|k| trust.is_reserve(k) || !state.revoked.contains(*k)).collect();
    if active.is_empty() {
        return Err(Reject::KeyRevoked);
    }

    // Only now is the payload read as JSON.
    let manifest: Manifest = serde_json::from_slice(&payload).map_err(|_| Reject::Malformed("manifest json"))?;
    if manifest.format != FORMAT {
        return Err(Reject::UnsupportedFormat(manifest.format));
    }
    manifest.validate().map_err(Reject::Malformed)?;
    let revoke: Vec<String> = manifest.revoke.iter().filter(|r| trust.key(r).is_some_and(|k| k.role != Role::Reserve)).cloned().collect();
    let signers: Vec<String> = active.into_iter().filter(|k| !revoke.iter().any(|r| r == k)).map(String::from).collect();
    if signers.is_empty() {
        return Err(Reject::KeyRevoked);
    }
    if manifest.platform != ctx.platform {
        return Err(Reject::WrongPlatform);
    }
    if manifest.channel != ctx.channel {
        return Err(Reject::WrongChannel);
    }
    let reserve = signers.iter().any(|k| trust.is_reserve(k));
    Ok(Signed { manifest, signers, revoke, reserve })
}

/// [`verify_signed`], then the `seq` rule (strictly larger than the app's own
/// `seq` and `state.max_seq`), the replay rule ([`State::is_stale`]: not older
/// than the newest manifest already seen) and the URL host (`https`, in
/// `trust.hosts`). Does not change `state`: the caller applies revocations,
/// records the manifest ([`State::note_seen`]) and the accepted sequence number.
pub fn verify(file: &[u8], trust: &Trust, state: &State, ctx: &Context) -> Result<Manifest, Reject> {
    let signed = verify_signed(file, trust, state, ctx)?;
    if signed.manifest.seq <= ctx.own_seq.max(state.max_seq) {
        return Err(Reject::NotNewer);
    }
    if state.is_stale(&signed) {
        return Err(Reject::StaleReplay);
    }
    let manifest = signed.manifest;
    match url_host(&manifest.url) {
        Some(h) if trust.hosts.iter().any(|a| *a == h) => {}
        _ => return Err(Reject::HostNotAllowed),
    }
    Ok(manifest)
}

/// How long a manifest may go without a new signature before the settings
/// screen warns (§1-2: the owner re-signs every 90 days).
pub const FREEZE_DAYS: u64 = 180;

/// True when `issued` is more than [`FREEZE_DAYS`] days before `now` (Unix
/// seconds). Exactly 180 days is not frozen; an `issued` in the future is not.
pub fn is_frozen(manifest: &Manifest, now: u64) -> bool {
    manifest.issued_unix().is_some_and(|t| now > t + FREEZE_DAYS * 86_400)
}
