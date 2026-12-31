# Gleanash peer protocol (format v4)

Format v4 (docs/PQC_DESIGN.md) uses only standard algorithms through
their standard interfaces: the handshake is an ephemeral ML-KEM-1024 exchange run through the HPKE
(RFC 9180) psk-mode key schedule, recipient wraps are HPKE base mode, signatures are pure ML-DSA-87
(FIPS 204); there is no P-384 and no combiner of our own. Every hash, HMAC and HKDF here is SHA-384,
and membership documents name cards by hash. Devices of different formats never meet (different
room and PSK labels, version byte 4) and refuse each other's pairing.

How devices of one library find each other, authenticate, and exchange messages and file
chunks: over the relay (tunnel) or a direct WebRTC DataChannel. Overview: `docs/ARCHITECTURE.md`.
Two implementations follow this document and assert the same vectors:

| | Rust (desktop) | Browser (PWA) |
|---|---|---|
| code | `net/` (crate `gleanash-net`) | `web/js/net.js` (`HNet`) |
| relay | `relay/src/index.js` (Cloudflare Worker + Durable Object) | same |
| handshake, wraps, signatures | `pqc/` (crate `gleanash-pqc`) | ML-KEM, ML-DSA, HPKE: the same crate in `core.wasm`; the PSK's HMAC and the storage KDF / AES-GCM: Web Crypto |
| vectors | `pqc/tests/vectors_v4.json`, `net/tests/vectors_v4.json` (`net/tests/vectors.rs`) | `web/tests/net_unit.mjs` |
| interop | `net/tests/interop.mjs` (both, every pairing) | |
| sync messages (§12) | `core/src/wire.rs`, `sync/src/machine.rs` | the same Rust code in `core.wasm` (`wasm/src/sync.rs`, driven by `web/js/1c-sync.js`) |

Notation: `‖` concatenation; integers are big-endian; `u8/u32/u64` unsigned; `HMAC(k, m)` is
HMAC-SHA384; `SHA384(…)` of the concatenation; `hex` lowercase. Strings are UTF-8.
`HKDF(salt, ikm, info, n)` is HKDF-SHA384 (RFC 5869) with `n` bytes of output; a missing salt is
the empty salt. HPKE is RFC 9180 with the suite named where it is used: KEM `0x0042` (ML-KEM-1024,
draft-ietf-hpke-pq: `enc` is the ML-KEM ciphertext, the shared secret is ML-KEM's), KDF `0x0002`
(HKDF-SHA384), AEAD `0x0002` (AES-256-GCM) or `0xFFFF` (export-only).

---

## 1. Relay

The relay forwards opaque frames between connections in a room. It stores nothing, reads
nothing (every frame it carries is authenticated end to end, almost all of it encrypted), and
logs nothing.

### 1.1 Endpoints

| request | answer |
|---|---|
| `GET /health` | `200 {"ok":true,"service":"gleanash-relay","protocol":1}` |
| `GET /v1/room/<room>?id=<id>&inst=<inst>` with `Upgrade: websocket` | WebSocket, see below |
| anything else | 404; a room URL without upgrade: 426; bad `id`/`inst`: 400; disallowed `Origin`: 403 |

- `room`: 32 lowercase hex characters (§2). One Durable Object per room.
- `id`: the connection's address in the room, `[A-Za-z0-9_-]{1,32}`. Library rooms use the
  peer id of §2.3; pairing rooms a random `p` + 16 hex.
- `inst`: `[A-Za-z0-9_-]{1,64}`, identifies one running copy (see §1.4).
- `Origin`: absent (native clients) is always allowed. Present (browsers) must be listed in
  `ALLOWED_ORIGINS` (comma-separated exact origins, or `*`). This only stops other web sites
  from using the relay through visitors' browsers; it is not authentication.

### 1.2 Messages

Relay → client, **text** (JSON):

| message | when |
|---|---|
| `{"t":"welcome","you":id,"peers":[ids]}` | first message after admission; `peers` = the other admitted ids |
| `{"t":"join","peer":id}` | another connection was admitted |
| `{"t":"leave","peer":id}` | the last connection of `id` closed |
| `{"t":"gone","peer":id}` | a frame was addressed to an id not in the room (it was dropped) |
| `{"t":"dup"}` | refused: the id is live from another instance (followed by close 4001) |
| `{"t":"error","why":…}` | `"too big"` (dropped, connection stays), `"room full"` (then close 4008), `"rate"` (close 4029), `"daily cap"` (close 4030; the room passed `DAILY_BYTES`), `"daily messages"` (close 4030; the room passed `DAILY_MESSAGES`), `"blob cap"` (the message is dropped, then close 4031), `"text frames are not forwarded"` |

Client → relay, **text**: only `"ping"`, answered `"pong"` by the runtime without waking the
Durable Object (WebSocket Hibernation auto-response). Clients send it every 20 s.

Binary, both ways — the only thing peers send each other:

```
client → relay:  u8 n ‖ to-id (n bytes) ‖ payload
relay → client:  u8 n ‖ from-id (n bytes) ‖ payload       (from = the sender's admitted id)
```

The relay sets `from`; a peer cannot claim another id. Payloads are the frames of §3–§4.

### 1.3 Limits (defaults; `wrangler.toml` `[vars]`)

| limit | default | effect |
|---|---|---|
| connections per room | 16 | the 17th gets `error room full`, close 4008 |
| message size | 262144 bytes **including** the routing header | larger: `error too big`, dropped. The desktop drops the connection on a message from a relay over 262144 + 64 bytes (the sender's id replaces the recipient's) |
| per-connection rate | 300 messages/s, burst 600 (token bucket) | `error rate`, close 4029 |
| per-room bytes per UTC day | 8 GiB | `error daily cap`, close 4030 |
| per-room incoming messages per UTC day | 200000 (`DAILY_MESSAGES`); every frame that reaches the object counts, the auto-answered `ping` does not | `error daily messages`, close 4030 (the same code as the byte cap, so clients need nothing new) |
| sealed BLOB stream offset | 10 MiB (`BLOB_CAP`) | a BLOB frame (also inside BATCH) with `offset + payload > BLOB_CAP` is not forwarded; `error blob cap`, close 4031. Media-blind: the relay sees only the plaintext BLOB header, not the item, MIME or plaintext size |
| stale connection | 60 s without message or ping | may be replaced by another instance of the same id |

The daily caps (bytes and messages) and the rate buckets live in the Durable Object's memory: they reset when the
room hibernates or is evicted (a soft cap, accepted as such).

### 1.4 Same id twice

When a connection with an existing `id` arrives:

| existing connection | outcome |
|---|---|
| same `inst` | old socket closed 4000 "replaced"; newcomer admitted (a reconnect) |
| other `inst`, silent > 60 s | old socket closed 4002 "stale"; newcomer admitted |
| other `inst`, live | **newcomer refused**: `{"t":"dup"}`, close 4001. The earlier device keeps its id; the later one must take a new device id (§2.6-3) |

A copy that restarts after a crash must therefore reuse its `inst`, or it may be taken for a
duplicate while its old socket lingers. The desktop keeps one random `inst` per library
folder per machine, outside the library folder (`%APPDATA%\Gleanash\sync\<path hash>.json`,
so a copied folder gets a different one); the PWA keeps it in IndexedDB.

Note: workerd sends the close frame for refused sockets promptly, but some clients (Node's
WebSocket) report the close only when TCP closes, which can take long. Clients act on the
`dup` / `room full` notice itself and close their side.

### 1.5 Close codes and client reaction

| code | client does |
|---|---|
| 4000 | a newer connection of this same instance took the id over: leave it the id for `replaced_wait` (5 min), then reconnect under the same id and instance; twice as long after each further 4000 (10, 20, then 30 min = `replaced_max`), each ±25 % jitter; reset after twice `replaced_max` (1 h) connected (below). In an older epoch's room: as for 4001 below |
| 4002 | (only ever seen by an already dead socket) |
| 4001 | stop; report "duplicate"; reconnect only with a new device id. In an older epoch's room (§12.7): reconnect under a random id and instance, the device id unchanged (below) |
| 4008 | the room is full: reconnect after `reconnect_max` (30 s), then 2 × as long after each further 4008 (60, 120, 240, then 300 s = `room_full_max`), each ±25 % jitter; reset after 10 s connected. A device that comes to the front (web: the page becomes visible) tries at once and keeps its place in the doubling. The app says why it is offline (below) |
| 4029 | normal backoff |
| 4030 | the room passed its daily limit: reconnect after 10 × `reconnect_max`, ±25 % jitter (a whole room is closed at once, so its devices must not come back at the same moment). The app says why it is offline (below) |
| 4031 | a BLOB frame crossed the relay's hard cap: do not retry it on the tunnel; back off and wait for a direct path (10 × `reconnect_max`, no jitter) |
| 4400 | a malformed binary frame (a client bug): normal backoff |
| other / network error | backoff: 0.5 s doubling to 30 s, ±25 % jitter, reset after 10 s connected |

Nothing received from the relay for 50 s (pings included): reconnect.

**An older epoch's room.** The relay does not authenticate a connection, and whoever
still holds that epoch's key (a removed device) knows the room and, from its sessions, the ids
and `inst` of the others. By connecting under them it gets a device refused (4001) or replaced
(4000), and a device kept out of the room cannot hand the new key to one that was offline. The
connection of a lingering engine carries no replica, so its id means nothing there: after 4001
or 4000 it comes back under a random `id` (16 base64url characters, like §2.3) and a random
`inst`, after 0.5 s doubling to 30 s (reset after 10 s connected). This does not stop such a
device from filling the room (4008) or using up its daily limits (4030). The current room is as
above: a device that was offline when the key changed takes a 4001 there as a second copy,
rotates its device id and connects again.

**Replaced in the current room.** For a device that was offline when the key changed,
the room the removed device knows is still its current one, so it can be replaced (4000) there.
The wait keeps that from stopping the device for good: the relay always admits the same
instance, so it gets its id back. It does not keep out a removed device that takes the id over
again each time. Two copies that really share an id and instance take it from each other at most
once per wait, so twice an hour once the waits have grown; there is no limit on the number of
tries. The wait is long and the reset rule is not the usual 10 s for this reason: each copy
holds the id for as long as the other waits. A new transport (an app or sync restart; web: the
page becomes visible or goes online while the relay is down) connects at once and starts over.

**Saying why.** After a 4008 (or the `error room full` notice) or a 4030 the app does not wait for its generic "cannot reach the relay" notice (web: 30 s; desktop: 30 minutes). It says at once: 4008 "too many devices are connected at once (up to 16)…", 4030 "this library reached today's relay usage limit; it reconnects at *next 00:00 UTC in the device's local time*". The transport reports the last close code (web: the `relay` event's `code`, and `st.relayClose` of the sync status; Rust: `RelayInfo::cap`, `PeerStatus::relay_cap`, the `sync` event's `relay_cap`). A `welcome` ends the 4008 notice. A 4030 ends when a connection has stayed welcomed for 10 s, because the relay says `welcome` first and counts the first message afterwards. Any other close ends either.

---

## 2. Keys

### 2.1 Library room and PSK

```
room = hex( HKDF("gleanash v4 room salt", DK, "gleanash v4 room", 48)[0..16] )      32 hex characters
PSK  = HKDF("gleanash v4 peer salt", DK, "gleanash v4 peer", 48)                    48 bytes
```

DK is the library data key (32 bytes). The relay learns `room`, which does not reveal DK.

**Browser and the non-extractable DK.** The PWA holds DK as a non-extractable AES-GCM
`CryptoKey`; nothing can be derived from it afterwards (Web Crypto has no AES→HKDF path).
Therefore `HNet.secretsFromDk(rawDk)` must be called once while the raw bytes exist — when
`wrapped_dk` is unwrapped at login or right after pairing (`HCrypto.unwrapDk` has them for a
moment) — and its result `{ room, psk }` kept (IndexedDB can store the `CryptoKey`). The PSK is
imported as a **non-extractable HMAC-SHA384 key**: every use of the PSK in this protocol is an
HMAC (the INIT tag, the per-session HPKE psk `psk_hs` of §3.1, peer ids), which is why §3 is built that way.
The raw PSK never stays in JavaScript memory.

### 2.2 Session keys

See §3.4.

### 2.3 Peer id in a library room

```
id = base64url_nopad( HMAC(PSK, "gleanash devtag:" ‖ deviceId)[0..12] )      16 characters
```

Stable per device and library, so the relay can spot two live copies of one device (§1.4),
but it cannot recover the device id. Peers learn each other's device id only inside the
authenticated session (`open`, §6.1).

### 2.4 Pairing room and PSK

```
code      = 12 symbols of Crockford base32  0123456789ABCDEFGHJKMNPQRSTVWXYZ  (60 bits)
            shown as XXXX-XXXX-XXXX; input is normalized: upper case, spaces and dashes
            removed, O→0, I→1, L→1; anything else (incl. U) or a length ≠ 12 is rejected
K         = PBKDF2-HMAC-SHA384(password = code (ASCII), salt = "gleanash pair v4",
                               iterations = 200000, 48 bytes)
pair_room = hex( HKDF(-, K, "gleanash v4 pair room", 48)[0..16] )
pair_PSK  = HKDF(-, K, "gleanash v4 pair psk", 48)
```

Fresh codes: 12 random bytes, each `& 31` indexes the alphabet (unbiased).

### 2.5 Relay QR tag

A pairing link of a library that is not on the build relay carries the relay: `r`, and `m`, a tag
that only a holder of the library's PSK (§2.1) can make. The maker uses the PSK of the current
generation; a reader checks `m` against every generation it holds (see "Relay link" below).

```
r  = canonical form of the library's relay address:
       trim; scheme and host (authority) in lower case; trailing "/" of the path removed;
       a "wss://" address without a path is just  host[:port];
       anything else (ws://, a path) stays the whole address;
       anything that is not ws:// or wss://, or has "@", spaces, "?" or "#", has no form
r_link = r with every byte except  A-Z a-z 0-9 - . _ ~ :  written as %XX (upper-case hex)
m  = base64url_nopad( HMAC-SHA384(PSK, "gleanash v4 relay qr" ‖ 0x00 ‖ r)[0..9] )      12 characters
link = <web origin>/#j=<code 12>[&r=<r_link>&m=<m>]
```

`r` and `m` come together and only when the library's relay is not the build relay (compared
as canonical forms; the web app and the desktop of one build share it), so the link of a
library on the build relay is byte for byte the link without them. A reader puts `wss://` in
front of a bare `r`, and accepts `r` only with a `m` of 12 base64url characters. The label
separates this HMAC's input from the other uses of the PSK (INIT tag, `psk_hs`, §2.3). 72 bits
cannot be guessed online (a device checks one tag per scan) and offline checking needs the PSK.
The check uses the library's PSK, once for each generation held (`HNet.relayQrOk`, `keys::relay_qr_ok`); a new device
has none until the library password has unwrapped DK, so it checks right then (§9 step 6).
Test vectors: `net/tests/vectors_v4.json` (`relay_qr`, `link_extra`), asserted by
`cargo test -p gleanash-net --test vectors` and `node web/tests/net_unit.mjs` (§11).

**Relay link.** The desktop's sync settings also
show the library's own relay as a link without `j`, always with `r` (even when it is the build relay:
the reader may be on another one):

```
relay_link = <web origin>/#r=<r_link>&m=<m>          (the relay QR, and the text behind "Copy link")
```

`m` is made with the PSK of the current generation. A reader accepts `#r=…&m=…` and a pairing link
`#j=<code>&r=…&m=…` alike (the code is ignored) and checks `m` against the PSK of **every key
generation it holds**: Gleanash Go (`relayAcceptQr`: scan in the app, or the link opened in the same
browser) and the desktop's relay field (`Session::relay_from_field`: the pasted text, trimmed; a `#`
in it makes it a link). A link without `r` or `m`, or whose `m` fits no generation, is refused
("This link is not from this library"); nothing else changes. Go then sets `meta.relay = r` and
connects there at once, never goes back to the old address (if `r` says nothing for 30 s it tells the
person once), and does not write the library record; the record's state at that moment is kept
(`meta.relay_qr = <relay>|<stamp>`) so that a merge that still brings the old address does not take
the page back, while any later change of the record is followed as always. The desktop takes `r`
through the usual path (clean, pre-check, record). Tests: `relaymove::tests::relay_links_are_read_and_checked`,
`control::tests::settings_carry_the_relay_link_and_take_one`, `sync_tests::live_relay_link`,
`web/tests/relay_rescue.mjs`.

---

## 3. Handshake

Three plaintext frames between two ids in a room, carried by the relay (or the DataChannel if
the relay is down and a direct path exists). `room16` = the 16 room bytes; `id_i`, `id_r` =
the initiator's and responder's relay ids as the relay states them; `lp(s)` = `u8 len ‖ bytes`.

```
INIT  01 ‖ ver=04 ‖ sid_i(16) ‖ ek_i(1568) ‖ mac1(48)                                  1634 bytes
RESP  02 ‖ ver=04 ‖ sid_i(16) ‖ sid_r(16) ‖ enc(1568) ‖ mac2(48)                       1650 bytes
FIN   03 ‖ sid_i(16) ‖ sid_r(16) ‖ mac3(48)                                             81 bytes
```

`sid_i`, `sid_r`: 16 random bytes; `ek_i`: the initiator's ephemeral ML-KEM-1024 encapsulation key
(FIPS 203, from a fresh 64-byte seed `d ‖ z`); `enc`: the responder's HPKE `Encap` to `ek_i`, i.e.
the ML-KEM-1024 ciphertext (fresh 32-byte randomness `m`). Neither side keeps an ephemeral secret
past the attempt.

### 3.1 Transcript and key schedule

```
th1      = SHA384( "gleanash hs1 v4" ‖ room16 ‖ lp(id_i) ‖ lp(id_r) ‖ sid_i ‖ ek_i )
mac1     = HMAC(PSK, "gleanash hs init v4" ‖ th1)
psk_hs   = HMAC(PSK, "gleanash v4 session psk" ‖ th1)   never sent
(enc, ss) = Encap(ek_i) with m        responder; the initiator gets ss = Decap(enc, seed)
th2      = SHA384( "gleanash hs2 v4" ‖ th1 ‖ sid_r ‖ enc )
ctx      = KeySchedule(mode_psk, ss, info = "gleanash hs v4" ‖ th1 ‖ sid_r,
                       psk = psk_hs, psk_id = "gleanash v4 psk")
           HPKE suite (0x0042, 0x0002, 0xFFFF): export-only, no AEAD key
X(l, n)  = ctx.Export(l ‖ th2, n)
k_i2r    = X("gleanash v4 i2r", 32)     initiator → responder AES-256-GCM key
k_r2i    = X("gleanash v4 r2i", 32)     responder → initiator
c_i      = X("gleanash v4 conf i", 48)
c_r      = X("gleanash v4 conf r", 48)
mac2     = HMAC(c_r, "gleanash hs resp v4" ‖ th2)
mac3     = HMAC(c_i, "gleanash hs fin v4" ‖ th2)
sid      = th2[0..16]              session id (resumption, §6.2)
tag      = th2[0..4]               carried in every session frame
```

The KEM secret, the PSK and both transcripts reach every key: changing any one changes all four
(`pqc/src/handshake.rs` `derive_depends_on_each_input_independently`, `the_kem_contributes`).
`psk_hs` is computed from `th1` (not `th2`) because HPKE takes the psk before `Encap`. The browser
computes `mac1` and `psk_hs` with its non-extractable PSK key and hands `psk_hs` to `core.wasm`.
`lp` refuses ids over 255 bytes (relay ids are at most 32).

### 3.2 Processing

- **Responder** gets INIT from `id_i` (relay-asserted): checks length, `ver`, recomputes `th1`
  with `(id_i, own id)` and checks `mac1` (constant time). Fails → drop, count an
  authentication failure (reported to the app, rate-limited). Otherwise answers RESP and waits
  for FIN (at most `handshake_max`, 30 s).
- **Initiator** gets RESP: must echo its pending `sid_i` (else ignored as stale); computes the
  keys, checks `mac2`. The session is up on its side; it sends FIN, then its `open` (§6.1).
- **Responder** gets FIN: `sid_i`, `sid_r` must match, checks `mac3`. Session up; sends `open`.

What is authenticated when: after `mac1`, the responder knows the INIT came from a holder of
the PSK *at some time* (it may be a replay). After `mac2`, the initiator knows the responder
holds the PSK and computed the shared secret of this attempt (key confirmation; a fresh
session). After `mac3`, the responder knows the same about the initiator — a replayed INIT can
never be finished, because finishing requires the ML-KEM seed behind `ek_i`. Forward secrecy: the
session keys depend on the ephemeral ML-KEM exchange; a later leak of DK does not open recorded
sessions (ProVerif P3), and a broken ML-KEM alone does not either, as long as the PSK is safe
(P5). A broken ML-KEM together with a leaked DK does open recorded sessions: only a hybrid with
ECDH would cover that case, and v4 has no hybrid (docs/PQC_DESIGN.md; `verify/notes/protocol-pv.md`).

Reflection and misdirection: both ids are inside `th1`, so an INIT reflected back to its sender,
or shown to a third id, fails `mac1`. Frames whose relay `from` equals one's own id are ignored.
Direction-specific keys make a frame unusable in the other direction.

### 3.3 Who initiates

- On `welcome`, a client initiates to every listed peer it has no session with.
- On `join`, the existing members wait `join_wait` (2 s) for the newcomer's INIT, then initiate
  themselves if it did not come.
- **Simultaneous INITs:** if a client with a pending INIT to X receives INIT from X, the side
  with the lexicographically (bytewise) **smaller id stays initiator** and ignores the other's
  INIT; the larger id drops its own attempt and responds.
- No RESP within `handshake` (3 s): retry with a new `sid_i` and key pairs, doubling to 30 s,
  while the peer is in the room (or reachable directly).
- A session frame with an unknown tag (§4) is answered with `RESET` (≤ 1 per second per
  peer); a peer receiving `RESET` for its current session starts a new handshake (the old
  session is then resumed, §6.2). `RESET` is unauthenticated: forging it only causes a
  re-handshake without loss.

---

## 4. Session frames

After the handshake every frame carries the session `tag`. AES-256-GCM, key per direction,
96-bit nonce = `u32 stream ‖ u64 counter`:

```
DATA   10 ‖ tag(4) ‖ seq(8) ‖ AES-GCM(k, nonce=00000001‖seq, aad=first 13 bytes, plain) ‖ gcmtag(16)
BLOB   11 ‖ tag(4) ‖ seq(8) ‖ stream(4) ‖ offset(8) ‖ gmac(16) ‖ payload
       gmac = AES-GCM(k, nonce=00000001‖seq, aad = first 25 bytes ‖ payload, plaintext = empty)
ACK    12 ‖ tag(4) ‖ actr(8) ‖ AES-GCM(k, nonce=00000002‖actr, aad=first 13 bytes, upto(8) ‖ flags(1)) ‖ gcmtag(16)
RESET  04 ‖ tag(4)                                          plaintext
BATCH  05 ‖ ( u32 len ‖ frame )*                             plaintext wrapper, tunnel only
```

- **DATA and BLOB share one sequence space** (`seq` from 0 per direction per session): one
  reliable ordered stream (§5). Nonces never repeat under a key: a retransmission resends the
  identical bytes; ACKs use their own counter and prefix.
- **Blob payloads are not encrypted again** (they are already sealed with the item's file key)
  but are authenticated: the GMAC covers session (tag, key), position (`seq`),
  `stream` and `offset` and every payload byte, so the relay cannot inject, replay, reorder,
  move or alter chunks, and a corrupted chunk is detected immediately, not only when the whole
  file fails GCM. Cost measured in Edge: 0.07 ms per 64 KiB frame.
- Sizes: DATA plaintext ≤ 65536 bytes (1 flag byte + ≤ 65535 body bytes), blob payload ≤ 65536
  bytes (64 KB on both paths; the 256 KiB DataChannel / relay limit includes
  headers).
- **BATCH** packs several frames (each ≤ 30 KiB) into one relay message of ≤ 60 KiB; a batch
  never nests. Only on the tunnel, where the relay handles and bills per message: 10,000 small
  messages went from 3.4 s to 31 ms locally. A single frame is sent unwrapped.

DATA plaintext: `flags ‖ body`. `flags & 0x80` = MORE (another fragment of the same message
follows); `flags & 0x0f` = kind: `0` application message (JSON of the app's `Msg`, §12), `1`
control (JSON, §6). Bodies larger than 65535 bytes are split into consecutive fragments; the
receiver joins fragments per kind (limit 64 MiB per message, then the message is dropped).

---

## 5. Reliable stream and flow control

Per session and direction:

- **Sender** assigns `seq` when a unit is sealed and keeps the sealed frame until it is
  acknowledged. **Window**: the bytes of unacknowledged frames never exceed `window` (8 MiB),
  except that one frame always fits into an empty window. This is the credit-based flow control
  the relay needs (a Durable Object has no backpressure): at most one window per direction is
  ever inside the relay.
- **Receiver** delivers `seq == next` and then any buffered successors; buffers `seq > next`
  up to 2 × window bytes (beyond: dropped, the sender resends); drops `seq < next` and seqs
  already buffered (duplicates, replays) — checked from the header before decrypting.
  A frame that fails authentication is dropped and counted.
- **ACK** `upto` = every seq below it was delivered (cumulative). Sent when ≥ 1 MiB was
  delivered since the last ACK, or 20 ms after the first unacknowledged delivery, or on the next timer tick (≤ 50 ms)
  after a duplicate arrived (the sender is resending). The sender accepts an ACK only with
  `actr` greater than every ACK seen before (replay protection) and `upto ≤` its next seq;
  it frees frames below `upto`.
- ACK flags: `1` PING (please answer with an ACK; keep-alive probe), `2` HOLD (the receiving
  application is behind: this ACK repeats the previous `upto` and releases nothing). While the
  app is behind by more than a window (Rust: undelivered event bytes > window; browser: an event
  handler's promise pending > 1 s), the receiver withholds normal ACKs and sends a HOLD ACK
  about once a second. End-to-end backpressure: the sender stalls at its window.
- **Retransmission**: (1) on every path change, all unacknowledged frames are resent on the new
  path (§7.3); (2) on relay reconnect (or when the peer re-joins the relay) while on the tunnel;
  (3) if no ACK advanced `upto` for `rto` (4 s) and the peer is not holding, all
  unacknowledged frames are resent. The receiver's dedup makes every resend harmless.
- **Order of sending**: resent units of a resumed session, then control messages, then
  application messages, then blob chunks. Hence application messages are in order among
  themselves and blob chunks among themselves, but **a message may overtake blob chunks
  queued before it** (it is not stuck behind a window of file data). Use offsets, not order
  relative to messages, for blobs.

Blob send backpressure (API): a sender may have at most `window` bytes of blob payload
accepted and not yet acknowledged per peer; `send_blob`/`sendBlob` waits (or fails with
`WouldBlock`) beyond that.

---

## 6. Control messages and session life

Control messages are DATA frames of kind 1, JSON objects with a `"c"` field.

| `c` | fields | meaning |
|---|---|---|
| `open` | `proto` (1), `dev` (device id), `kind` (`desktop`/`ios`/`web`), `inst`, `prev`: `null` or `{"sid": hex, "upto": n}` | first frame (seq 0) of every session, both directions |
| `bye` | | orderly shutdown; the peer is down at once |
| `sdp` | `type` (`offer`/`answer`), `sdp` | WebRTC signalling (§7) |
| `cand` | `cand` (an `a=candidate` value or `""` = end), `mid` | trickled ICE candidate |
| `rtc_close` | | the sender closed (or refuses) the direct path; fall back and retry later |

Unknown `c` values are ignored (forward compatibility).

### 6.1 Session start

Each side sends `open` right after the handshake completes on its side, then holds its
application queue until the peer's `open` arrived (control frames may flow). The peer's
device id and kind come only from `open`, i.e. authenticated.

### 6.2 Replacing a session (resumption)

A new handshake can replace a working session (the peer lost it: `RESET`; both re-handshake
after a long relay outage; the peer restarted). The replaced session becomes `prev`; frames of
`prev` arriving afterwards are ignored. `open.prev` names it: `sid` and `upto` = how far the
sender of `open` had delivered the peer's frames of that session.

On receiving the peer's `open`:

- `prev.sid` equals my own `prev` session's sid and the peer was up → **resumed**: my
  unacknowledged units of the old session with seq ≥ `upto` are re-sealed into the new session
  ahead of everything else. No event for the application; nothing lost, nothing duplicated.
- otherwise → a **fresh** connection: if the peer was up, the application gets `PeerDown`
  ("peer restarted") — everything unacknowledged is dropped — then `PeerUp`.

### 6.3 PeerUp / PeerDown (API contract)

Between `PeerUp` and `PeerDown`, messages and blob chunks to and from that peer are delivered
exactly once and in order (per class, §5), whatever happens to the paths, the relay
connection, or the session underneath. `PeerDown` comes from: `bye`; the peer left the relay
and has no direct path for `leave_grace` (5 s); nothing received from it for `peer_timeout`
(30 s); a fresh `open` while it was up. After `PeerDown` anything in flight is lost: the next
`PeerUp` is a new start (the sync layer sends `hello` again, resumes blobs at the receiver's
offset; §12).

---

## 7. Direct path (WebRTC)

### 7.1 Setup

- After both `open`s, the peer with the **smaller id offers** (if direct paths are allowed):
  one DataChannel, label `gleanash`, ordered, reliable.
- `sdp` and `cand` travel inside the session (encrypted, authenticated, ordered), so the DTLS
  certificate fingerprints in the SDP are authenticated by the handshake and no third party can
  splice itself into the DTLS connection.
- Candidates: host (and server-reflexive with STUN, `stun.cloudflare.com:3478` by default,
  configurable; no TURN — the relay is the fallback). The desktop puts its candidates into the
  SDP; browsers trickle `cand` messages. Browser host candidates are mDNS names
  (`<uuid>.local`) that str0m cannot resolve: it ignores them and learns the browser as a
  peer-reflexive candidate from the browser's checks (spike-verified).
- An answerer that does not allow direct paths answers `rtc_close`.
- No DataChannel open within `ice` (15 s): give up (`rtc_close`), retry after `direct_retry`
  (10 s), doubling up to 5 min. A new `offer` replaces any existing direct path.

### 7.2 Using it

When the DataChannel opens on a side, that side's path becomes **Direct** (event `Path`), and
new frames go there; the relay connection stays for presence, signalling and as fallback. Frames
from either path are accepted at any time; the stream (§5) puts them in order. Session frames
go unbatched on the DataChannel; backpressure: write only while the channel buffers < 2 MiB
(browser: resume on `bufferedamountlow` at 512 KiB).

### 7.3 Path changes without loss or duplication

- **Upgrade** (tunnel → direct): new frames go to the DataChannel; frames still in the relay
  arrive later on the other path; the receiver's reorder buffer and dedup merge both.
- **Downgrade** (direct → tunnel): on DataChannel close, ICE `disconnected`/`failed`, a peer's
  `rtc_close`, `set_direct(false)`, or a **stall** (frames unacknowledged for `rto` and nothing
  received on the DataChannel for `direct_stall`, 5 s — a path that silently stopped), the side
  closes the direct path, tells the peer (`rtc_close`), switches to the tunnel and resends every
  unacknowledged frame there.
- Each side switches on its own; there is no switch handshake, because correctness does not
  depend on both sides agreeing on the path.

The application sees `Path { peer, path }` events (and the path in `PeerUp`); the tunnel policy
for originals (decision 4) is applied by the sync layer from them (§12.5).

---

## 8. Liveness and timers

| timer | default | |
|---|---|---|
| relay connect (TCP + WebSocket) | 10 s | |
| relay keep-alive ping | 20 s | text `ping` → `pong` |
| relay dead | 50 s | nothing received → reconnect |
| reconnect backoff | 0.5 s → 30 s | ×2, ±25 % jitter; §1.5 |
| room-full wait (4008) | `reconnect_max` (30 s) → `room_full_max` (300 s) | ×2, ±25 % jitter, reset after 10 s connected; §1.5 |
| daily-limit wait (4030) | 10 × `reconnect_max` (300 s) | ±25 % jitter; §1.5 |
| handshake retry | 3 s → 30 s | ×2 |
| join wait | 2 s | §3.3 |
| leave grace | 5 s | §6.3 |
| peer timeout | 30 s | §6.3 |
| peer keep-alive | 10 s | ACK with PING when idle both ways |
| ACK delay / bytes | 20 ms / 1 MiB | §5 |
| rto | 4 s | §5 |
| ICE attempt | 15 s | §7.1 |
| direct retry | 10 s → 300 s | ×2 |
| direct stall | 5 s | §7.3 |
| STUN | 2.4 s | 3 tries |

All are injectable (Rust `Timeouts`, JS `timeouts`); the tests shorten several.

The reconnect cap (`reconnect_max`, which also sets the start of the 4008 wait and, ×10, the 4030/4031 wait) is 30 s in the library defaults (`net/src/lib.rs`, `web/js/net.js` `DEFAULT_TIMEOUTS`). The 4008 wait doubles from `reconnect_max` up to `room_full_max` (`roomFullMax` in JS), 300 s. The web app overrides `reconnect_max` per connection: the main sync in `web/js/1d-syncapp.js` (`syncConnect`) uses **10 s**, so its backoff caps at 10 s, its 4008 wait runs 10, 20, 40, 80, 160, 300 s (desktop: 30, 60, 120, 240, 300 s) and its 4030/4031 wait is 100 s. The linger connection in `web/js/1d-syncapp.js` (`syncConnectLinger`) uses 30 s. Changing a cap in code means changing these overrides, not only the table above.

---

## 9. Pairing

1. The existing device makes a code (§2.4), shows it (and the link `https://<pages>/#j=<code>`,
   plus `&r=<relay>&m=<tag>` when the library is not on the build relay, §2.5),
   joins `pair_room` with a random id, no direct path, and waits — at most **10 minutes**.
2. The new device normalizes the typed code, derives the same room and PSK and joins. The
   normal handshake (§3) runs with `pair_PSK`; both ids are random. It joins on the relay of
   the link's `r` (§2.5; a scanned QR or an opened link), else on the build relay, which is
   where a typed code goes (see "Rooms on two relays" below).
3. New device → `{"t":"pair_hello","kind":…,"name":…}` (labels for the UI, unverified).
4. Existing device → `{"t":"pair_bundle","lib":…,"relay":…,"salt":…,"iter":…,"wrapped_dk":…, …}`
   — the library id, the relay origin, the password stretch parameters and the data key
   **still wrapped by the library password**, plus optional extra fields (e.g. the sealed
   library name).
5. New device → `{"t":"pair_done"}`; existing device → `{"t":"pair_bye"}`; both leave.
6. The new device asks for the library password and unwraps DK locally (code = proximity,
   password = authority; both are needed), derives `room`/`PSK` (§2.1), makes its device id
   and joins the library room. When the link had `r`, it checks `m` (§2.5) with that PSK now
   and stops if it does not fit (nothing is stored). The library's relay it keeps is the
   bundle's `relay` (step 4: it came inside the authenticated session, so it beats `r`).

Rules on the existing device:

- **One use.** The first authenticated device that says `pair_hello` is served; any other gets
  `{"t":"pair_refused","why":"used"}`. After `pair_done` (or if the served device vanishes)
  the offer ends and the room is left; the code finds nobody afterwards.
- **Expiry.** 10 minutes from creation, then the room is left (`Expired`).
- **Failed authentications.** A wrong code leads to another room, so failures in the right
  room mean someone who knows the room id but not the PSK; after 5 the offer is withdrawn.
- The offer leaves the pairing room when it ends (used, expired, withdrawn, cancelled), so a
  wrong, expired or used code leads the new device into an **empty room**. The new device
  watches the relay's presence notices (`welcome` / `join` / `leave`, §1.2): when the room
  has been empty for **4 s** in a row (the grace lets an offering device arrive slightly
  after the new one), it gives up with `NoOffer` ("no device is offering this code").
  Someone present who never answers keeps the long wait: after 60 s without the bundle,
  `NotFound`. No word from the relay (not admitted yet, or down) does not count as empty.

**Rooms on two relays**. A library on a relay other than the
build relay is offered in **two** pairing rooms with the same code: one on the library's relay
(for a link, whose `r` leads there) and one on the build relay (for a typed code: a web app
without a link looks only there, as it has no other address to try). A setting of the
offering device turns the build-relay room off (`pair_build_relay`, default on); then a typed
code finds nobody (`NoOffer`) and only links and QR codes work. The rules above hold across
both rooms as one state: the first `pair_hello` in either room is the one served, a
`pair_hello` in the other room meanwhile (or after) gets `pair_refused` `used`, failed
authentications in either room count together, and the offer leaves both rooms when it ends. A
room whose relay does not answer is left out (the library relay's room must come up, or the
offer fails). The relay of the build relay's room sees one extra room id, IP and times for
those 10 minutes (§10).

Rate-limit considerations: guessing a code online means guessing the room (60 bits) and then
passing the handshake; each guess costs 200,000 PBKDF2 iterations and a relay connection
(per-connection rate limit, 16 connections per room). Offline, only the relay operator sees
pairing room ids; matching a room id needs 2⁶⁰ × 200,000 PBKDF2 steps within 10 minutes.
Whoever has the code (or watches the screen) can receive the bundle and then attack the
library password offline (as with the removed server, where `wrapped_dk` was downloadable
after login): the password must stay strong. The relay should additionally get a Cloudflare
rate-limiting rule on `/v1/room/` per IP (relay/README.md).

### 9.4 Membership in pairing

Additions to steps 3 and 4. Both sides require them: a device of another format is refused
(docs/PQC_DESIGN.md).

- `pair_hello` carries the new device's format and public keys first: `v: 4`, `sign` (its
  ML-DSA-87 public key, 2592 bytes) and `rk` (its recipient key, an ML-KEM-1024 encapsulation key,
  1568 bytes), standard base64 (`ident/`, `web/js/0-crypto.js`). A
  device makes its identity before it joins; its private keys never leave it.
- The offering device answers with `pair_bundle` plus:
  - `chain`: its own chain of cards as its epoch records it, followed by a new card for the
    new device's keys, certified **for the offering device's current epoch** (`cert_input`,
    signed with the offering device's key). **The offering device writes no member record.**
    The code alone must not make a member (every rekey wraps the next key to the recorded ones),
    and a `pair_hello` proves nothing but the code. The new device writes the member record
    (kind `m`) of that chain itself, sealed with the library key, once it has opened the library
    with the password; the others learn of it by syncing. A pairing that ends before that leaves
    nothing behind. A rekey issued before the record arrived does not list the new device, which
    then waits and is admitted like any device the rekey did not know (§12.7).
  - `docs`: every rekey and admission it holds, as a `DocSet` (§12.7): the documents name their
    cards by hash and the set carries every card once.
  - `path`: the epochs from epoch 0 to its current one. **No forward links** (`link.<epoch id>`
    values, `seal(DK_prev, link_aad, DK)`): one opens the next epoch to whoever holds the key
    before it, so a disconnected device that saw a code would get the current key without the
    password.
  - `ring`, only when the library's password bundle (`salt`, `iter`, `wrapped_dk`, and `e`, `eid`
    when its base epoch is not 0) is not of the offering device's current epoch, that is after a
    disconnection (a removal that changed the key) and until the password is set again: `{salt, iter, wrapped_dk, e, eid}`, the ring
    `DK₀ ‖ … ‖ DK_current` under the library password (the same sealing as a ring bundle,
    `core::member::keychain::ring_aad`). The offering device asks its user for the password
    before it shows the code, checks it against the library's bundle, and makes `ring` for that
    code only; it is stored nowhere. An offering device whose epoch moved after the code was
    shown has no `ring` for it and refuses.
  - The new device opens `ring` when there is one, else the bundle: its keys up to the last
    epoch of `path`. It keeps the library's bundle (not `ring`), and seals the forward links of
    its path itself from those keys, so the folder opens later with the password: the bundle,
    then each link of the path after its base. A base that is not on the path (a password set on
    a branch a device left by following another one, VERIFY_FINDINGS K1) starts at epoch 0
    instead: keep the ring's first key (`DK₀`, which every path shares), then open every link
    of the path (`core::member::keychain::unlock_plan` gives `start` and the links; a wrong
    password or a foreign bundle fails the AEAD of the first link). A link missing on the way
    is `KeyGap`: set the password again on a current device. The new device's store starts in
    the last epoch of `path` with the path's cuts and fingerprints (§12.7): its replica id
    carries that epoch's label.
- **Re-pairing** (a device that keeps its store, §13.5: back after the lingering ended, or a
  PC restored from a backup): `pair_hello` adds `repair: true`, the device's `chain` and
  `proof`. The code is not enough here, since a re-pair gets the key ring without the password:
  - `proof` = hex of `HMAC-SHA384(PSK₀, text)`, `PSK₀` the PSK of the library's epoch-0 key
    (§2.1; every device that ever held a key of the library has it).
  - `text` = `"gleanash repair v4\n"` ‖ compact JSON `{lib, room, offer, join, sign, rk, chain}`
    in this order (`core::member::repair_input`): the library id; the pairing room id; the
    offering and the new device's relay peer ids in it (random per attempt, bound into the
    handshake); the hello's `sign` and `rk`; the card hashes of `chain`. A proof is good for
    this session and these keys only. Vector: `net/tests/vectors_v4.json` `repair`.
  - A device stopped at a contested epoch (§12.7) offers no pairing, new or re-pair, until its
    user picked a side: which branch the new device would join is not settled. It refuses like
    any other failed check below.
  - The offering device admits the device only if all of these hold: the chain's last card has
    the hello's `sign` and `rk`; the proof matches (its own `room` and peer ids, whatever the
    hello says); the chain is certified from the root, or is one self-signed card (a restored
    backup, whose identity is new); and one of the two below.
    - The asking device is a member of the offering device's epoch **and `rk` is the recipient
      key recorded for it**. A member's name over another recipient key is refused: a card can be
      signed for an old epoch by a device that was a member then, a disconnected one too.
    - It is no member there, not a disconnected one, and, once the offering device is past
      epoch 0, its user turned on "connect an unknown device" for this code. A device is
      disconnected if a rekey on the offering device's path names it in `removed`, or branch
      choice (§12.7) ends in `removed` for a certified chain of it (added by a removed device,
      unknown to the issuer). Only the asking device counts: one that stayed keeps a removed
      introducer's card in its chain.
  - The answer is `pair_bundle` with `admit` (an `Admit`: the chain extended by a card for this
    epoch, the key ring of the path wrapped to the device's `rk` key, signed) and `docs`; no
    `path`. The device then follows (§12.7).
- What a disconnected device that still has an old key can do with a code it sees: nothing,
  except in three cases.
  1. Its user knows the library password, and it was not changed since: the code and the password
     add a new device, as for anyone (the screens say to change the password).
  2. The code is shown by a device that has not heard of the removal yet (it was off). That
     device certifies the new identity for the old epoch, and a member that meets it in that
     epoch's room admits it (§12.7).
  3. The code was shown with "connect an unknown device" turned on: a new identity cannot be
     told from a restored backup's.

  A device that, while still a member, got a card for a second identity of its own through a code
  is a malicious member, not a disconnected device.
- A `pair_hello` without `v: 4` or with keys of other sizes, or a re-pair that fails any of the
  above (one without `proof`, from an earlier version, too), is refused: `{"t":"pair_refused","why":"member"}` (the new
  device reports `Protocol`, not `Used`). A joiner refuses a bundle whose `lib` is not a
  current-format library id (`s` + 52 characters).

The desktop and `web/js/net.js` implement the transport part (`pairOffer({member})`: an
async function from the `pair_hello`, with `session` = `{room, offer, join}` as this side sees it,
to the fields to add; `pairJoin({hello})`: the fields to add to `pair_hello`, or a function of
`session` that returns them); the web app fills them (`web/js/1e-member.js` `memberPairOffer`,
`memberRepair`; the joiner in `6-boot.js`).

---

## 10. What the relay (and the network) can and cannot do

Sees: room ids, peer ids (pseudonyms, §2.3), instance ids, IP addresses, connect times, frame
sizes and timing, and the plaintext BLOB stream/offset used for the 10 MiB cap. Can: drop, delay, duplicate, reorder or replay frames, forge `RESET`, refuse
service — all of which end in retransmission, re-handshake, or `PeerDown`, never in accepted
forged or altered content. Cannot: read messages, signalling or device ids; inject or alter
messages or blob chunks; impersonate a device without the PSK; learn DK or the PSK from what it
sees; link a peer id to a device id.

---

## 11. Test vectors

Machine-readable: `pqc/tests/vectors_v4.json` (section `handshake`: every input, intermediate,
frame and key; asserted by `cargo test -p gleanash-pqc`) and `net/tests/vectors_v4.json` (the
session frames those keys produce; `cargo test -p gleanash-net --test vectors`); both asserted
by `node web/tests/net_unit.mjs`. Main values (hex):

```
DK              0707070707070707070707070707070707070707070707070707070707070707
room            6006f7ecbfe80db82abdf24e3ee7aa20
PSK             4c19dcef3cf34c2dffef6084264e72fb3dc3c2b2b8978ef9f6c079c9db8aab750bce48332d89a93707cbbea0f7b5f7f1
peer id of "device-A"   m-z61Wt7OHlkJKTY        (under the handshake vector's PSK)

relay QR tag, under the PSK above (`net/tests/vectors_v4.json`, `relay_qr`; more cases there)
  wss://gleanash-relay.myname.workers.dev  →  r = gleanash-relay.myname.workers.dev, m = 4QPAw7P9d4Fd
  wss://relay.example.com/room             →  r_link = wss:%2F%2Frelay.example.com%2Froom, m = ILXRm1vVA758

pairing code K7QM2XPA9RTD, 200000 iterations
pair room       b0fa93e1a0c1664e3741c0ae7deab514
pair PSK        6d888bd833540764e7a1a106423d67619db8f55ebd740fe55ae47f341bab5b0e2be0aed7a35dbb13d34a0a76b9bf7a88

handshake, initiator "alice", responder "bob" (fixed seeds in the file)
INIT 1634 bytes, RESP 1650 bytes (in the file)
FIN   03111111111111111111111111111111112222222222222222222222222222222244c6f744acb3dd946c73889361a59fbcada92a6a98de23579c09cf46012daeff49ad33c0d9c3959cb5eac38ef293f8ee
sid             9a68f70152ccc40230844af57b991e35      tag 9a68f701
k_i2r           4d96042b37d4c6abd2be9f60de00253c6a7cf929aefa00b3210b52191478b90f
k_r2i           42e28b7dea74104992224ef400c302afc8bb083de852694cd06188a9539f5c7f

initiator DATA seq 0, plaintext 00 ‖ {"t":"hello"}
      109a68f701000000000000000027cefba2f00cd85c87c6c9426afefd972d875379e3799ae96dc257f61db7
initiator BLOB seq 1, stream 7, offset 65536, payload "blob!"
      119a68f701000000000000000100000007000000000001000034e23fabcfd7a57c8344ac9c93cd814b626c6f6221
responder ACK actr 0, upto 2, flags 0
      129a68f70100000000000000004b1bd29d6c1dd1b0f6fdc39a22d30287a8417b29e8129954fe
```

The recipient wrap has its own section in `pqc/tests/vectors_v4.json` (`wrap`); NIST ACVP
ML-KEM-1024 / ML-DSA-87 cases are in `pqc/tests/data/`. `tools/pqc-xcheck` recomputes both
sections with Go's standard library (`crypto/hpke`).

---

## 12. Sync messages (application layer)

What devices of one library say to each other inside a session: DATA frames of kind 0, each one
JSON object with a `"t"` tag (`gleanash_core::wire::Msg`), and file bytes as BLOB frames (§4).
One implementation, `sync/src/machine.rs`, runs on both platforms (natively on the desktop, in
`core.wasm` in the browser).

JSON forms: a dot is `["<device id>", n]`; a vector is `{"<device id>": n, …}` (no zero
entries); a record is `{"id", "kind", "vers": [{"dot", "v": "<sealed>", "k"?: "<vault id>"}],
"tombs"?: [dot]}` with its **complete** version set; a listing entry is `{"id", "kind",
"vers": [dot], "tombs"?: [dot]}` (dots only, no payloads). The `kind` of a file is `"thumb"` or
`"original"`; a role is `"archive"` or `"cache"`. Unknown fields are ignored.

### 12.1 Messages

| `t` | fields | sent by → to | meaning |
|---|---|---|---|
| `hello` | `lib`, `device`, `v`, `h`, `digest`, `role`, `proto` (1), and optionally `epoch`, `linger`, `chain` (§12.7), `range` (§12.5), `heard` (§12.5) | both, on every `PeerUp`; again after a gap, a broken delta, a stall, a role change | my durable vector (every device's dots only as far as they are on my disk, not only my own: VERIFY_FINDINGS A1) and horizon, my checksum (`""` while anything I hold is not durable), my role. `v[your device id]` = how far I have seen your writes |
| `docs` | `rekeys`, `admits` (each omitted when empty) | both, after the hello and when the set grows | membership documents the receiver can use (§12.7) |
| `delta` | `seq` (0, 1, …), `records` | the side that has dots the other lacks | one piece of a delta (about 192 KiB of record JSON per piece) |
| `delta_end` | `for`, `vs`, `chunks` | same | the delta is complete: `chunks` pieces were sent; `for` = the vector it was made for, `vs` = the sender's vector |
| `ack` | `v`, `digest`, `hold` (ms, omitted when 0) | the receiver of a complete delta or full reconcile, **once it is durable**, to **every** connected peer (§12.2) | my durable vector and checksum after applying (the base of the next delta to me). `hold` > 0: I am taking a large catch-up from another peer; hold your deltas to me until an `ack` without `hold` or this long (§12.2). An older peer ignores `hold` |
| `full_req` | (none) | a side that wants the other's listing | "send me your listing" (§12.3) |
| `full` | `seq`, `entries` | a side sending its listing | one piece of a listing |
| `full_end` | `vs`, `hs`, `chunks`, `digest` (omitted when empty), `again` (omitted when false) | same | the listing is complete; `vs`, `hs` = the sender's vector and horizon; `digest` = the sender's checksum taken with the listing; `again`: sent only by older versions (an answer to a full reconcile that ended unequal); a current receiver takes such a listing as a repair (a union, §12.4), never as a join |
| `full_want` | `dots` (≤ 4,000; more is answered with `full_gone`) | the receiver of a listing | versions of the listing it has not seen and needs |
| `full_data` | `records`, `last` | the listing's sender | the wanted versions, as records carrying only those versions; `last: true` on the final piece of the answer to one `full_want` |
| `full_gone` | `dots` | the listing's sender | some wanted versions are no longer here |
| `blob_want` | `id`, `kind`, `offset`, `user` (omitted when false) | a device that lacks a file | send this file from `offset` (bytes already held from an earlier attempt); `user`: the user opened it (§12.5) |
| `blob_start` | `id`, `kind`, `stream`, `offset`, `total` | the holder, answering `blob_want` | bytes `offset..total` follow as BLOB frames of `stream` |
| `blob_none` | `id`, `kind`, `reason` | the holder, answering `blob_want` or ending a started stream | not sent: `"missing"` (not here, or a read failed), `"tunnel"` (the tunnel policy forbids it on the current path; ask again on a direct path), `"busy"` (too many requests; ask later) |
| `blob_range` | `id`, `kind`, `offset`, `len` | a device that lacks a file → a peer whose `hello` had `range: true`, on a direct path only | send only the sealed bytes `offset..offset+len` (`len` ≤ 2 MiB), apart from any whole-file stream (§12.5, range previews) |
| `blob_range_none` | `id`, `kind`, `offset`, `reason` | the holder, answering `blob_range` or ending a started range stream | not sent: `"missing"`, `"tunnel"` (the path is not direct, or became the tunnel), `"busy"` (4 range streams already), `"range"` (empty, longer than 2 MiB, or `offset` at or past the end of the file) |
| `blob_offer` | `ids` (≤ 2,000) | any device → each `archive` peer | "these originals are only on me" (held here, not acknowledged by an archive) |
| `who_has` | `ids` (≤ 2,000, may be empty) | a device with a local-only original or record → each peer that is not an `archive` and whose `hello` had `heard: true` | "which archives acknowledged these originals, as far as you heard?" (§12.5, hearsay; display only) |
| `held_by` | `acks` (`[{id, who, fk}]`), `v`, `epoch` (omitted at epoch 0) | the answer to `who_has` | the asked ids' verified archive acknowledgements the answering device knows (its own and those it heard, `who` = `m:<member>` or `d:<device>` as in §12.5) and the vector of the archives as it knows it, in its key epoch |
| `blob_have` | `id`, `kind`, `verified` (omitted when false), `fk` (omitted when empty) | the receiver of a file; an archive answering `blob_offer` | "I have it on disk"; `verified`: this copy opened with the item's file key, `fk` = that key's identity (`file_key_id`: hex of the first 16 bytes of SHA-256 of the key as the record holds it) (§12.5). Only a verified acknowledgment of an original from an archive, with `fk`, lets a device drop its copy, and only if its own record names that key. One without `fk` (older versions) lets nothing be dropped |
| `blob_data` | `id`, `kind`, `offset`, `total`, `data` | nobody | reserved: file bytes travel as BLOB frames; a receiver ignores it |
| `fetch_url` | `req`, `url`, `id` | a web app → a connected desktop | download this address and add it as item `id` |
| `fetch_url_done` | `req`, `error` (omitted on success) | the desktop | done, or why not (`"busy"`, `"this device cannot fetch web addresses"`, the download error) |

### 12.2 Hello, deltas and acks

- Both sides send `hello` when the session comes up. A `hello` for another library makes the
  receiver ignore that peer. A `hello` whose `v` shows more of the receiver's own device id than
  it issued means the receiver's store was rolled back or copied: it takes a new device id at
  once and reconnects under it.
- Deltas are sent against the sender's belief of the receiver's vector: the last vector the
  receiver showed (`hello`, `ack`, the `vs` of its own deltas) joined with everything sent to it
  since. They are pipelined, not stop-and-wait; the session's ordering makes `for` hold. A local
  commit is sent at once; after applying a peer's delta a device sends deltas to every peer after
  100–300 ms of jitter, skipped when an `ack` or delta raised its belief meanwhile.
- **Acks go to everyone, once durable** (VERIFY_FINDINGS A1, F1). A device acknowledges what it
  applied only when it is on disk (the desktop asks its store to fsync at once and acks when the
  fsync returned; the browser journals before any action leaves), and it sends that `ack` to
  every connected peer, not only to the sender. So an `ack` (and a `hello`) never claims what a
  power cut could take back, and the other peers learn at once that this device has the change:
  their jittered forward to it comes out empty and is skipped. A change made on one of n
  connected devices then crosses n−1 links as payload (each other device gets it once), plus
  small acks, instead of up to n(n−1)/2 payload transfers.
- **Catch-up (F2).** A first delta to a peer (right after its `hello`) of 2,000 records or more
  is a catch-up. A sender on a direct path sends it after a random 0–300 ms; others wait
  1.5 s more. When the first piece of a catch-up arrives, the receiver sends every other peer an
  `ack` with `hold` (20 s, renewed while it lasts): they hold their deltas to it. Once the
  catch-up is applied, its plain `ack` (to everyone) shows the others what is left, usually
  nothing. A second catch-up that still comes (an older peer, or a race) is dropped piece by piece,
  so a receiver holds at most one in memory; it says `hello` to that peer again afterwards, which
  then sends only what is still missing. Senders must not rely on this: it only avoids
  sending the library n times.
- **Limits (preconditions of progress, not enforced against hostile peers, VERIFY_FINDINGS D3):**
  a delta or listing must be smaller than 1 GiB as the receiver assembles it; a bigger one ends
  sync with that peer for the session with an error (it is not asked for again, since it would
  come back as big). A piece must arrive within 60 s of the previous one, else the transfer
  starts over (a link slower than about 3 KB/s never finishes). A second `hello` within 2 s of
  the previous one to the same peer is not sent (the gap or broken delta that asked for it does
  not happen between honest peers: `EngineProgress.lean` `no_gap`).
- The receiver collects `delta` pieces and applies them only together, at `delta_end`, when
  exactly `chunks` pieces numbered `0 … chunks-1` arrived. Missing or repeated pieces, or a delta
  whose `for` the receiver's vector does not cover (a gap), are dropped and answered with a new
  `hello` (at most one every 2 s per peer). Applied deltas are acknowledged with `ack` (above).
- An empty delta (no records, and the sender's vector not ahead of its belief) is not sent.

### 12.3 Full reconcile

```
A (its horizon not covered by B's vector)      B
  full (seq 0) … full (seq n-1), full_end ───────▶   sent unasked, instead of a delta
                                        ◀─────── full_want {dots}        × k  (≤ 4,000 dots each)
  full_data … full_data {last: true}    ───────▶   one answer per full_want (or full_gone)
                                                    listing + fetched versions applied as one unit
                                        ◀─────── ack {v, digest}
```

- **Who starts:** the side whose delta for the peer cannot be made (`NeedFull`: the peer's
  vector does not cover the sender's tomb horizon) sends its listing **without being asked**,
  and sends no deltas to that peer until an `ack` covers the listing's `vs`.
- **`full_req`** asks the other side to send its listing. It is sent (a) by a side that sees
  equal vectors with a different checksum in a `hello` or `ack` (every time, bounded by a
  back-off, §12.4), and (b) by the receiver of a listing after a `full_gone`, or when versions it
  needed were missing at apply time. The receiver of `full_req` answers with its listing as above.
- If the listing names no version the receiver lacks, it applies at once (no `full_want`). A
  listing or a pending answer without progress for 60 s is dropped and the peers start again with
  `hello`.

### 12.4 Checksums

Equal vectors must come with equal checksums (`digest` in `hello` and `ack`; empty = not
offered).

- **Repair.** Every time a device sees a mismatch in a `hello` or `ack`, it asks for the peer's
  listing (`full_req`) unless a repair with that peer is under way; per peer the first repair
  starts at once, each further one waits a back-off of 2 s doubling to 10 minutes.
- **A repair at equal vectors is a union** (VERIFY_FINDINGS A7, `EngineDigest.lean`
  `Y4.again_drops`). A listing whose `vs` equals the receiver's whole vector is never applied as
  a join (at equal vectors a join can only drop versions one side lost). Instead the receiver
  asks with `full_want` for the versions the listing names that it covers but does not hold
  (lost here) and takes them back as they are (`Replica::restore_lost`, journaled as one unit),
  dropping nothing; it then acks. Lacking nothing, it does nothing: if it holds versions the
  sender lacks, the sender repairs itself the same way from this side's listing when it sees the
  mismatch. The same happens at the end of a full reconcile that ended with the listing's vector
  and another checksum. That last check needs the checksum, which a device shows only once
  everything it holds is durable (`hello`: `""` while anything is not; VERIFY_FINDINGS A1): a desktop store has just applied the listing and
  has not fsynced it, so it usually skips the check there; the same mismatch is then found by the
  next `hello`/`ack` comparison (after the fsync) and its repair.
- **A repair can bring back what was replaced or deleted**. At equal vectors a version
  the listing names, that the receiver covers and does not hold, is taken to be lost here. A
  version that a later write replaced, or whose record was deleted, is not held either, and
  nothing tells the two apart (a version carries no causal context, a tomb only its own dot). So
  when a damaged peer lost the newest write of a record (its vector covers the write, its content
  does not) and still lists the old version, the healthy side takes that old version back: it
  shows up as a sibling next to the newer one, or the deleted record is live again (the person
  resolves the sibling or deletes the record once more). Both sides end equal. Kept on purpose:
  the other answer, leaving it, drops the only copy of a version that really was lost, and
  invariant 7 says a repair never drops versions. Nothing is lost by it, and it needs the damage
  first. A dot keeps one content (U1), so only versions come back, never another content under a dot.
- If both sides then hold exactly the same versions and the checksums still differ, the same
  versions have different contents somewhere (a dot with two contents, damage, a bug): the peer
  is reported as **diverged** to the user (`Note::Diverged`, `PeerSync::Diverged`) and repairs
  with that peer stop. That state belongs to the connection: a reconnect (`peer_up` makes a new
  `Peer`) starts the comparison again, and a still-different copy is reported again. The
  engine-wide `Status.diverged` flag stays until the engine restarts.
- A repair never deletes anything; it never propagates a loss. (Before: the side that lost
  versions sent its listing back with `again: true` and the healthy side dropped them too. The
  field is still in `full_end` and a received `again` is taken as a union, but this side never
  sets it: `send_listing(.., again)` is only called with `false`.)
- **The checksum is not injective** (VERIFY_FINDINGS D4, a known limit): it is the lane-wise sum
  of two 32-bit hashes per version, so two version sets whose differences hash to 0 in both lanes
  look equal (about 2⁻⁶⁴ by chance; easy to construct on purpose, which only a hostile peer
  would do).

### 12.5 Files

```
requester                                          holder
  blob_want {id, kind, offset, user?} ───────────▶
                                       ◀─────────── blob_start {id, kind, stream, offset, total}
                                       ◀─────────── BLOB frames (stream, offset, ≤ 64 KiB) … up to total
  blob_have {id, kind} ──────────────────────────▶  originals: to every connected peer
                       or
                                       ◀─────────── blob_none {id, kind, reason}
```

- **Chunks:** BLOB frames (§4) of at most 64 KiB, each authenticated by its GMAC over the
  session, its position, `stream`, `offset` and every byte; the payload is the sealed file as
  stored (not encrypted again): a segmented file (`docs/FILE_FORMAT.md`; 33-byte header, then
  segments of 64 KiB + 16-byte tag, which do not line up with the 64 KiB chunks) or, for files
  made before it, the legacy one-message format. The container travels with the bytes: a device
  serves exactly what it holds and never converts. `stream` is chosen by the holder per peer (from 1, never 0).
  `blob_start` is a message sent before the stream's chunks, and no chunk overtakes an earlier
  message (§5), so it always arrives first. The receiver accepts only chunks that continue
  exactly at the expected offset and stay within `total`; anything else aborts the download (it
  asks again). Empty chunks and chunks of a stream it did not ask for (any more) are ignored. A
  `blob_start` whose `total` exceeds 4 GiB (original) or 64 MiB (preview) is refused like a
  holder that does not have the file.
- **Ids:** files are requested and served only for ids of 4–40 lowercase letters and digits
  (what the apps make). Any other id in `blob_want`, `blob_offer` or `fetch_url` is answered as
  missing / refused, so no peer can make a device use a file name it chose. One `blob_offer` is
  taken up to 2,000 ids.
- **Resume:** `offset` in `blob_want` is what the requester already holds on disk for certain
  (the desktop: the length recorded after the last fsync of the partial file, which, when the
  item's key is known there, never goes past the last whole segment that authenticated: 0 or
  33 + j·(64 KiB + 16); a resumed part is checked again and cut back to its verified prefix; the browser: the
  pieces committed with their offsets, checked to add up when the engine starts). If `blob_start`
  carries another offset, the requester drops its partial file; it continues when that offset is
  0 and asks again otherwise. `offset ≥ total` in `blob_start` means nothing is left to send.
- **Holder:** at most 4 streams sent at once per peer (user requests first) and 64 more queued;
  beyond that `blob_none busy`. A repeated `blob_want` for the same file replaces the earlier
  stream. A read failure ends the stream with `blob_none missing`.
- **Requester:** per peer at most 4 user and 2 back-fill requests in flight; holders preferred
  on a direct path, then the peer that offered the file, then an archive. `missing`: try another
  peer; `tunnel`: wait for a direct path or another holder; `busy`: ask again after 2 s. A stream
  without a chunk for 60 s is asked for again.
- **Range previews (`blob_range`, `hello.range`).** A device that is downloading an original may fetch an
  arbitrary range of its sealed bytes (for a video whose `moov` is at the end) apart from the download,
  for its host's memory only:
  ```
  requester                                          holder
    blob_range {id, kind, offset, len} ────────────▶
                                       ◀─────────── blob_start {id, kind, stream ≥ 2^31, offset, total}
                                       ◀─────────── BLOB frames (stream, offset, ≤ 64 KiB) … up to min(offset+len, total)
                       or
                                       ◀─────────── blob_range_none {id, kind, offset, reason}
  ```
  - **Support.** `hello` carries `range: true` (omitted when false, so an older peer reads it as absent and
    ignores it). A device never sends `blob_range` to a peer whose last `hello` lacked it.
  - **Direct paths only.** The holder answers `blob_range_none "tunnel"` on a tunnel and stops a running range
    stream with it when the path becomes the tunnel (the same moment `blob_none "tunnel"` stops a
    whole-file stream); the requester does not send it on a tunnel. A relay must not see a seeking
    pattern in plaintext offsets. The holder applies the usual tunnel policy to the file too (`serve_ok`).
  - **A stream of its own.** The answer is a `blob_start` of the same form (`offset` as asked, `total` of the
    whole file) whose `stream` is from 2^31 up (whole-file streams stay below), so the requester tells it
    from the answer to a `blob_want` for the same file. It sends `offset..min(offset+len, total)` and ends
    (there is no end marker: the requester knows the end). The holder's whole-file stream of that file is
    neither replaced nor changed, and a repeated `blob_want` does not replace a range stream; a repeated
    `blob_range` with the same `offset` replaces its earlier stream. The requester accepts only chunks that
    continue exactly at the expected offset and stay within the range; anything else ends the range.
  - **Priority.** A range stream is served before every whole-file stream (also user requests): its slot and
    its next read come first. At most 4 range streams per peer, counted apart from the 4 + 64 whole-file
    ones; the fifth is answered `busy`.
  - **Not a download.** The bytes are not written, not durable, not counted in any transfer or progress and
    not acknowledged (`blob_have`); the requester's sync layer hands them to its host (`RangeData`) and keeps
    nothing. `offset` should lie on a segment boundary (`docs/FILE_FORMAT.md`) so that the host can
    authenticate what it receives; the sync layer does not look inside the container.
- **Check before acknowledging.** When every byte is in, the receiver makes the file durable and
  checks it with the item's file key (every segment authenticates in order under the key derived
  from `fk`, with the final flag on the last one only; read streaming, one segment in memory;
  `fk` from the item's sealed record: the only content check there is) before it puts it in place:
  - it opens: kept, `blob_have {verified: true, fk}` (`fk`: the key it opened with);
  - it does not open: not kept, no `blob_have`; the file is asked for again, first from another
    holder, from the same one after the usual back-off. A file **held** here that no longer
    opens (damaged at rest, or the item's key changed in a merge) is put aside, not deleted
    (desktop `files/<shard>/<id>.bin.bad`, browser quarantine entry), until a replacement is
    stored (VERIFY_FINDINGS A3: it may be the only copy under a key that lost the merge);
  - this device cannot tell (the item is in a locked folder it has not opened, its record has not
    arrived, or the device has no keys): kept, `blob_have` without `verified` ("stored,
    unverified": says where the file is, permits no eviction). When more can be opened (a
    folder password entered, records arrived) the device checks such files again and sends
    `blob_have {verified: true, fk}` to every connected peer for those that open.
- **Acknowledgment:** `blob_have` goes for an original to every connected peer (any of them may
  be waiting to drop its copy), for a preview to the sender only. A **verified** `blob_have` for
  an original **from an archive**, with `fk`, is recorded with who gave it (the archive's member
  id, else its device id) and the key: a cache device may evict its copy only when its own record
  of the item names that same key (`BlobsKey.lean` `keyed_evict_safe`, VERIFY_FINDINGS A11). An
  original received from an archive is **not** safe by itself (the key it opened with may lose
  the merge). Acknowledgments are withdrawn when the device that gave them says in a `hello` that
  it is no longer an archive, and when it is no longer a member of the epoch (cut, disconnected);
  a device keeps every original it acknowledged as an archive (it never evicts those, also after
  it became a cache), since others may have dropped theirs on its word (A6, A12). A record that
  died loses its acknowledgments: if it comes back, its original must be acknowledged again (A5).
  **Liveness (OBLIGATIONS N2):** a cache cannot tell a dead archive from an
  absent one, so an acknowledgment counts for eviction only while the cache has seen that archive
  alive recently: a session with it now, or one that ended less than 7 days ago
  (`Config::archive_seen_ms`) by the cache's **own wall clock** (`Host::wall_ms`: the store's clock
  on the desktop, `Date.now()` passed as `wall` to `sync.feed` / `sync.may_evict` on the web). Never
  a time another device reports, never the archive's clock. Each device keeps when it last saw
  each archive in its `SyncState.seen` (local, durable, never sent); a sighting dated later than
  the clock now (the clock went back) does not count until the archive is seen again. Or **two
  archives** acknowledged it for the key: counted by member id (device-id-only acknowledgers count
  as one, since a rotated archive acknowledges under several device ids). Otherwise the original is
  kept (also when the browser is short of space). The message format does not change.
- **Hearsay about archives (`who_has`, `held_by`, `hello.heard`).** "Only on this
  device" is lifted only by an archive a device met itself (`blob_have`, the archive's vector). A phone that
  met neither archive can lift it from a phone that did. `hello` carries `heard: true` (omitted when false,
  so an older peer reads it as absent); a device never sends `who_has` to a peer whose last `hello` lacked
  it, and ignores both messages from one. After a `hello`, and whenever a local-only original appears, a
  device with local-only originals sends `who_has {ids}` to every peer that is not an archive (an archive
  gets `blob_offer`), once per id and session; the first one of a session goes out with no ids too when
  records or writes are local-only (the answer brings the archives' vector). The answer, `held_by`, holds
  for each asked id the acknowledgements `acks` ∪ `heard.acks` has, and `v` = `safe_v` ∪ `heard.v`
  (each only in the answering device's current epoch, which `epoch` names). The asker keeps an
  acknowledgement only if it asked for that id, `who` is a member of its own epoch (when it knows the
  member list) and an archive in its own device records, and `fk` is not empty; it takes `v` only when
  `epoch` is its own, and forgets it when its epoch changes. It keeps all of it in `SyncState.heard`,
  **apart from** `acks` and `safe_v`: `may_evict`, the offers and the pins read only `acks`, so what is
  heard changes what is shown (`Status.local_only`, `local_records`, `local_writes`, the logout and
  disconnect warnings) and nothing a device does with a file: it keeps the original, and offers it to an
  archive, until that archive acknowledges it itself. Hearsay spreads on: `held_by` carries what was
  heard too. The format of everything else does not change.
- **`blob_offer`:** a device sends each archive peer (after its `hello`, and whenever the set
  grows) the ids of originals it holds that no archive acknowledged. The archive checks again a
  copy it already holds (it may have been damaged at rest) and answers `blob_have` with the
  result: verified, unverified, or, if it does not open, nothing: it deletes its copy and
  fetches the file first, from the offering peer if necessary. It fetches files it does not
  hold first too.
- **Tunnel policy (decision 4, revised).** The relay cannot tell a video from an image, so the
  hard rule is media-blind: a sealed BLOB stream over 10 MiB (`BLOB_CAP`) never crosses the
  relay tunnel, and an original whose plaintext is at least 10 MiB is direct-only. `user` is a
  priority, not an override: within the cap, an original the user opened may cross, and a
  local-only original may be pushed by a `cache` (or an archive when `tunnel_push_from_archive`
  is set). Every other original moves only on a direct path. The requester asks a tunnel peer
  only for what its own record allows; the holder checks again with the sealed length it is
  about to serve and stops a forbidden stream with `blob_none tunnel`, including when the path
  changes. A requester also refuses a `blob_start` over the cap on a tunnel. The relay enforces
  the same cap on BLOB frames (§1.3), so a modified client cannot raise a setting or set `user`
  to push a large original through it. When a direct path goes down with unacknowledged BLOB
  frames over the cap, the transport resets the session instead of retransmitting them into the
  tunnel; the peers re-handshake and the sync layer resumes from its durable offsets.

### 12.6 `fetch_url`

A web app (which cannot download other sites' images) sends `fetch_url` to a connected desktop,
preferring one on a direct path. The desktop runs 2 at a time and queues 32 more per peer (beyond:
`fetch_url_done` with `"busy"`); it downloads, writes the files, commits the item (whose
address-only record usually arrives in the same sync burst) and answers `fetch_url_done`. If the
desktop goes away first, the request fails on the requester's side.

### 12.7 Key epochs: rooms, lingering, documents

Each key epoch has its own library room: `room` and `PSK` come from that epoch's library key
(§2.1), so a removed device cannot even reach a newer room. A device is in its current
epoch's room and, for **180 days** after leaving them, in the rooms of its **last 3** older
epochs ("lingering"). One engine (`gleanash_sync::Machine`) runs per room; an engine whose
room is not the device's epoch has no replica (`NullHost`), or the one frozen there (below).
Desktop cost: one relay WebSocket per room, at most 4 per library.

`hello` (§12.2) gains three optional fields (absent = an older peer):

| field | meaning |
|---|---|
| `epoch` | `{n, id}` the sender's key epoch (`n` = 0 with empty `id` is omitted) |
| `linger` | `true`: the sender exchanges only documents in this room |
| `chain` | the sender's chain of cards (root first, itself last) |

A peer whose hello says `linger`, or whose `epoch` is not the room's, and every peer of an
engine that lingers itself, is **documents only**: no deltas, listings, acks, files or
`fetch_url` in either direction (they are dropped on receipt). An engine that learns a valid
rekey **from its room's epoch** closes the room: it stops replica sync and files with every
peer and says so with a new hello (`linger: true`, empty vectors). An engine whose replica
refuses a peer's data with `Screened` (the epoch guard, below) drops that peer to
documents only for the session.

New message:

```
{"t":"docs","cards":[Card…],"rekeys":[RekeyRef…],"admits":[AdmitRef…]}
```

Rekey and admission documents in **wire form** (`core/src/member/mod.rs` `RekeyRef`,
`AdmitRef`, `DocSet`; docs/PQC_DESIGN.md): every chain is the list of its cards' hashes
(`card hash = hex( SHA384("gleanash card v4
" ‖ JSON of the card)[0..32] )`, the card's JSON
with its fields in the order `sign`, `rk`, `cert{by, epoch, at, sig}`), and `v: 4`. A
document's signed text names the cards by these hashes, so the resolved document and its wire
form sign the same text and have the same id (`hex(SHA384(signed text)[0..32])`); changing a
card changes its hash. `cards` carries the cards the documents of this message name that this
session has not carried yet, each once; a receiver indexes them by the hash it computes, so a
card under another card's hash is never used. The receiver keeps the cards a peer carried for
the rest of that session (at most 1,024, only cards a document named), since the sender sends
each once per session. A document whose cards are not all at hand is **held**, as if it had not
arrived (at most 256 documents), and resolved when they come. Signatures, wraps and keys per
`ident/tests/vectors.json`: pure ML-DSA-87 signatures (hedged, empty context), and one
recipient wrap per member (`gleanash_pqc::wrap`: HPKE base mode, ML-KEM-1024, HKDF-SHA384,
AES-256-GCM, `info` = `"gleanash wrap v4"`, the document's AAD as the AEAD's aad). A sender gives each peer, once per session, every **valid** rekey whose `from`
epoch is the room's, lies on the path to the peer's hello `epoch` (the peer holds those
keys), or is an epoch the peer is a member of (listed by its rekey or admitted to it; the
member is the last card of the hello `chain`), and every valid admission, in messages of at
most the delta size; after the hello and whenever its set grows (both in current rooms, for
competing branches, and in old rooms). Rekeys from other epochs are not given. The third
rule is for the branch choice (below): whether a rekey is barred or tainted shows in the rekeys
**below** its siblings, which a device left in an older epoch would otherwise never get. A
receiver takes at most 64 documents per message and remembers 16,384 seen; new ones go to the
host resolved (`Note::DocsArrived`), which
verifies their signatures and gives back everything it holds with the signatures that
verified (`Input::Docs`). The engine of the host's own epoch then reports what the documents
mean (`Note::Membership`, `gleanash_sync::decide_here`, from `core::member::decide`): `stay`,
`follow` (path, target, cut, cuts, `moved` for a branch move), `removed` (by whom; `outvoted`
for a branch that lost to a rekey removing it), `waiting` (the rekeys did not know this
device: wait to be admitted), `unknown` (it would be `removed`, but its chain is one card and no
rekey lists or removes it and no admission is of it: a restored backup's new identity; the app
asks the user to re-pair, §9.4, and nobody admits it by itself), or `contested` (the epoch, its
rekeys, which of them keep this device). A member of the current epoch that sees a hello `chain` of such a waiting device
(judged from the member's own branch, `core::member::may_readmit`), **in the room of the epoch
its last card is for, or of a later one** (the peer showed that key when it joined the room; a
card for a later epoch than the room's is worth no more than the code it came from, §9.4),
reports `Note::AdmitWanted`; the host signs an `Admit` and gives it back, and it travels like
any document.

**A device on a branch that lost.** A device is not left on a rekey that did not win without
being told: where the path it would take, not ending in `removed`, goes on from an epoch to
another rekey than that epoch's winner, and the winner does not remove it, it takes the winner
when that one keeps it, an admission down the winning rekeys, and otherwise gets `waiting` **at
that epoch** (above its own). Whether it stays or is `removed` there follows the nearest of its
introducers that the winner knows (a device added on the losing branch may have added the next).
It then also lingers in that epoch's room. Its card is for an epoch off that room's path, so a
hello there admits it to nothing. It is admitted again by a device that connected it: each
device remembers whom it connected (the ones it admitted, and the ones it paired whose own
member record reached it) for the linger window, and after a move admits again those its new
branch does not know, unless a rekey on its path names one, or removed whoever added it off
that path. (A hello in the room of the lost epoch itself, where a member that left it serves
its frozen replica, admits it too.) If none of that happens, the app asks the user to re-pair
(§9.4).

**Which rekey wins** (`core::member::Tree`). Take two rekeys `d`, `d'` from the
same epoch; the branch of a rekey is that rekey and every rekey below its epoch. `d'` **bars** `d`
when a rekey of `d'`'s branch removes the issuer of `d`, and **taints** `d` when a rekey of `d'`'s
branch removes the issuer of any rekey of `d`'s branch. A **candidate** is a rekey that taints
back every sibling that bars it. The winner is the candidate with the most senior issuer (then the
smallest id), provided nothing bars it. Tainting alone bars nothing, so a device removed on the
winner's branch can leave the winner in place or raise a contest, but can never hand the win to
another rekey. Outside a contest a device takes the most senior rekey that keeps it and is not
barred; an admission whose path goes through a barred rekey or a contested epoch does not count.

**Contested epochs** (an epoch with rekeys but no winner: either the most senior candidate is
barred, as in a mutual removal, or there is no candidate, as when removals form a cycle; the
documents do not say which side is right). A device already on one of its branches stays there and its
app tells the user. A device still at or above it gets `contested` and stops: it does **not**
move into the contested epoch (the core's `decide` would say to; every room from it on is
closed there), and until its user answers it exchanges no replica data and no files in the
contested epoch or above it (its room is closed, as for any rekey from it: documents only),
admits no device (no `AdmitWanted`), issues no rekey and refuses to pair (§9.4). The answer,
epoch id → id of the rekey to follow, is stored on that device only, never sent, and given to
the engine (`Input::Answers`, all answers, at start and after changes); a branch can be
changed later the same way. A re-pair (§9.4) replaces the stored answers with the sides on the
way to the admitting member's epoch, none else (`gleanash_sync::repaired`): a leftover answer
would take the device back. Where that way passes a contest, the admission's chain becomes the
device's own, and a device on another side leaves it. A device that moves to a sibling branch
lingers, documents only, in rooms of epochs on its own path; it is in the room of another
epoch only to hand out the replica it froze there (below), with the key kept with it.

**Frozen replicas**. A device that follows out of an epoch while its replica
holds that epoch's base (its id carries the epoch's label and its vector covers the cut that
opened it; never epoch 0) keeps it, frozen: nothing is written to it again. It is kept for
180 days, the latest 3 only, and deleted once the epoch is **closed off**: the path to it
takes a barred rekey from an epoch that has a winner (`core::member::kept_frozen`; where that
epoch is contested, as after a mutual removal, a user's answer still leads there). While it is
kept and no rekey from its epoch wins, the device is in that epoch's room with an engine over
it (`Config::serve_frozen`, `FrozenHost`), which **only sends**: its `hello` is that of the
frozen replica (`device` its frozen id, `v`, `digest`, `epoch` the room's, `linger` absent,
`role` cache), it answers `ack`, `full_req`, `full_want` (and `blob_want` with `blob_none`: no
files), sends deltas as to any peer, and drops `delta`, `full` and every other message that
would write. Once a rekey from the epoch wins, or the epoch is closed off, it lingers there
like any old room. Nothing is new on the wire; a receiver applies the source check (G3) and
its epoch guard as to any peer. Following back into the epoch, the device takes the frozen
replica instead of a fresh one, under a new id of that epoch (a dot names one content
forever), and replays only the log entries that replica does not cover.

Following (§13.4): the device keeps its own-edit log, starts a fresh replica under a new id
**of the new epoch**, sets the epoch and cuts, joins the new room, and tells the engine the
cut (`Input::BaseCut`); once its vector covers it the engine says `Note::BaseReady` and the
host replays the whole compacted log onto the base (entries whose record is not here yet
wait and are retried). Until the log is replayed the host tells the engine how many entries
wait (`Input::PendingEdits`, 0 when done); `Status::local_writes` counts them (VERIFY_FINDINGS
G6). The issuer of a rekey keeps its replica (it is the base), moves it to
the new epoch with a new id of that epoch, writes the forward link as its first commit
(`link.<epoch id>` of the library record), and replays its own log too.

The password bundle does not travel with a follow: a bundle that opens the new epoch lives
only in records sealed with its key, so it arrives with the base (`adopt_bundle`). Until then
the device's own bundle keeps opening its folder (the unlock rule of §9.4: a base off the new
path starts at epoch 0), because the follow stores the link of **every** epoch of the new path
(desktop `keyring.json`, web key ring). The desktop's move into another epoch (follow or issue)
writes `keyring.json` with the new path and the old one as `prev`, then moves the store (the
commit point), then drops `prev`; on open the path that ends at the store's epoch label is the
one in effect (`KeyRing::settle`). The web writes the key ring and the fresh replica in one
transaction. When the adopted bundle replaces one whose base was off the path, the notice
says the password went back to the one used on the other branch.

**Replica ids and versions are labelled with their epoch** (number and fingerprint;
VERIFY_FINDINGS G4): the fingerprint of an epoch is 16 characters of the apps' id alphabet,
`abcdefghijkmnpqrstuvwxyz23456789[b % 32]` for the first 16 bytes `b` of SHA-256 of the epoch id as text
(the rekey document id, 64 hex characters; `core::store::epoch_fp`, 80 bits: a label, not key material), empty for epoch 0. An id made for
epoch `n > 0` is `<base>0<n>_<fp>` (the apps' random ids contain neither `0` nor `_`); an id
without that form is of epoch 0, and `<base>0<n>` without a fingerprint is the label `(n, "")`
of a store from before G4. Versions carry `e` (the number) and `ef` (the fingerprint), both
omitted in epoch 0, so epoch-0 versions, ids and checksums are byte-identical to those of a library whose key never changed; the
checksum of a version includes `ef` when present (`version_hash`). The epoch guard of a replica
in epoch `E` with the path's fingerprints `fps[k]` and cuts `cuts[k]` admits a version labelled
`(e, ef)` (a tomb of an id labelled so) iff `ef = fps[e]` (`""` for `e = 0`) and either
`e = E`, or `e < E` and `cuts[e]` covers its dot: only epochs of the replica's **own path**.
Two sibling epochs (two rekeys from one epoch) have the same number and different
fingerprints, so a write of the branch a device left is refused on the branch it moved to (a
fingerprint collision would take a member about 2^80 tries at shaping its rekey). This holds in
epoch 0 too (`E = 0`: a tomb under an id tagged `n > 0` is refused,
VERIFY_FINDINGS G1). A delta or listing (fetched versions, tombs, horizon) with
anything the guard refuses is refused whole (`Screened`): honest members of an epoch never hold
any, so only a peer forwarding closed-epoch or other-branch data (a bug, an old backup) is
refused. A replica refuses to commit under an id of another epoch label.

**Upgrade of a store from before fingerprints** (epoch ≥ 1, labels by number only): when the app
opens it, it gives the store its path's fingerprints (from `keyring.json` / the web key ring's
`path`) with its own epoch and cuts (`Store::set_epoch`, web epoch unit `{t:"epoch", e, cuts,
fps, dev}`): versions labelled `(e, "")` of an epoch on the path get `ef = fps[e]` (checksum
recomputed; every device of one path computes the same), tombs and horizon entries under ids
without a fingerprint are dropped (the id is part of the dot and cannot be relabelled; such a
delete is undone where a device still holds the version, by the union repair, A7), and the
device continues under an id with a fingerprint. Until a peer is upgraded the two refuse each
other's replica data (`Screened`); the documents still pass.

**Before the base is in** (a replica of epoch `E > 0` whose vector does not cover
`cuts[E-1]`), writes not labelled with `E` (versions of an earlier or another epoch, tombs and
horizon entries under such ids) are taken only from a peer whose hello `device` carries the
label of `E` (number and fingerprint: not a replica of a sibling epoch) and whose
sending's vector (`vs` of the delta or listing) covers `cuts[E-1]`, i.e. as the base, whole.
Anything else carrying them is refused whole (`Screened`, the peer drops to documents only;
VERIFY_FINDINGS G3). Writes of epoch `E` pass from any peer of the room. Once the base is in,
a dot the cut covers is seen and the join never adds it again. A replica replaying its own
journal does not screen again (the units passed the guard of their time); a library that
took a forged-tag tomb before G1 drops it, and the horizon entries of such ids, when opened.

---

## 13. Staying on several relays

When a library moves from one relay to another, a desktop stays on the old relay as well, so a
device that has not moved yet can still meet it there. **No byte on the wire changes**: relay
messages (§1), handshake (§3), session frames (§4) and everything above are as before. It is
only how one engine uses several relay connections. Implemented in `net/src/engine.rs` (`Engine`
relay table, `Config::relay_linger`, `Net::set_linger_relays`); the browser app does not do
this (it connects to one relay).

This is not the lingering of older key epochs (§12.7), which is one more *room* on the *same*
relay and stays on the main relay only: nothing stays in an old room on an old relay.

### 13.1 One room, several relays

An engine has an ordered list of relays: the **main** relay first (the library record's `relay`),
then the old ones it stays on (the record's `relay_old` that has not run out, in this order).
The order is the priority. It opens one connection to each, with the same `room` and `inst` and
the same relay address `id` (§2.1, §2.3: room, PSK and the pseudonym `HMAC(PSK, deviceId)` come
from the key, not from the relay). The relays are independent: each has its own copy of the
room, its own §1.4 duplicate rule, and its own welcome, join and leave messages. The engine
keeps, per relay, the set of ids it listed; a relay that is down lists nobody.

### 13.2 One session per peer

A peer is its id, whichever relay lists it, so there is **one peer entry, one handshake and one
session** however many relays list the id:

- **Route.** A peer's *route* is the first relay in priority order that is connected and lists
  it. If none lists it, frames go to the first connected relay (the relay answers `gone`; the
  frame is resent later by the reliable stream, §5).
- **Handshake.** `INIT`, `RESP` and `FIN` go over the peer's route, so they cross the main
  relay whenever the peer is there too. A peer first listed by an old relay, while the main
  relay has not said `welcome` yet on this connection, is not initiated to for `join_wait` (2 s),
  so that a peer that is on both is not handshaken over the old relay. After that, or when the
  main relay is down, a peer only on the old relay gets its handshake there (§3.3 otherwise
  unchanged: `welcome` initiates, `join` waits `join_wait` for the newcomer's INIT).
- **Receiving.** Frames are accepted from any relay: a session frame is authenticated by the
  session (tag and AES-GCM), not by the relay it crossed. A frame replayed on the second relay
  is dropped by the reliable stream (§5: sequence numbers), like any duplicate.
- **Sending.** Session frames, acknowledgements and batches (§4) go over the route, as the
  tunnel always did over the single relay. A direct path (§7) is used as before and does not
  depend on any relay.

### 13.3 A peer moves between relays

When a peer's route changes (it appears on a relay of higher priority, e.g. it moved from the old
relay to the main one; or it disappears from the one carrying its traffic and is still on
another; or a relay goes down or comes back), the session is **kept**: no new handshake, no
`PeerDown`. The engine resends everything unacknowledged over the new route (the same
retransmission as after a relay reconnect, §6.3). Frames that still arrive over the old relay and
frames that arrive twice are dropped by sequence number. So nothing is lost and nothing is
delivered twice (§6.3). If the peer instead restarts (a new engine, so it has no session), it
handshakes again over its route and §6.2 applies as for any restarted peer.

A peer gone from every relay (no route, no direct path) is down after `leave_grace`, as in §6.3.

### 13.4 Leaving a relay

The list of old relays can change while running (`Net::set_linger_relays`): a relay not in the
new list is closed (the relay sends `leave` to the others), one that is new is joined. The main
relay is never left this way. Peers that were reachable only through a closed relay are down
after `leave_grace`, as if they had left the room. The desktop leaves an old relay when the first
of these comes: every current member's device record names the
new relay, or the record's deadline `until` for that relay has passed.

### 13.5 A dead relay is tried rarely

A relay the engine only stays on (not the main one) that has **never said `welcome` on this
engine** is reconnected with the usual backoff (§1.5) but its cap is `linger_never_max` (5 min in
the library defaults, `Timeouts`) instead of `reconnect_max` (30 s): a relay that died for good
costs about 290 attempts a day instead of 2,900. The stay is not
ended by this, so a relay that comes back is joined within the cap. One that said `welcome` once
keeps the 30 s cap. The main relay always keeps 30 s. The event is not on the wire; `RelayInfo`
(`Net::relay_info`) also says `welcomed` for each relay.

### 13.6 Tests

`net/tests/multi_relay.rs` (in-process relays that count the frames they forward):
`one_session_when_both_relays_list_the_peer` (one session, handshake and traffic only on the main
relay), `session_moves_to_the_main_relay_without_loss` (600 messages each way in steady traffic
while the main relay comes up and the peer leaves the old one: once, in order, no `PeerDown`),
`leaving_an_old_relay_ends_the_sessions_only_there`, `dead_lingering_relay_is_tried_rarely_a_main_relay_is_not`
(§13.5, the engine's wiring). The backoff itself: `net/src/relay.rs` `dead_lingering_relay_backs_off_to_the_longer_cap`
and `lingering_relay_that_was_up_keeps_the_short_cap_and_a_revived_one_joins_in_time`. Desktop level:
`src/sync_tests.rs` `live_relay_linger`.
