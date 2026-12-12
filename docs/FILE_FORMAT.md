# Sealed file format (originals and previews)

Status: format **segmented v1**, written by every device for every new original and preview.
The older one-message format ("legacy") is still read (§6) and never written.

Implementations: `fileseal/src/lib.rs` (Rust: desktop, store tools, tests) and `web/js/0-crypto.js`
(`HCrypto.seg*`, Web Crypto). Known-answer vectors shared by both: `fileseal/tests/vectors.json`
(checked by `cargo test -p gleanash-fileseal` and `web/tests/parity.mjs`). Machine-checked
model of the construction: `verify/SyncModel/Segments.lean` (§6).

## 1. Why

A file sealed as one AES-256-GCM message, `nonce(12) ‖ GCM(fk, nonce, bytes, aad)` (the legacy
format of §6), has four problems: any byte range needs the whole file decrypted in memory; a 2 GB
video cannot be played or even verified in a browser; verifying a received file (the check behind
every verified acknowledgement, VERIFY_FINDINGS A11) reads the whole file into memory; a resumed
download cannot tell whether the prefix it kept is good. The segmented format fixes all four without
changing what a check means: a copy "opens under key `fk`" exactly when every segment
authenticates, in order, with the final flag on the last one and only there.

## 2. Construction

Format v4 (docs/PQC_DESIGN.md) uses **version 02**: the per-file key is HKDF-SHA384 and the info
label `seg2`. Version 01 (HKDF-SHA256, `seg1`) belongs to libraries of earlier formats, which
the apps do not open; a version-01 header is not a segmented file of this version.

The construction is the **STREAM** online AEAD of Hoang, Reyhanitabar, Rogaway and Vizár
("Online Authenticated-Encryption and its Nonce-Reuse Misuse-Resistance", CRYPTO 2015), with
AES-256-GCM as the per-segment AEAD and a per-file key derived by HKDF from a random salt. It is
the same shape as Google Tink's `AES-GCM-HKDF streaming` key type (7-byte nonce prefix,
32-bit segment counter, 1-byte last-segment flag) and close to age's payload encryption.

```
fk          the item's 32-byte file key (unchanged: random, inside the sealed item record)
aad         "gleanash:original:<id>" or "gleanash:thumb:<id>" (unchanged)
salt        16 random bytes per file          prefix   7 random bytes per file
L           log2 of the plaintext segment size (written: 16, i.e. S = 64 KiB; read: 10 … 24)

header      = MAGIC(8) ‖ VERSION(1) ‖ L(1) ‖ salt(16) ‖ prefix(7)                  33 bytes
              MAGIC = 89 47 4C 53 45 47 0D 0A  ("\x89GLSEG\r\n"), VERSION = 02
K           = HKDF-SHA384(ikm = fk, salt = salt, info = "gleanash:seg2:" ‖ decimal(L) ‖ ":" ‖ aad)
nonce_i     = prefix(7) ‖ BE32(i) ‖ last_i(1)          last_i = 01 for the final segment, else 00
plaintext   P split into segments P_0 … P_{n-1}: every segment has S bytes except the final one,
            which has 1 … S bytes; n = max(1, ⌈|P| / S⌉) (an empty file is one empty final segment)
segment_i   = AES-256-GCM(K, nonce_i, P_i, associated data = empty)     |P_i| + 16 bytes
file        = header ‖ segment_0 ‖ … ‖ segment_{n-1}
```

Everything about the file is in its length and header:

- sealed length = 33 + |P| + 16·n;
- from the sealed length C: body = C − 33; `n = ⌈body / (S+16)⌉`; the final segment has
  `r = body − (n−1)(S+16)` bytes, which must be 16 + 1 … 16 + S, or exactly 16 when n = 1. Any
  other length (body < 16, a remainder of 1 … 16 bytes after full segments) is malformed: the
  reader refuses it before decrypting anything. So the plaintext length `|P| = body − 16·n` and
  the segment count are known from the ciphertext length alone, and every length has at most one
  reading.
- plaintext byte `x` is in segment `⌊x / S⌋`, whose ciphertext starts at `33 + i·(S+16)`.

The header is not authenticated by a tag of its own: every field of it enters the key or the
nonces (MAGIC/VERSION through the label `seg2`, `L` and `aad` through the HKDF info, `salt`
through HKDF, `prefix` through every nonce), so a changed header makes segment 0 fail.
The reader decides nothing on header data before segment 0 has authenticated, except the
geometry, which it also checks against the length.

### Choices

| Choice | Value | Why |
|---|---|---|
| Segment size | 64 KiB (L = 16) | Measured (§8): decrypt throughput is within a few percent of 1 MiB segments in Rust and well above disk and network speed in Web Crypto, while a seek decrypts 16× less and a resumed download keeps all but < 64 KiB. Same order as the 64 KiB transfer chunks. The reader takes 1 KiB … 16 MiB, so the size can change later without a new version. |
| Per-file key from a random salt | HKDF(fk, salt, info with aad) | A segment cannot be moved to another file (other salt) or between the original and the preview of one item (other aad), even though both use the same `fk`; nonces never repeat under a key because each file has its own key. The 7-byte random prefix is kept from Tink as an extra margin. |
| Segment AAD | empty | Position, finality, file and kind are all bound through the nonce and the key. |
| Counter | 32 bits | 2³² segments × 64 KiB = 256 TiB per file; the transfer refuses files over 4 GiB anyway. The writer refuses to go past it. |
| Previews | the same format | One reader, one verifier and one transfer rule for both kinds. Overhead: 49 bytes per preview, 21 more than a single GCM message (under 0.2 % on previews of 10–40 KB). A preview is always a single final segment, so opening it is one HKDF and one GCM call (the derived key is cached per file in the browser). Grid speed with segmented previews was not measured separately. |
| Web Crypto | one `encrypt`/`decrypt` call per segment | Web Crypto has no streaming AES-GCM; a segment is the unit it can handle. The derived key `K` is imported once per file (non-extractable). |

## 3. Operations

- **Seal (streaming):** read S bytes ahead to know whether the current segment is the final
  one, seal it, write it. Memory: two segments. The desktop computes the content hash `ch`
  (SHA-256 of the plaintext) in the same pass (`fileseal::seal` with a plaintext
  observer); the browser hashes in the same loop over `Blob.slice` pieces.
- **Open a range:** check the geometry, decrypt only the segments covering the range, return
  the requested bytes of them. Segment 0 is not needed for a range that starts later: each
  segment authenticates on its own (with its position and finality bound by its nonce).
- **Verify (streaming):** decrypt every segment in order, discard the plaintext, require the
  final flag on the last. Memory: one segment. This is the "opens under `fk`" check.
- **Verify a prefix:** given the first `m` bytes of a file (a download in progress), every
  segment that is complete **and followed by at least one more byte** must authenticate as a
  non-final segment; the verified prefix is `33 + j·(S+16)` for the `j` such segments (0 while
  none). The final segment of a file is only checked when the whole file is there.

## 4. Security properties

The adversary is anyone who can change the stored or transferred bytes but does not know `fk`
(damage on the way to disk, at rest, a broken sender; an outsider). A device holding `fk` can
make any file it wants for that item; that is the existing trust model (ARCHITECTURE §12,
"devices with the key are trusted"). Claims, and what each rests on:

| Property | Holds because | Assumption |
|---|---|---|
| Confidentiality of the content | each segment is AES-GCM under K with a fresh nonce | AES is a PRP; HKDF-SHA384 is a PRF/KDF (fk is uniform, so HKDF's extract step is not even needed for the key's quality); nonce uniqueness: K is new per file (random 16-byte salt) and `(i, last)` is unique within a file |
| Integrity of each segment | GCM tag | INT-CTXT of AES-GCM (with 96-bit nonces) |
| Position binding (no reordering, duplication, moving between files or between original and preview) | the nonce carries the index, the key carries salt and aad | INT-CTXT, plus independence of keys derived from distinct (salt, aad): HKDF as a PRF |
| Truncation and extension detected | only the final segment has `last = 1`; a cut file's last segment was sealed with `last = 0`, an extended file's old final segment sits at a non-final position | INT-CTXT (a segment sealed under one nonce does not open under another) |
| Length binding | geometry is a function of the sealed length; any accepted reading is the honest one | none beyond the above |
| Whole-file check = old meaning | "opens" ⇔ all n segments open in order with the final flag only on the last ⇔ the bytes are the honest sealing of some plaintext under this item's K | the per-segment properties above; `Segments.lean` proves it as `fileAead` with the same `sound`/`complete` as `Blobs.lean`'s `Aead` |

Not claimed: key commitment (a ciphertext crafted by someone who chooses two keys can open
under both, as with plain GCM; irrelevant here because only holders of `fk` can produce
ciphertexts under it); hiding the plaintext length (the sealed length shows it);
protection against a device that holds `fk` (it can seal anything).

### What a reader sees

| Damage | Result |
|---|---|
| Header changed (salt, prefix, L, version) | Every segment fails; reading a range or verifying reports segment 0 (or the first segment read) as not authentic. A changed MAGIC makes the file a legacy file, which then fails as a whole. |
| A bit flipped in segment i | Ranges not covering i read normally; a range covering i and a verification fail at i. Nothing of segment i is returned. |
| Two segments swapped, one duplicated, one from another file or from the preview | Fails at the first position holding a foreign segment. |
| Last segment dropped (cut at a segment boundary) | Geometry is still valid, but the new last segment has `last = 0`: verification fails at it; ranges in earlier segments still read (they are authentic). |
| Cut in the middle of a segment | Geometry gives a shorter last segment: it fails (its tag is missing or wrong). Lengths with a remainder below 17 bytes are malformed and refused before decrypting. |
| A segment appended | The old final segment is now at a non-final position: fails there. |

No API returns plaintext of a segment that did not authenticate: decryption is per segment
into a buffer that is released only after the tag checked (Rust: `aes-gcm` decrypts in place and
returns an error without the plaintext; Web Crypto rejects the promise).

## 5. Where it is used, and the rules that stay

- **Desktop import** (`Session::add_path`, `add_file`): sealed while streaming into
  `tmp/up-*`, hash in the same pass; a file larger than 64 MiB is never held in memory.
- **Store** (`store/`): stores bytes, unaware of the format. Downloads (`Incoming`) can be given
  a *verified length*: then the durable length record (`in-…len`) never goes past whole
  segments that authenticated (`StoreHost` feeds the bytes to `fileseal::PrefixVerifier` when
  the item's key is known as the download starts or resumes; on resume the kept part is
  verified again and cut back to its verified prefix). D6 and the power-cut rules are unchanged:
  the record is written only after the fsync of the part, and a missing or torn record means 0.
  The verdict at the end is still the full streaming verification of the file as it is on disk.
  The browser does not apply the segment rule to downloads: each piece and its offset are one
  IndexedDB transaction (no torn tails), and the final check covers the whole file.
- **Stream API** (`Control::stream`, `http://gl.localhost/o/<id>`): decrypts only the segments a
  range covers; no whole-file cache (DESKTOP_IPC).
- **Sync verification** (`verify_blob`, the verifier given to `native::Node`): streaming,
  verdicts unchanged (good with the key identity / bad / unknown).
- **Export, open in another program, drag out:** streamed segment by segment into the temp or
  target file.
- **Web:** uploads are sealed segment by segment from the `File`; the viewer opens images and
  small files whole; videos are served by the service worker as HTTP range responses decrypted
  per segment (`/__orig/<token>`), see ARCHITECTURE §6.2.

## 6. Compatibility with the old format

Legacy file = `nonce(12) ‖ GCM(fk, nonce, bytes, aad)`: no magic; the first 12 bytes are random.

- **Telling them apart:** a file is segmented iff its first 9 bytes are `MAGIC ‖ 01` and its
  length is a valid segmented length; otherwise it is legacy. A legacy file is misread only if
  its random nonce begins with these 9 bytes: probability 2⁻⁷² per file, for a finite set of
  files that is never added to. Such a file would fail to open (it is not silently misread):
  both readings are authenticated.
- **Reading:** both formats everywhere (open, ranges, verification). Legacy files are read
  whole, and their ranges come from a
  whole-file decryption (held files up to 1 GiB, `LEGACY_MAX`).
- **From another device** (the desktop's downloads): a legacy file is taken only up to 8 MiB of
  sealed bytes (`LEGACY_PEER_MAX`). A larger one is dropped as `Bad` without being opened, and the
  segment check stops buffering it there: opening one costs several times its size in memory, and
  no library the apps still open was written by a build that sealed this format.
- **Writing:** only segmented. No background re-seal.
- **The rule: the container format travels with the bytes.** A device stores, serves and
  verifies whatever container it received; it never converts. Consequences checked:
  - *Transfer resume:* the offset in `blob_want` is into the holder's bytes. Two holders of the
    same original may hold different containers (only if one re-sealed, which nothing does;
    or an address item filled twice, which already gives different bytes and keys). The
    requester drops a part file when the new holder's `blob_start.offset` differs from what it
    asked, and a part assembled from two different containers fails
    verification as a whole and is fetched again. With the segment rule the
    damage is found at the first foreign segment as soon as it is complete.
  - *`blob_have {verified, fk}`:* means "this copy opens under the key with this identity",
    whatever its container; eviction compares keys, not bytes (A11).
  - *Dedupe and tidy:* use the plaintext hash `ch`, computed on import or back-filled from
    the decrypted original; the container does not enter.
  - *Damage checks and quarantine (A3):* a held file that does not verify is put aside until a
    replacement is stored, whatever its container.

## 7. Tests

See `fileseal/tests/` (vectors, negative cases, random ranges against a reference, 2 GB
bounded-memory), `store/src/tests.rs` (power cut at every byte with the segment rule),
`sync/tests/live.rs` (resume across a killed process), `web/tests/parity.mjs` (vectors in
Web Crypto) and `web/tests/seg_flow.mjs` (500 MB in the browser, video through the service
worker).

## 8. Measurements

See the table at the end of `PERF_NOTES.md` (section "Segmented files").
