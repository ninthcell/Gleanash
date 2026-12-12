# PQC format v4: implementation notes

The technical companion to `docs/PQC_DESIGN.md` (Korean: the design and its reasons) and
`docs/PQC_SOURCES.md` (Korean: standards, exact revisions, open review items). This file says where each part lives in
the code and how it is tested. Bytes on the wire: `docs/PROTOCOL.md` §2–§3, §9.4, §12.7; the file
format: `docs/FILE_FORMAT.md`.

Format v4 uses ML-KEM-1024, ML-DSA-87, HKDF-SHA384, HMAC-SHA384, AES-256-GCM, SHA-384 and
PBKDF2-HMAC-SHA384 only, called through RFC 9180 HPKE and FIPS 204. There is no P-384, no
composite signature and no KEM combiner of our own.

## Crates and modules

| Path | Role |
|---|---|
| `pqc/src/hpke.rs` | RFC 9180 HPKE, the parts Gleanash calls: KEM `0x0042` (ML-KEM-1024, draft-ietf-hpke-pq: `enc` = the ciphertext, shared secret = ML-KEM's, private key = the 64-byte seed `d ‖ z`), KDF `0x0002` (HKDF-SHA384), AEAD `0x0002` (AES-256-GCM) or `0xFFFF` (export-only); `key_schedule` (base and psk mode), `Context::export`, single-shot `seal_base` / `Recipient::open_base`, `encap` / `decap` / `public_key` |
| `pqc/src/sign.rs` | pure ML-DSA-87 (FIPS 204 Algorithm 2), hedged with the caller's `rnd`, FIPS 204 context string (Gleanash passes an empty one); 32-byte seed, 2592-byte public key, 4627-byte signature |
| `pqc/src/wrap.rs` | the recipient wrap: `SealBase(rk, info = "gleanash wrap v4", aad, plaintext)`; `rk` is the 1568-byte encapsulation key |
| `pqc/src/handshake.rs` | the handshake (frames, transcript, the HPKE psk-mode key schedule and `Export`, room and pairing secrets); `derive` is public for the browser; the shared secret, `psk_hs` and derived keys are wiped when dropped |
| `core/src/member/mod.rs` | one format: 256-bit member ids, `s…` library ids, `Card::hash` (fields `sign`, `rk`, `cert`), signed texts that name cards by hash, the wire forms `RekeyRef` / `AdmitRef` / `DocSet`, `is_current_lib` |
| `sync/src/machine.rs` | the `docs` message: cards once per session per peer, documents held until their cards arrive (≤ 256 documents, ≤ 1,024 cards) |
| `ident/src/lib.rs` | `Identity` (96 private bytes: ML-DSA seed 32 ‖ ML-KEM seed 64), `wrap_to`, `finish_rekey`, `finish_admit`, `verify` / `verify_all` with an in-process cache of signatures that verified |
| `src/member.rs`, `src/open.rs`, `src/pairing.rs` | the desktop: v4 identity, pairing hellos with `v: 4`, `DocSet` bundles, earlier formats refused on open and on pairing |
| `update/`, `tools/release-sign/` | the desktop update's manifest signature: pure ML-DSA-87 over the payload bytes |
| `wasm/src/pqc.rs`, `wasm/src/member.rs` | `pqc.sign_public` / `sign` / `verify`, `pqc.mlkem_public` / `mlkem_encap` / `mlkem_decap`, `pqc.wrap_seal` / `wrap_open`, `pqc.hs_derive` (secrets as bytes); `docs.pack` / `docs.unpack`, `member.is_current_lib`, `member.card_hash` |
| `web/js/0-crypto.js` | the browser's identity (both seeds sealed under one non-extractable AES-GCM key), signature, wrap and verification cache, all through `core.wasm` |
| `web/js/net.js` | the browser handshake: the PSK is a non-extractable HMAC key (INIT tag and `psk_hs`), ML-KEM and the key schedule in wasm |
| `web/js/1e-member.js`, `1b-session.js`, `1f-source.js` | membership, pairing bundles (`docs`), earlier formats refused |
| `fileseal/src/lib.rs`, `src/crypto.rs` | SHA-384 key derivation (file format version 02, library KEK, folder keys) |

## Randomness

`gleanash-pqc` reads no randomness: every caller passes the fresh bytes it took from the
operating system (`getrandom`, desktop) or `crypto.getRandomValues` (browser). There is no PRG of
our own.

## HPKE

`hpke.rs` writes RFC 9180 §4–§5 out directly (about 150 lines) instead of using a crate, because
the encapsulation randomness has to come from the caller (vectors, wasm without `getrandom`). Its
tests check every byte against the independent `hpke` crate 0.15 (dev-dependency only): base-mode
single-shot seal and open, and psk-mode export-only `Export`. `tools/pqc-xcheck` checks the same
vectors with Go's `crypto/hpke` (34 checks).

## Signatures

`sign::PrivateKey` is the FIPS 204 32-byte seed. `sign(msg, ctx, rnd)` is pure ML-DSA-87 with
`M' = 0 ‖ len(ctx) ‖ ctx ‖ msg`, hedged with `rnd`. `verify` takes exactly 4627 bytes. Every
signed text already starts with its own `gleanash <tag> v4` label, so the context is empty.
ML-DSA is strongly unforgeable, so no extra encoding rules (such as ECDSA's low `s` and strict
DER) are needed to keep one document from having two valid signatures.

## Recipient wrap

```text
wrap = SealBase(pkR = rk, info = "gleanash wrap v4", aad, plaintext)
     = enc(1568) ‖ AES-256-GCM ciphertext (plaintext + 16)          suite (0x0042, 0x0002, 0x0002)
```

The document's AAD (version, kind, library, epochs, issuer, recipient) is the AEAD's associated
data. Every wrap has fresh ML-KEM randomness, so its key and nonce are used once. In the browser
the whole wrap is one wasm call (`pqc.wrap_seal` / `pqc.wrap_open`); the new `DK` or key ring
crosses as bytes and is wiped on both sides.

## Handshake

`docs/PROTOCOL.md` §3. `initiate` / `respond` take the ephemeral ML-KEM seed and the encapsulation
randomness explicitly so the vector is reproducible; the transport (`net/src/handshake.rs`) draws
them from the system RNG. In the browser `mac1` and `psk_hs` are HMACs with the non-extractable
PSK key; `pqc.hs_derive` runs the key schedule; the ML-KEM seed lives in a `Uint8Array` until the
attempt ends and is wiped then.

## Membership documents

- **Signed text by card hash.** `Rekey::signing_input` / `Admit::signing_input` list each chain
  as its card hashes (`Card::hash`: SHA-384 of a label and the card's JSON, 256 bits). The wire
  forms compute the same text from their hash lists, so `RekeyRef::id() == Rekey::id()`.
- **Each card once.** `DocSet::pack(rekeys, admits, skip)` carries every card the documents name,
  once, minus the hashes in `skip`; `DocSet::unpack(known)` indexes the set's cards by the hash it
  computes (a card under a foreign hash is not used) and returns what it could not resolve.
- **Held documents.** The sync machine resolves incoming documents against the message's cards,
  cards it holds for held documents, and the cards of documents and chains it knows. A document
  whose cards are missing waits; it is never refused for that.
- **Verification once.** `ident::verify` remembers every signature that verified (SHA-384 of key,
  text and signature; at most 65,536). The browser does the same in `HCrypto.verifyText`, and
  `verifyChecks` verifies each distinct check once per call.
- **The web keeps its documents** in full form in IndexedDB and hands them to core.wasm as one
  packed `DocSet` (`docArgs`, memoized per document set).

## Earlier formats

`member::is_current_lib(lib)` is `s` + 52 characters of the id alphabet. The desktop refuses
other libraries in `open::open` and in `pairing::join`; the browser in `openLibrary`,
`joinLibrary` and `joinFind`. A pairing offer refuses a hello without `v: 4` or with keys of other
sizes. Devices of an earlier format never meet v4 devices in a relay room (all labels and the
version byte differ).

## Storage key derivation

PBKDF2-HMAC-SHA384 and HKDF-SHA384 for the library KEK and folder keys
(`src/crypto.rs`, `ident::kek`, `HCrypto.pbkdf2` / `hkdf`), 600,000 iterations; HKDF-SHA384 with
the label `seg2` for the per-file key (file format version 02). The content hash `ch`, the
file-key id, the epoch fingerprint and the Eagle import id stay SHA-256: they are comparison
values, not key material.

## Sizes (calculated)

| | |
|---|---|
| INIT / RESP / FIN | 1,634 / 1,650 / 81 B |
| signing public key / signature | 2,592 / 4,627 B |
| recipient key / wrap of 32 bytes | 1,568 / 1,616 B |
| identity private bytes | 96 |

These are calculated from the specifications; they have not been measured.

## Verification

```text
cargo test -p gleanash-pqc            # NIST ACVP ML-KEM-1024 / ML-DSA-87, hpke crate cross-check, vectors_v4.json
cargo test -p gleanash-ident          # tests/vectors.json (shared with the browser)
cargo test -p gleanash-net --test vectors
cargo test -p gleanash-core --lib member
node web/tests/net_unit.mjs           # the handshake vector in the browser's code
node web/tests/pqc_member_unit.mjs    # signatures both ways, wraps byte for byte, DocSet, tree
node web/tests/parity.mjs             # desktop ↔ browser round trips (§13 and storage)
tools\rx.ps1 'tools/pqc-xcheck/run.ps1'                 # Go crypto/hpke recomputes vectors_v4.json
pwsh verify/proverif/run.ps1 -ProVerif <proverif>   # P1–P5
```

Regenerate vectors only when a format changes on purpose:

```text
GLEANASH_WRITE_PQC_VECTORS=1 cargo test -p gleanash-pqc -- --test-threads=1
GLEANASH_WRITE_VECTORS=1 cargo test -p gleanash-ident --test vectors
GLEANASH_WRITE_NET_VECTORS=1 cargo test -p gleanash-net --test vectors
GLEANASH_WRITE_VECTORS=1 cargo test -p gleanash-fileseal --test vectors
```
