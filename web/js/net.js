"use strict";
// Peer transport for the web app (docs/PROTOCOL.md; the Rust twin is net/,
// crate gleanash-net). Relay WebSocket, the authenticated handshake with
// Web Crypto, a reliable ordered stream per peer with credit-based flow
// control, WebRTC DataChannel upgrade and fallback, pairing. No DOM; also
// runs under Node 22 (tunnel only: Node has no RTCPeerConnection).
//
// Keys: the library data key (DK) is a non-extractable AES-GCM CryptoKey in
// this app, so nothing can be derived from it later. Call
// HNet.secretsFromDk(rawDk) once while the raw bytes exist (unwrapping at
// login / pairing) and keep the result: { room: "<32 hex>", psk: CryptoKey }.
// The PSK (format v4) is imported as a non-extractable HMAC-SHA384 key: the
// protocol uses it only for the INIT tag and the per-session `psk_hs` HMAC
// (the HPKE psk of the key schedule), so it never needs to leave Web Crypto.
// A CryptoKey can be stored in IndexedDB as is. ML-KEM and the HPKE key
// schedule come from the shared `core.wasm` (`pqc.mlkem_*`, `pqc.hs_derive`,
// secrets as bytes); the transcript and the HMACs stay here.
const HNet = (() => {
  const te = new TextEncoder();
  const td = new TextDecoder();
  const subtle = () => globalThis.crypto.subtle;
  const rnd = (n) => globalThis.crypto.getRandomValues(new Uint8Array(n));
  const now = () => (globalThis.performance ? performance.now() : Date.now());

  // ------------------------------------------------------------------ bytes
  const hex = (u) => Array.from(u, (b) => b.toString(16).padStart(2, "0")).join("");
  const unhex = (s) => { const u = new Uint8Array(s.length / 2); for (let i = 0; i < u.length; i++) u[i] = parseInt(s.substr(i * 2, 2), 16); return u; };
  function cat(...parts) {
    let n = 0;
    for (const p of parts) n += p.length;
    const out = new Uint8Array(n);
    let i = 0;
    for (const p of parts) { out.set(p, i); i += p.length; }
    return out;
  }
  const u32 = (n) => { const b = new Uint8Array(4); new DataView(b.buffer).setUint32(0, n); return b; };
  const u64 = (n) => { const b = new Uint8Array(8); new DataView(b.buffer).setBigUint64(0, BigInt(n)); return b; };
  const rd32 = (u, i) => new DataView(u.buffer, u.byteOffset + i, 4).getUint32(0);
  const rd64 = (u, i) => Number(new DataView(u.buffer, u.byteOffset + i, 8).getBigUint64(0));
  const eq = (a, b) => { if (a.length !== b.length) return false; let d = 0; for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i]; return d === 0; };
  const lp = (s) => { const b = te.encode(s); return cat([b.length], b); };
  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  function b64url(u) {
    let s = "";
    for (let i = 0; i < u.length; i += 3) {
      const n = (u[i] << 16) | ((u[i + 1] || 0) << 8) | (u[i + 2] || 0);
      const k = Math.min(3, u.length - i);
      for (let j = 0; j <= k; j++) s += B64[(n >> (18 - 6 * j)) & 63];
    }
    return s;
  }

  // ------------------------------------------------------------------ primitives
  const hmacKey384 = (raw) => subtle().importKey("raw", raw, { name: "HMAC", hash: "SHA-384" }, false, ["sign"]);
  async function hmac384(key, ...parts) {
    const k = key instanceof Uint8Array ? await hmacKey384(key) : key;
    return new Uint8Array(await subtle().sign("HMAC", k, cat(...parts)));
  }
  const sha384 = async (...parts) => new Uint8Array(await subtle().digest("SHA-384", cat(...parts)));
  /** HKDF-SHA384 with an explicit salt (raw bytes). */
  async function hkdf384Salt(ikm, salt, info, bits) {
    const k = await subtle().importKey("raw", ikm, "HKDF", false, ["deriveBits"]);
    return new Uint8Array(await subtle().deriveBits({ name: "HKDF", hash: "SHA-384", salt, info: te.encode(info) }, k, bits));
  }
  const aesKey = (raw) => subtle().importKey("raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]);
  const nonce = (prefix, ctr) => cat(u32(prefix), u64(ctr));

  // ------------------------------------------------------------------ secrets
  /** { room, psk } of a library from the raw 32-byte DK. */
  async function secretsFromDk(dk) {
    const room = hex((await hkdf384Salt(dk, te.encode("gleanash v4 room salt"), "gleanash v4 room", 128)).subarray(0, 16));
    const raw = await hkdf384Salt(dk, te.encode("gleanash v4 peer salt"), "gleanash v4 peer", 384);
    const psk = await hmacKey384(raw);
    raw.fill(0);
    return { room, psk };
  }
  const CODE_ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  const PAIR_SALT = "gleanash pair v4";
  const PAIR_ITER = 200000;
  const newCode = () => Array.from(rnd(12), (b) => CODE_ALPHABET[b & 31]).join("");
  const formatCode = (c) => c.match(/.{1,4}/g).join("-");
  function normalizeCode(input) {
    let out = "";
    for (let ch of String(input).toUpperCase()) {
      if (ch === " " || ch === "-" || ch === "\t") continue;
      if (ch === "O") ch = "0";
      if (ch === "I" || ch === "L") ch = "1";
      if (!CODE_ALPHABET.includes(ch)) return null;
      out += ch;
    }
    return out.length === 12 ? out : null;
  }
  async function secretsFromCode(code, iter = PAIR_ITER) {
    const k0 = await subtle().importKey("raw", te.encode(code), "PBKDF2", false, ["deriveBits"]);
    const k = new Uint8Array(await subtle().deriveBits({ name: "PBKDF2", hash: "SHA-384", salt: te.encode(PAIR_SALT), iterations: iter }, k0, 384));
    const room = hex((await hkdf384Salt(k, new Uint8Array(0), "gleanash v4 pair room", 128)).subarray(0, 16));
    const raw = await hkdf384Salt(k, new Uint8Array(0), "gleanash v4 pair psk", 384);
    k.fill(0);
    const psk = await hmacKey384(raw);
    raw.fill(0);
    return { room, psk };
  }
  // ------------------------------------------------------------------ relay QR (mirrors net/src/keys.rs)
  const RELAY_QR_LABEL = "gleanash v4 relay qr";
  const lowerAscii = (x) => x.replace(/[A-Z]/g, (c) => c.toLowerCase());
  /** Canonical form of a relay address in a link's `r`: host[:port] for a `wss://` address without a path, else the whole address; null if unusable. */
  function relayQrForm(relay) {
    const r = String(relay).trim();
    const i = r.indexOf("://");
    if (i < 0) return null;
    const scheme = lowerAscii(r.slice(0, i));
    if (scheme !== "ws" && scheme !== "wss") return null;
    const rest = r.slice(i + 3);
    const k = rest.search(/[/?#]/);
    const authority = k < 0 ? rest : rest.slice(0, k), path = k < 0 ? "" : rest.slice(k);
    if (!authority || /[@ \t]/.test(authority) || /[?# \t]/.test(path)) return null;
    const a = lowerAscii(authority), p = path.replace(/\/+$/, "");
    return scheme === "wss" && !p ? a : `${scheme}://${a}${p}`;
  }
  /** The address a link's `r` stands for (`wss://` back in front of a bare host), or null. */
  function relayFromQr(r) {
    r = String(r).trim();
    const form = relayQrForm(r.includes("://") ? r : "wss://" + r);
    return form === null ? null : form.includes("://") ? form : "wss://" + form;
  }
  /** `r` as written into a link: all but `A-Za-z0-9-._~` and `:` percent-encoded. */
  function relayQrEncode(r) {
    let out = "";
    for (const b of te.encode(r)) out += (b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122) || b === 45 || b === 46 || b === 95 || b === 126 || b === 58 ? String.fromCharCode(b) : "%" + b.toString(16).toUpperCase().padStart(2, "0");
    return out;
  }
  /** The tag `m` of `r` (canonical form) for a library PSK (an HMAC key): 12 characters. */
  async function relayQrTag(psk, r) {
    return b64url((await hmac384(psk, te.encode(RELAY_QR_LABEL), new Uint8Array(1), te.encode(r))).subarray(0, 9));
  }
  /** A re-pairing device's proof that it holds a library key (PROTOCOL §9.4): hex of HMAC-SHA384(psk, text). */
  async function repairProof(psk, text) {
    return hex(await hmac384(psk, te.encode(text)));
  }
  /** Is `proof` the proof of `text` under this PSK? Constant time. */
  async function repairProofOk(psk, text, proof) {
    const want = await repairProof(psk, text);
    if (typeof proof !== "string" || proof.length !== want.length) return false;
    let d = 0;
    for (let i = 0; i < want.length; i++) d |= want.charCodeAt(i) ^ proof.charCodeAt(i);
    return d === 0;
  }
  /** Does `m` belong to `r` (any spelling) for this PSK? */
  async function relayQrOk(psk, r, m) {
    r = String(r).trim();
    const form = relayQrForm(r.includes("://") ? r : "wss://" + r);
    if (form === null || typeof m !== "string") return false;
    const want = te.encode(await relayQrTag(psk, form)), got = te.encode(m);
    return eq(want, got);
  }
  /** The relay QR's parameters `r=<relay>&m=<tag>`: all of a relay QR (`#r=…&m=…`, no `j`); `r` is there even for the build relay. Null: no usable form. */
  async function relayQrParams(relay, psk) {
    relay = String(relay || "").trim();
    const r = relayQrForm(relay.includes("://") ? relay : "wss://" + relay);
    return r === null || !relay ? null : `r=${relayQrEncode(r)}&m=${await relayQrTag(psk, r)}`;
  }
  /** What a pairing link adds when the library is not on the build relay: `&r=…&m=…`, else "" (the link stays the old one). */
  async function pairLinkExtra(libRelay, build, psk) {
    const r = relayQrForm(libRelay || "");
    if (r === null) return "";
    if (build && relayQrForm(build) === r) return "";
    return "&" + (await relayQrParams(r, psk));
  }

  /** Relay id of a device in a library room (opaque to the relay). */
  const peerIdFor = async (psk, device) => b64url((await hmac384(psk, te.encode("gleanash devtag:"), te.encode(device))).subarray(0, 12));

  // A relay id that says nothing about a device, in the shape of peerIdFor: for a room where the device's own was refused.
  const randomPeerId = () => b64url(rnd(12));

  // ------------------------------------------------------------------ handshake
  const T = { INIT: 1, RESP: 2, FIN: 3, RESET: 4, BATCH: 5, DATA: 0x10, BLOB: 0x11, ACK: 0x12 };
  const VERSION = 4;
  const MLKEM_PK_LEN = 1568, MLKEM_CT_LEN = 1568, MAC_LEN = 48;
  const INIT_LEN = 1 + 1 + 16 + MLKEM_PK_LEN + MAC_LEN;
  const RESP_LEN = 1 + 1 + 16 + 16 + MLKEM_CT_LEN + MAC_LEN;
  const FIN_LEN = 1 + 16 + 16 + MAC_LEN;

  // ML-KEM and the HPKE psk-mode key schedule live in the shared Rust wasm
  // module (`pqc.mlkem_*`, `pqc.hs_derive`, secrets as bytes); the transcript
  // and the HMACs stay in Web Crypto so the PSK remains non-extractable.
  const core = () => {
    // In the built app `HCore` is a top-level lexical binding (`const HCore`),
    // not a property of globalThis; Node tests put it on globalThis.
    const c = typeof HCore !== "undefined" ? HCore : globalThis.HCore;
    if (!c || typeof c.call !== "function") throw new Error("PQC core not loaded");
    return c;
  };
  /** An ephemeral ML-KEM-1024 key: { dk: the 64-byte seed (wiped with the state), ek }. */
  function newMlKem(seed) {
    seed = seed || rnd(64);
    try {
      return { dk: seed, ek: unhex(core().call("pqc.mlkem_public", { seed: core().secretIn(seed.slice()) }).ek) };
    } catch (e) {
      seed.fill(0);
      throw e;
    }
  }
  function wipeMl(e) { if (e && e.dk) e.dk.fill(0); }
  function wipeDerived(d) {
    if (!d) return;
    for (const k of ["i2r", "r2i", "confI", "confR"]) if (d[k]) d[k].fill(0);
  }
  function wipeState(st) {
    if (!st) return;
    wipeMl(st.ephMl);
    if (st.t1) st.t1.fill(0);
    if (st.t2) st.t2.fill(0);
    wipeDerived(st.d);
  }
  function dropInit(p) {
    if (p.hsInit) wipeState(p.hsInit.st);
    p.hsInit = null;
  }
  function dropResp(p) {
    if (p.hsResp) wipeState(p.hsResp.st);
    p.hsResp = null;
  }
  function mlkemEncap(ek, m) {
    const r = core().call("pqc.mlkem_encap", { ek: hex(ek), m: core().secretIn(m.slice()) });
    return { ct: unhex(r.ct), ss: core().secretOut(r.ss) };
  }
  const mlkemDecap = (dk, ct) => core().secretOut(core().call("pqc.mlkem_decap", { seed: core().secretIn(dk.slice()), ct: hex(ct) }).ss);

  const th1 = (room, idI, idR, sidI, ekI) => sha384(te.encode("gleanash hs1 v4"), room, lp(idI), lp(idR), sidI, ekI);
  const th2 = (t1, sidR, enc) => sha384(te.encode("gleanash hs2 v4"), t1, sidR, enc);
  const initInput = (t1) => cat(te.encode("gleanash hs init v4"), t1);
  const respInput = (t2) => cat(te.encode("gleanash hs resp v4"), t2);
  const finInput = (t2) => cat(te.encode("gleanash hs fin v4"), t2);
  const sessionInput = (t1) => cat(te.encode("gleanash v4 session psk"), t1);

  /** Session and confirmation keys: the HPKE psk-mode key schedule in core.wasm (pqc/src/handshake.rs `derive`).
   *  `pskHs` and `ss` are wiped here. */
  function derive(pskHs, ss, t1, sidR, t2) {
    try {
      const c = core();
      const r = c.call("pqc.hs_derive", { psk_hs: c.secretIn(pskHs.slice()), ss: c.secretIn(ss.slice()), t1: hex(t1), sid_r: hex(sidR), t2: hex(t2) });
      return { i2r: c.secretOut(r.i2r), r2i: c.secretOut(r.r2i), confI: c.secretOut(r.conf_i), confR: c.secretOut(r.conf_r) };
    } finally {
      pskHs.fill(0);
      ss.fill(0);
    }
  }
  /** psk_hs = HMAC-SHA384(PSK, "gleanash v4 session psk" ‖ t1), with the non-extractable PSK. */
  async function sessionPsk(psk, t1) {
    const sessIn = sessionInput(t1);
    try {
      return await hmac384(psk, sessIn);
    } finally {
      sessIn.fill(0);
    }
  }
  async function keysOut(t2, tx, rx, initiator, withRaw = false) {
    const txRaw = withRaw ? tx.slice() : null;
    const rxRaw = withRaw ? rx.slice() : null;
    let kTx, kRx;
    try {
      kTx = await aesKey(tx);
      kRx = await aesKey(rx);
    } finally {
      if (!withRaw) {
        tx.fill(0);
        rx.fill(0);
      }
    }
    const out = { sid: t2.slice(0, 16), tag: t2.slice(0, 4), tx: kTx, rx: kRx, initiator };
    if (withRaw) {
      out.txRaw = txRaw;
      out.rxRaw = rxRaw;
    }
    return out;
  }

  /** ctx: { room: Uint8Array(16), psk: CryptoKey }. Returns { state, frame }. `ephMl` (newMlKem(seed)) only for vectors. */
  async function initiate(ctx, me, peer, sidI = rnd(16), ephMl) {
    try {
      ephMl = ephMl || newMlKem();
      const t1 = await th1(ctx.room, me, peer, sidI, ephMl.ek);
      const tagIn = initInput(t1);
      try {
        const frame = cat([T.INIT, VERSION], sidI, ephMl.ek, await hmac384(ctx.psk, tagIn));
        return { state: { sidI, ephMl, t1 }, frame };
      } finally {
        tagIn.fill(0);
      }
    } catch (e) {
      wipeMl(ephMl);
      throw e;
    }
  }
  /**
   * Responder side. It encapsulates to the initiator's ephemeral ML-KEM key
   * with the FIPS 203 randomness `m` (fresh unless given for vectors): there
   * is no responder key pair in this handshake.
   */
  async function respond(ctx, me, peer, f, sidR = rnd(16), m) {
    if (f.length !== INIT_LEN || f[0] !== T.INIT) throw new Error("Malformed");
    if (f[1] !== VERSION) throw new Error("Version");
    const sidI = f.slice(2, 18);
    const ekI = f.slice(18, 18 + MLKEM_PK_LEN);
    const t1 = await th1(ctx.room, peer, me, sidI, ekI);
    const initIn = initInput(t1);
    try {
      if (!eq(await hmac384(ctx.psk, initIn), f.subarray(INIT_LEN - MAC_LEN))) {
        if (m) m.fill(0);
        throw new Error("BadMac");
      }
    } finally {
      initIn.fill(0);
    }
    m = m || rnd(32);
    let enc = null, d = null, ok = false;
    try {
      enc = mlkemEncap(ekI, m);
      const t2 = await th2(t1, sidR, enc.ct);
      d = derive(await sessionPsk(ctx.psk, t1), enc.ss, t1, sidR, t2);
      const respIn = respInput(t2);
      let mac;
      try {
        mac = await hmac384(d.confR, respIn);
      } finally {
        respIn.fill(0);
      }
      d.confR.fill(0);
      const frame = cat([T.RESP, VERSION], sidI, sidR, enc.ct, mac);
      ok = true;
      return { state: { sidI, sidR, t2, d }, frame };
    } finally {
      m.fill(0);
      t1.fill(0);
      if (enc && enc.ss) enc.ss.fill(0);
      if (!ok && d) wipeDerived(d);
    }
  }
  async function finish(ctx, st, f, withRaw = false) {
    if (f.length !== RESP_LEN || f[0] !== T.RESP) throw new Error("Malformed");
    if (f[1] !== VERSION) throw new Error("Version");
    if (!eq(f.subarray(2, 18), st.sidI)) throw new Error("Unexpected");
    const sidR = f.slice(18, 34);
    const ct = f.slice(34, 34 + MLKEM_CT_LEN);
    let ssMl = null, d = null;
    try {
      ssMl = mlkemDecap(st.ephMl.dk, ct);
      const t2 = await th2(st.t1, sidR, ct);
      d = derive(await sessionPsk(ctx.psk, st.t1), ssMl, st.t1, sidR, t2);
      const respIn = respInput(t2);
      let respMac;
      try {
        respMac = await hmac384(d.confR, respIn);
      } finally {
        respIn.fill(0);
      }
      if (!eq(respMac, f.subarray(RESP_LEN - MAC_LEN))) throw new Error("BadMac");
      const finIn = finInput(t2);
      let finMac;
      try {
        finMac = await hmac384(d.confI, finIn);
      } finally {
        finIn.fill(0);
      }
      const frame = cat([T.FIN], st.sidI, sidR, finMac);
      const keys = await keysOut(t2, d.i2r, d.r2i, true, withRaw);
      wipeState(st);
      return { keys, frame };
    } finally {
      if (ssMl) ssMl.fill(0);
      wipeDerived(d);
    }
  }
  async function confirm(st, f, withRaw = false) {
    if (f.length !== FIN_LEN || f[0] !== T.FIN) throw new Error("Malformed");
    if (!eq(f.subarray(1, 17), st.sidI) || !eq(f.subarray(17, 33), st.sidR)) throw new Error("Unexpected");
    const finIn = finInput(st.t2);
    try {
      if (!eq(await hmac384(st.d.confI, finIn), f.subarray(33))) throw new Error("BadMac");
    } finally {
      finIn.fill(0);
    }
    const keys = await keysOut(st.t2, st.d.r2i, st.d.i2r, false, withRaw);
    wipeState(st);
    return keys;
  }

  // ------------------------------------------------------------------ frames
  const DATA_HDR = 13, BLOB_HDR = 25, BLOB_OVERHEAD = 41, ACK_LEN = 38;
  const MAX_PLAIN = 64 * 1024, MAX_BLOB = 64 * 1024;
  // Bytes a BLOB may reach across the relay (offset + payload, measured on the
  // sealed frame); the relay drops anything past this and closes with 4031.
  // Keep in step with the relay's BLOB_CAP and the Rust RELAY_BLOB_CAP.
  const RELAY_BLOB_CAP = 10 * 1024 * 1024;
  const MORE = 0x80, KIND_APP = 0, KIND_CTL = 1, ACK_PING = 1, ACK_HOLD = 2;
  /** A sealed frame a tunnel cannot carry: BLOB whose sealed offset+payload exceeds the relay cap. */
  const blobOverCap = (f) => f[0] === T.BLOB && f.length >= BLOB_OVERHEAD && rd64(f, 17) + (f.length - BLOB_OVERHEAD) > RELAY_BLOB_CAP;
  const hdr = (ty, tag, ctr) => cat([ty], tag, u64(ctr));
  async function sealData(key, tag, seq, plain) {
    const h = hdr(T.DATA, tag, seq);
    return cat(h, new Uint8Array(await subtle().encrypt({ name: "AES-GCM", iv: nonce(1, seq), additionalData: h }, key, plain)));
  }
  async function sealBlob(key, tag, seq, stream, offset, payload) {
    const h = cat(hdr(T.BLOB, tag, seq), u32(stream), u64(offset));
    const t = new Uint8Array(await subtle().encrypt({ name: "AES-GCM", iv: nonce(1, seq), additionalData: cat(h, payload) }, key, new Uint8Array(0)));
    return cat(h, t, payload);
  }
  async function sealAck(key, tag, actr, upto, flags) {
    const h = hdr(T.ACK, tag, actr);
    return cat(h, new Uint8Array(await subtle().encrypt({ name: "AES-GCM", iv: nonce(2, actr), additionalData: h }, key, cat(u64(upto), [flags]))));
  }
  /** -> { seq, plain } | { seq, stream, offset, payload } | null */
  async function openFrame(key, tag, f) {
    if (f.length < DATA_HDR + 16 || !eq(f.subarray(1, 5), tag)) return null;
    const seq = rd64(f, 5);
    try {
      if (f[0] === T.DATA) {
        const plain = new Uint8Array(await subtle().decrypt({ name: "AES-GCM", iv: nonce(1, seq), additionalData: f.subarray(0, DATA_HDR) }, key, f.subarray(DATA_HDR)));
        return { seq, plain };
      }
      if (f[0] === T.BLOB && f.length >= BLOB_OVERHEAD) {
        const payload = f.subarray(BLOB_OVERHEAD);
        await subtle().decrypt({ name: "AES-GCM", iv: nonce(1, seq), additionalData: cat(f.subarray(0, BLOB_HDR), payload) }, key, f.subarray(BLOB_HDR, BLOB_OVERHEAD));
        return { seq, stream: rd32(f, 13), offset: rd64(f, 17), payload: payload.slice() };
      }
    } catch (_) { return null; }
    return null;
  }
  async function openAck(key, tag, f) {
    if (f.length !== ACK_LEN || f[0] !== T.ACK || !eq(f.subarray(1, 5), tag)) return null;
    const actr = rd64(f, 5);
    try {
      const b = new Uint8Array(await subtle().decrypt({ name: "AES-GCM", iv: nonce(2, actr), additionalData: f.subarray(0, 13) }, key, f.subarray(13)));
      return { actr, upto: rd64(b, 0), flags: b[8] };
    } catch (_) { return null; }
  }
  function fragments(kind, body) {
    const out = [];
    const room = MAX_PLAIN - 1;
    let i = 0;
    do {
      const end = Math.min(i + room, body.length);
      out.push({ plain: cat([kind | (end < body.length ? MORE : 0)], body.subarray(i, end)) });
      i = end;
    } while (i < body.length);
    return out;
  }
  const unitLen = (u) => (u.plain ? DATA_HDR + u.plain.length + 16 : BLOB_OVERHEAD + u.data.length);

  // ------------------------------------------------------------------ session
  class Session {
    constructor(keys) {
      this.keys = keys;
      this.tag = keys.tag;
      this.nextSeq = 0;
      this.unacked = []; // { seq, f, blob }
      this.inflight = 0;
      this.nextActr = 0;
      this.lastAckUpto = 0;
      this.recvNext = 0;
      this.reorder = new Map();
      this.reorderBytes = 0;
      this.lastActrRx = -1;
      this.frag = [[], []];
      this.fragLen = [0, 0];
      this.sinceAck = 0;
      this.ackPendingSince = null;
      this.ackUrgent = false;
      this.maxMessage = 64 << 20;
    }
    fits(len, window) { return this.inflight === 0 || this.inflight + len <= window; }
    /** Assign the sequence number synchronously; sealing finishes later (order kept by the caller). */
    async seal(u) {
      const seq = this.nextSeq++;
      const f = u.plain ? await sealData(this.keys.tx, this.tag, seq, u.plain) : await sealBlob(this.keys.tx, this.tag, seq, u.stream, u.offset, u.data);
      this.inflight += f.length;
      this.unacked.push({ seq, f, blob: u.plain ? 0 : u.data.length });
      return f;
    }
    async takeUnits(fromSeq) {
      const out = [];
      for (const x of this.unacked) {
        if (x.seq < fromSeq) continue;
        const o = await openFrame(this.keys.tx, this.tag, x.f);
        if (o && o.plain) out.push({ plain: o.plain });
        else if (o) out.push({ stream: o.stream, offset: o.offset, data: o.payload });
      }
      this.unacked = [];
      this.inflight = 0;
      return out;
    }
    makeAck(flags, upto) {
      const u = upto === undefined ? this.recvNext : upto;
      const actr = this.nextActr++;
      if (upto === undefined) { this.lastAckUpto = u; this.sinceAck = 0; this.ackPendingSince = null; this.ackUrgent = false; }
      return sealAck(this.keys.tx, this.tag, actr, u, flags);
    }
    makeHoldAck(flags = 0) { return this.makeAck(ACK_HOLD | flags, this.lastAckUpto); }
    /** -> { released, flags } | null */
    async onAck(f) {
      const a = await openAck(this.keys.rx, this.tag, f);
      if (!a || a.actr <= this.lastActrRx || a.upto > this.nextSeq) return null;
      this.lastActrRx = a.actr;
      let released = 0;
      while (this.unacked.length && this.unacked[0].seq < a.upto) {
        const x = this.unacked.shift();
        this.inflight -= x.f.length;
        released += x.blob;
      }
      return { released, flags: a.flags };
    }
    /** -> { deliveries } | { error: "auth"|"dup"|"far"|"big" } */
    async onFrame(f, maxAhead) {
      if (f.length >= DATA_HDR) {
        const seq = rd64(f, 5);
        if (seq < this.recvNext || this.reorder.has(seq)) { this.ackUrgent = true; return { error: "dup" }; }
      }
      const o = await openFrame(this.keys.rx, this.tag, f);
      if (!o) return { error: "auth" };
      if (o.seq < this.recvNext || this.reorder.has(o.seq)) { this.ackUrgent = true; return { error: "dup" }; }
      if (o.seq > this.recvNext) {
        if (this.reorderBytes + f.length > maxAhead) return { error: "far" };
        o.len = f.length;
        this.reorderBytes += f.length;
        this.reorder.set(o.seq, o);
        return { deliveries: [] };
      }
      const out = [];
      let cur = o;
      while (cur) {
        this.recvNext++;
        if (!this.deliver(cur, out)) return { error: "big", deliveries: out };
        cur = this.reorder.get(this.recvNext);
        if (cur) { this.reorder.delete(this.recvNext); this.reorderBytes -= cur.len; }
      }
      this.sinceAck += f.length;
      if (this.ackPendingSince === null) this.ackPendingSince = now();
      return { deliveries: out };
    }
    deliver(o, out) {
      if (!o.plain) { out.push({ blob: true, stream: o.stream, offset: o.offset, data: o.payload }); return true; }
      if (!o.plain.length) return true;
      const flags = o.plain[0];
      const kind = Math.min(flags & 0x0f, 1);
      const body = o.plain.subarray(1);
      if (this.fragLen[kind] + body.length > this.maxMessage) { this.frag[kind] = []; this.fragLen[kind] = 0; return false; }
      this.frag[kind].push(body);
      this.fragLen[kind] += body.length;
      if (!(flags & MORE)) {
        out.push({ kind, body: cat(...this.frag[kind]) });
        this.frag[kind] = [];
        this.fragLen[kind] = 0;
      }
      return true;
    }
  }

  // ------------------------------------------------------------------ the connection (§5-§8)
  const DEFAULT_TIMEOUTS = {
    connect: 10000, relayKeepalive: 20000, relayDead: 50000, reconnectMin: 500, reconnectMax: 30000, roomFullMax: 300000, replacedWait: 300000, replacedMax: 1800000,
    handshake: 3000, handshakeMax: 30000, joinWait: 2000, leaveGrace: 5000, peerTimeout: 30000,
    peerKeepalive: 10000, ackDelay: 20, ackBytes: 1024 * 1024, rto: 4000, ice: 15000,
    directRetry: 10000, directRetryMax: 300000, directStall: 5000,
  };
  const BATCH_MAX = 60 * 1024;
  const RANGE_EAGER_MS = 20000;        // after sending `blob_range`, acks are given more freely for this long (tickInner)
  const RANGE_STREAM_MIN = 0x80000000; // stream ids from here up are range previews (docs/PROTOCOL.md §12.5); whole-file streams are below
  const DC_HIGH = 2 * 1024 * 1024, DC_LOW = 512 * 1024, WS_HIGH = 4 * 1024 * 1024;

  class Net {
    constructor(cfg) {
      this.cfg = cfg;
      this.t = { ...DEFAULT_TIMEOUTS, ...(cfg.timeouts || {}) };
      this.window = cfg.window || 8 * 1024 * 1024;
      this.dcHigh = cfg.dcHigh || DC_HIGH;
      this.dcLow = cfg.dcLow || DC_LOW;
      this.handlers = new Map();
      this.peersMap = new Map();
      this.relayUp = false;
      this.closed = false;
      // Other connections in the room as the relay last said; null until admitted / while down.
      this.room = null;
      this.directAllowed = cfg.direct !== false && typeof globalThis.RTCPeerConnection === "function";
      this.backoff = this.t.reconnectMin;
      this.fullWait = this.t.reconnectMax; // the next wait after a 4008 (room full): doubles up to roomFullMax
      this.replacedWait = this.t.replacedWait; // the next wait after a 4000 (replaced): doubles up to replacedMax
      this.epochs = 0;
      this.ctx = { room: unhex(cfg.secrets.room), psk: cfg.secrets.psk };
      this.instance = cfg.instance || hex(rnd(8));
      this.stats = { retransmits: 0, retransmittedFrames: 0, duplicates: 0, tooFar: 0, holdAcks: 0, acksSent: 0 };
    }
    /** Other connections in the room per the relay (authenticated or not); null before admission / while the relay is down. */
    roomPresence() { return this.room ? this.room.size : null; }
    on(type, fn) { if (!this.handlers.has(type)) this.handlers.set(type, new Set()); this.handlers.get(type).add(fn); return this; }
    off(type, fn) { const s = this.handlers.get(type); if (s) s.delete(fn); return this; }
    emit(type, ev) {
      let ret = null;
      for (const fn of this.handlers.get(type) || []) {
        try { const r = fn(ev); if (r && typeof r.then === "function") ret = r; } catch (e) { console.error(e); }
      }
      for (const fn of this.handlers.get("*") || []) { try { fn(type, ev); } catch (e) { console.error(e); } }
      return ret;
    }

    async start() {
      this.id = this.cfg.peerId || (await peerIdFor(this.cfg.secrets.psk, this.cfg.device));
      this.connectRelay();
      this.timer = setInterval(() => this.tick(), 50);
      return this;
    }

    // ---------------- relay
    connectRelay() {
      if (this.closed || this.parked) return;
      const url = `${this.cfg.relay.replace(/\/+$/, "")}/v1/room/${this.cfg.secrets.room}?id=${encodeURIComponent(this.id)}&inst=${this.instance}`;
      let ws;
      try { ws = new WebSocket(url); } catch (e) { this.relayDown("connect: " + e.message); return; }
      ws.binaryType = "arraybuffer";
      this.ws = ws;
      const t0 = now();
      const connectTimer = setTimeout(() => { if (ws.readyState === 0) ws.close(); }, this.t.connect);
      ws.onopen = () => {
        clearTimeout(connectTimer);
        this.relayUp = true;
        this.wsUpAt = now();
        this.lastRelayRx = now();
        this.lastPing = now();
        this.emit("relay", { up: true, reason: "" });
      };
      ws.onmessage = (e) => {
        this.lastRelayRx = now();
        if (typeof e.data === "string") { if (e.data !== "pong") this.onNotice(e.data, ws); return; }
        const u = new Uint8Array(e.data);
        const n = u[0];
        if (u.length <= n) return;
        const from = td.decode(u.subarray(1, 1 + n));
        if (from !== this.id) this.onFrame(from, u.subarray(1 + n), false);
      };
      ws.onclose = (e) => {
        clearTimeout(connectTimer);
        if (this.ws !== ws) return;
        this.ws = null;
        this.relayDown(`closed ${e.code} ${e.reason || ""}`.trim(), e.code, now() - t0);
      };
      ws.onerror = () => {};
    }
    relayDown(reason, code, upFor = 0) {
      const was = this.relayUp;
      this.relayUp = false;
      for (const p of this.peersMap.values()) p.onRelay = false;
      this.room = null;
      if (code === 4001 || this.dupNotice) { this.parked = true; this.dupNotice = false; this.emit("duplicate", {}); }
      // Our own close after the "room full" notice has no useful code: it is a 4008.
      const full = code === 4008 || this.fullNotice;
      if (full) code = 4008;
      if (was || code) this.emit("relay", { up: false, reason, code });
      if (this.closed || this.parked) return;
      const jit = 0.75 + Math.random() / 2;
      if (upFor > 10000) { this.backoff = this.t.reconnectMin; this.fullWait = this.t.reconnectMax; }
      // Twice replacedMax, not 10 s: two copies that take the id from each other each hold it for the other's wait.
      if (upFor > this.t.replacedMax * 2) this.replacedWait = this.t.replacedWait;
      let pause = this.backoff * jit;
      this.fullWaiting = false;
      if (code === 4000) {
        // A newer connection of this same instance took the id, or someone who knows both did (a removed device):
        // leave it the id for a while, then come back. Never for good: the relay always admits the same instance.
        pause = this.replacedWait * jit;
        this.replacedWait = Math.min(this.replacedWait * 2, Math.max(this.t.replacedMax, this.t.replacedWait));
      } else if (code === 4030) pause = this.t.reconnectMax * 10 * jit; // daily cap: much later, spread so a whole room does not return at once
      else if (code === 4031) pause = this.t.reconnectMax * 10;
      else if (full) {
        // room full: reconnect_max, then twice as long each time up to roomFullMax (docs/PROTOCOL.md §1.5)
        pause = this.fullWait * jit;
        this.fullWait = Math.min(this.fullWait * 2, Math.max(this.t.roomFullMax, this.t.reconnectMax));
        this.fullWaiting = true;
      }
      if (this.reconnectNow) { pause = 0; this.reconnectNow = false; }
      this.fullNotice = false;
      this.backoff = Math.min(this.backoff * 2, this.t.reconnectMax);
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = setTimeout(() => { this.fullWaiting = false; this.connectRelay(); }, pause);
    }
    /** The app came to the front while waiting out a "room full": try now (the wait keeps its place in the doubling). */
    retryIfRoomFull() {
      if (this.closed || this.parked || !this.fullWaiting || this.ws) return false;
      clearTimeout(this.reconnectTimer);
      this.fullWaiting = false;
      this.connectRelay();
      return true;
    }
    onNotice(text, ws) {
      let m;
      try { m = JSON.parse(text); } catch (_) { return; }
      if (m.t === "welcome") {
        this.room = new Set((m.peers || []).filter((id) => id !== this.id));
        for (const id of m.peers || []) {
          if (id === this.id) continue;
          const p = this.peer(id);
          p.onRelay = true;
          p.leftAt = null;
          if (!p.sess && !p.hsInit && !p.hsResp) p.nextInitAt = now();
          else if (p.path === "tunnel") this.retransmit(p);
        }
      } else if (m.t === "join") {
        if (m.peer === this.id) return;
        if (this.room) this.room.add(m.peer);
        const p = this.peer(m.peer);
        p.onRelay = true;
        p.leftAt = null;
        if (!p.sess && !p.hsInit) p.nextInitAt = now() + this.t.joinWait;
        else if (p.sess && p.path === "tunnel") this.retransmit(p);
      } else if (m.t === "leave") {
        if (this.room) this.room.delete(m.peer);
        const p = this.peersMap.get(m.peer);
        if (p) { p.onRelay = false; p.leftAt = now(); }
      } else if (m.t === "dup") {
        // Refused: another live copy uses our id. The close (4001) may be slow to arrive.
        this.dupNotice = true;
        try { ws.close(); } catch (_) { /* closing */ }
      } else if (m.t === "error" && m.why === "room full") {
        this.fullNotice = true;
        try { ws.close(); } catch (_) { /* closing */ }
        this.emit("notice", { text });
      } else if (m.t !== "gone") {
        this.emit("notice", { text });
      }
    }
    relayWritable() { return this.relayUp && this.ws && this.ws.readyState === 1 && this.ws.bufferedAmount < WS_HIGH; }
    toRelay(id, f) {
      if (!(this.relayUp && this.ws && this.ws.readyState === 1)) return false;
      const ib = te.encode(id);
      this.ws.send(cat([ib.length], ib, f));
      return true;
    }

    // ---------------- peers
    peer(id) {
      let p = this.peersMap.get(id);
      if (!p) {
        p = { id, onRelay: false, leftAt: null, hsInit: null, hsBackoff: this.t.handshake, nextInitAt: null, hsResp: null,
          sess: null, ready: false, prev: null, info: null, up: false, epoch: 0, resend: [], ctlq: [], msgq: [], blobq: [],
          lastRx: now(), lastTx: now(), lastRxDirect: now(), lastProgress: now(), peerHolds: false, lastResetSent: 0,
          pc: null, dc: null, dcOpen: false, directNext: now(), directBackoff: this.t.directRetry, directDeadline: null, pendingCands: [],
          path: "tunnel", authFailures: 0, batch: [], batchLen: 0, rx: Promise.resolve(), pumping: false, pumpAgain: false,
          used: 0, waiters: [], rxBusySince: null, rangeUntil: 0, dq: { hi: [], lo: [], bytes: 0, running: false, space: [] } };
        this.peersMap.set(id, p);
      }
      return p;
    }
    onFrame(from, data, viaDirect) {
      const p = this.peer(from);
      // One frame at a time per peer, in arrival order (Web Crypto is async).
      const st = this.stats;
      st.rxQueued = (st.rxQueued || 0) + 1;
      st.rxMaxQueue = Math.max(st.rxMaxQueue || 0, st.rxQueued);
      const tIn = now();
      p.rx = p.rx.then(async () => {
        const t0 = now();
        st.rxWaitMs = (st.rxWaitMs || 0) + (t0 - tIn);
        await this.handleFrame(p, data, viaDirect);
        st.rxBusyMs = (st.rxBusyMs || 0) + (now() - t0);
        st.rxFrames = (st.rxFrames || 0) + 1;
        st.rxQueued--;
      }).catch((e) => console.error(e));
    }
    async handleFrame(p, data, viaDirect) {
      if (this.closed || !data.length) return;
      const ty = data[0];
      const from = p.id;
      if (ty === T.BATCH) {
        let i = 1;
        while (i + 4 <= data.length) {
          const n = rd32(data, i);
          if (!n || i + 4 + n > data.length || data[i + 4] === T.BATCH) break;
          await this.handleFrame(p, data.subarray(i + 4, i + 4 + n), viaDirect);
          i += 4 + n;
        }
        return;
      }
      if (ty === T.INIT) {
        if (p.hsInit && this.id < from) return;
        try {
          const r = await respond(this.ctx, this.id, from, data);
          // The peer may have been closed or replaced while Web Crypto/wasm ran.
          if (this.closed || this.peersMap.get(from) !== p) {
            wipeState(r.state);
            return;
          }
          dropResp(p);
          dropInit(p);
          p.hsResp = { st: r.state, at: now() };
          p.lastRx = now();
          this.sendRaw(p, r.frame);
        } catch (e) { this.authFailed(p, "init: " + e.message); }
        return;
      }
      if (ty === T.RESP) {
        const hi = p.hsInit;
        if (!hi || !hi.st) return;
        try {
          const r = await finish(this.ctx, hi.st, data);
          if (p.hsInit !== hi) return;
          dropInit(p);
          this.sendRaw(p, r.frame);
          await this.startSession(p, r.keys);
        } catch (e) { if (e.message !== "Unexpected") this.authFailed(p, "resp: " + e.message); }
        return;
      }
      if (ty === T.FIN) {
        const hr = p.hsResp;
        if (!hr) return;
        try {
          const keys = await confirm(hr.st, data);
          if (p.hsResp !== hr) return;
          dropResp(p);
          await this.startSession(p, keys);
        } catch (e) { if (e.message !== "Unexpected") this.authFailed(p, "fin: " + e.message); }
        return;
      }
      if (ty === T.RESET) {
        if (data.length >= 5 && p.sess && eq(data.subarray(1, 5), p.sess.tag) && !p.hsInit && !p.hsResp) p.nextInitAt = now();
        return;
      }
      if (ty !== T.DATA && ty !== T.BLOB && ty !== T.ACK) return;
      if (data.length < 5) return;
      const tag = data.subarray(1, 5);
      const s = p.sess;
      if (!s || !eq(s.tag, tag)) {
        if (!(p.prev && eq(p.prev.tag, tag)) && now() - p.lastResetSent > 1000) {
          p.lastResetSent = now();
          this.sendRaw(p, cat([T.RESET], tag));
        }
        return;
      }
      p.lastRx = now();
      if (viaDirect) p.lastRxDirect = now();
      if (ty === T.ACK) {
        const before = s.inflight;
        const a = await s.onAck(data);
        if (!a) return;
        if (s.inflight < before || s.inflight === 0) p.lastProgress = now();
        p.peerHolds = !!(a.flags & ACK_HOLD);
        if (a.released) this.release(p, a.released);
        if (a.flags & ACK_PING) this.sendSession(p, await (p.rxBusySince ? s.makeHoldAck() : s.makeAck(0)));
        this.pump(p);
        return;
      }
      const r = await s.onFrame(data, 2 * this.window);
      if (r.error === "auth") { this.authFailed(p, "frame"); return; }
      if (r.error === "dup") this.stats.duplicates++;
      if (r.error === "far") this.stats.tooFar++;
      if (r.error === "big") this.emit("notice", { text: `message from ${from} too big; dropped` });
      for (const d of r.deliveries || []) await this.deliver(p, d);
    }
    authFailed(p, detail) {
      p.authFailures++;
      const n = p.authFailures;
      if (n <= 3 || (n & (n - 1)) === 0) this.emit("auth_failed", { peer: p.id, detail, count: n });
    }

    async startSession(p, keys) {
      p.hsBackoff = this.t.handshake;
      p.nextInitAt = null;
      dropInit(p);
      dropResp(p);
      if (p.sess) p.prev = p.sess;
      const prev = p.prev ? { sid: hex(p.prev.keys.sid), upto: p.prev.recvNext } : null;
      const s = new Session(keys);
      p.ready = false;
      p.lastRx = now();
      p.lastProgress = now();
      p.sess = s;
      const open = { c: "open", proto: 1, dev: this.cfg.device, kind: this.cfg.kind || "web", inst: this.instance, prev };
      for (const u of fragments(KIND_CTL, te.encode(JSON.stringify(open)))) this.sendSession(p, await s.seal(u));
      this.flushBatch(p);
    }
    async onOpen(p, v) {
      p.ready = true;
      const theirPrev = v.prev && v.prev.sid;
      const resumed = p.up && theirPrev && p.prev && hex(p.prev.keys.sid) === theirPrev;
      const info = { device: String(v.dev || ""), kind: String(v.kind || "") };
      if (resumed) {
        const old = p.prev;
        p.prev = null;
        const units = await old.takeUnits((v.prev && v.prev.upto) || 0);
        p.resend.unshift(...units);
        p.info = info;
        this.pump(p);
        return;
      }
      p.prev = null;
      if (p.up) this.peerDown(p, "peer restarted", false);
      p.info = info;
      p.up = true;
      p.epoch = ++this.epochs;
      p.used = 0;
      this.emit("peer_up", { peer: p.id, device: info.device, kind: info.kind, path: p.path });
      this.pump(p);
    }
    peerDown(p, reason, forget) {
      const was = p.up;
      p.up = false;
      dropInit(p);
      dropResp(p);
      p.resend = []; p.ctlq = []; p.msgq = []; p.blobq = [];
      p.prev = null;
      p.used = 0;
      for (const w of p.waiters.splice(0)) w.reject(new Error("NotConnected"));
      if (forget) {
        this.closeDirect(p);
        if (p.sess) p.sess = null;
        this.peersMap.delete(p.id);
      }
      if (was) this.emit("peer_down", { peer: p.id, reason });
    }
    release(p, n) {
      p.used = Math.max(0, p.used - n);
      this.wake(p);
    }
    wake(p) {
      while (p.waiters.length) {
        const w = p.waiters[0];
        if (!(p.used === 0 || p.used + w.n <= this.window)) break;
        p.waiters.shift();
        p.used += w.n;
        w.resolve();
      }
    }
    /**
     * Hand a received blob chunk or message to the application. The frames were decrypted in order (`p.rx`), but they are
     * not handled one after the other here: they go into a queue the engine reads from, and the frame loop goes on. Behind a
     * slow engine (the web app writes every chunk of a download to IndexedDB before it takes the next) the sender's
     * window (8 MiB) sits in that queue, and a range preview (docs/PROTOCOL.md §12.5), which the player is waiting for,
     * would be handled last: after the whole window, seconds on a phone. Range streams'
     * chunks and their `blob_start`/`blob_range_none` are handled first (their order among themselves is kept); everything else
     * keeps its order exactly as before. How much may be queued is bounded by the window: acks wait while more than
     * half of it is queued (`tickInner`), and the frame loop stops at twice the window.
     */
    async deliver(p, d) {
      if (d.blob) {
        if (!p.up) return;
        return this.rxQueue(p, d.stream >= RANGE_STREAM_MIN, d.data.length, () => this.emit("blob", { peer: p.id, stream: d.stream, offset: d.offset, data: d.data }));
      }
      if (d.kind === KIND_APP) {
        if (!p.up) return;
        let msg;
        try { msg = JSON.parse(td.decode(d.body)); } catch (e) { this.emit("undecodable", { peer: p.id, error: e.message, body: d.body }); return; }
        const hi = !!msg && (msg.t === "blob_range_none" || (msg.t === "blob_start" && msg.stream >= RANGE_STREAM_MIN));
        return this.rxQueue(p, hi, d.body.length, () => this.emit("message", { peer: p.id, msg }));
      }
      let v;
      try { v = JSON.parse(td.decode(d.body)); } catch (_) { return; }
      // A goodbye keeps its place: what the peer sent before it is handled first (the rest of the control messages do not wait).
      if (v.c === "bye" && p.up) return this.rxQueue(p, false, 0, () => this.onCtl(p, v));
      await this.onCtl(p, v);
    }
    async rxQueue(p, hi, n, run) {
      const dq = p.dq;
      (hi ? dq.hi : dq.lo).push({ run, n, epoch: p.epoch });
      dq.bytes += n;
      this.rxDrain(p);
      while (dq.bytes > 2 * this.window && p.up) await new Promise((res) => dq.space.push(res));
    }
    /** One handler at a time per peer (as the frame loop did before), range streams first. Items of a peer that went down are dropped. */
    async rxDrain(p) {
      const dq = p.dq;
      if (dq.running) return;
      dq.running = true;
      try {
        for (;;) {
          const it = dq.hi.shift() || dq.lo.shift();
          if (!it) break;
          dq.bytes -= it.n;
          if (dq.space.length && dq.bytes <= 2 * this.window) for (const res of dq.space.splice(0)) res();
          if (!p.up || p.epoch !== it.epoch) continue;
          let r = null;
          try { r = it.run(); } catch (e) { console.error(e); }
          if (r) { p.rxBusySince = now(); try { await r; } catch (e) { console.error(e); } finally { p.rxBusySince = null; } }
        }
      } finally { dq.running = false; }
    }
    async onCtl(p, v) {
      switch (v.c) {
        case "open": await this.onOpen(p, v); break;
        case "bye": this.peerDown(p, "bye", true); break;
        case "sdp": await this.onSdp(p, v); break;
        case "cand":
          if (p.pc && v.cand) {
            const c = { candidate: v.cand, sdpMid: v.mid ?? "0" };
            if (p.pc.remoteDescription) await p.pc.addIceCandidate(c).catch(() => {});
            else p.pendingCands.push(c);
          }
          break;
        case "rtc_close":
          if (p.pc) this.dropDirect(p, "peer closed direct path", false);
          p.directNext = now() + p.directBackoff;
          break;
      }
    }
    queueCtl(p, v) { p.ctlq.push(...fragments(KIND_CTL, te.encode(JSON.stringify(v)))); this.pump(p); }

    // ---------------- direct path
    newPc(p) {
      const stun = this.cfg.stun === undefined ? "stun.cloudflare.com:3478" : this.cfg.stun;
      const pc = new RTCPeerConnection({ iceServers: stun ? [{ urls: "stun:" + stun }] : [] });
      p.pc = pc;
      p.pendingCands = [];
      p.directDeadline = now() + this.t.ice;
      pc.onicecandidate = (e) => { if (p.pc === pc && p.up) this.queueCtl(p, { c: "cand", cand: e.candidate ? e.candidate.candidate : "", mid: e.candidate ? e.candidate.sdpMid : null }); };
      pc.onconnectionstatechange = () => { if (p.pc === pc && (pc.connectionState === "failed" || pc.connectionState === "closed")) this.dropDirect(p, "ice " + pc.connectionState, true); };
      pc.oniceconnectionstatechange = () => { if (p.pc === pc && pc.iceConnectionState === "disconnected") this.dropDirect(p, "ice disconnected", true); };
      pc.ondatachannel = (e) => this.setupDc(p, pc, e.channel);
      return pc;
    }
    setupDc(p, pc, dc) {
      dc.binaryType = "arraybuffer";
      dc.bufferedAmountLowThreshold = this.dcLow;
      dc.onopen = () => {
        if (p.pc !== pc) return;
        p.dc = dc;
        p.dcOpen = true;
        p.directDeadline = null;
        p.directBackoff = this.t.directRetry;
        p.lastRxDirect = now();
        if (p.path !== "direct") { p.path = "direct"; this.emit("path", { peer: p.id, path: "direct" }); }
        this.pump(p);
      };
      dc.onbufferedamountlow = () => this.pump(p);
      dc.onmessage = (e) => { if (p.pc === pc && !this.blockDirect) this.onFrame(p.id, new Uint8Array(e.data), true); };
      dc.onclose = () => { if (p.pc === pc) this.dropDirect(p, "channel closed", true); };
    }
    async maybeOffer(p) {
      if (!this.directAllowed || !p.up || !p.ready || p.pc || now() < p.directNext || this.id >= p.id) return;
      const pc = this.newPc(p);
      this.setupDc(p, pc, pc.createDataChannel("gleanash", { ordered: true }));
      try {
        await pc.setLocalDescription(await pc.createOffer());
        if (p.pc === pc) this.queueCtl(p, { c: "sdp", type: "offer", sdp: pc.localDescription.sdp });
      } catch (_) { this.dropDirect(p, "offer failed", true); }
    }
    async onSdp(p, v) {
      if (v.type === "offer") {
        if (!this.directAllowed) { this.queueCtl(p, { c: "rtc_close" }); return; }
        if (p.pc) this.dropDirect(p, "new offer", false);
        const pc = this.newPc(p);
        try {
          await pc.setRemoteDescription({ type: "offer", sdp: v.sdp });
          await pc.setLocalDescription(await pc.createAnswer());
          if (p.pc !== pc) return;
          this.queueCtl(p, { c: "sdp", type: "answer", sdp: pc.localDescription.sdp });
          for (const c of p.pendingCands.splice(0)) await pc.addIceCandidate(c).catch(() => {});
        } catch (_) { this.dropDirect(p, "bad offer", true); }
      } else if (p.pc && v.type === "answer") {
        const pc = p.pc;
        try {
          await pc.setRemoteDescription({ type: "answer", sdp: v.sdp });
          for (const c of p.pendingCands.splice(0)) await pc.addIceCandidate(c).catch(() => {});
        } catch (_) { if (p.pc === pc) this.dropDirect(p, "bad answer", true); }
      }
    }
    closeDirect(p) {
      const pc = p.pc;
      p.pc = null;
      p.dc = null;
      p.dcOpen = false;
      if (pc) { try { pc.close(); } catch (_) { /* closed */ } }
    }
    dropDirect(p, why, tell) {
      if (!p.pc) return;
      this.closeDirect(p);
      p.directDeadline = null;
      p.directNext = now() + p.directBackoff;
      p.directBackoff = Math.min(p.directBackoff * 2, this.t.directRetryMax);
      if (p.path === "direct") { p.path = "tunnel"; this.emit("path", { peer: p.id, path: "tunnel" }); }
      // A batch sealed for the direct path must not be flushed to the relay: its
      // frames are still in the unacked buffer, which retransmit re-sends (or
      // drops by resetting the session when one is a large BLOB).
      p.batch = []; p.batchLen = 0;
      if (tell && p.up) this.queueCtl(p, { c: "rtc_close" });
      this.retransmit(p);
    }

    // ---------------- sending
    sendRaw(p, f) {
      if (!this.toRelay(p.id, f) && p.dcOpen && !this.blockDirect) p.dc.send(f);
      p.lastTx = now();
    }
    sendSession(p, f) {
      p.lastTx = now();
      if (p.path === "direct") {
        if (!p.dcOpen || this.blockDirect) return !!this.blockDirect;
        try { p.dc.send(f); return true; } catch (_) { return false; }
      }
      if (f.length > BATCH_MAX / 2) {
        if (!this.flushBatch(p)) return false;
        return this.toRelay(p.id, f);
      }
      if (p.batchLen + 4 + f.length > BATCH_MAX && !this.flushBatch(p)) return false;
      p.batch.push(f);
      p.batchLen += 4 + f.length;
      return true;
    }
    flushBatch(p) {
      if (!p.batch.length) return true;
      let f;
      if (p.batch.length === 1) f = p.batch[0];
      else { const parts = [[T.BATCH]]; for (const x of p.batch) parts.push(u32(x.length), x); f = cat(...parts); }
      if (this.toRelay(p.id, f)) { p.batch = []; p.batchLen = 0; return true; }
      if (!this.relayUp) { p.batch = []; p.batchLen = 0; return true; } // resent later from the unacked buffer
      return false;
    }
    writable(p) {
      if (p.path === "direct") return p.dcOpen && p.dc.readyState === "open" && p.dc.bufferedAmount < this.dcHigh;
      return this.relayWritable();
    }
    /**
     * Drop the session and everything queued on it (a path change made a queued
     * frame illegal for the tunnel, §5.3) without closing the peer connection or
     * the relay socket. A fresh handshake follows; onOpen then reports
     * peer_down/peer_up because p.up is still true and p.prev is null, so the
     * sync layer re-applies its policy.
     */
    resetSession(p) {
      p.sess = null;
      p.prev = null;
      p.ready = false;
      p.resend = []; p.ctlq = []; p.msgq = []; p.blobq = [];
      p.batch = []; p.batchLen = 0;
      dropInit(p);
      dropResp(p);
      p.nextInitAt = now();
      p.used = 0;
      for (const w of p.waiters.splice(0)) w.reject(new Error("NotConnected"));
    }
    retransmit(p) {
      const s = p.sess;
      if (!s) return;
      // No ordering trick can drop one unacked frame, so if a BLOB is too large
      // for the relay, discard the whole session and re-handshake instead of
      // sending it (the sync layer re-applies its policy after peer_up).
      if (p.path === "tunnel" && s.unacked.some((x) => x.f[0] === T.BLOB && blobOverCap(x.f))) {
        this.resetSession(p);
        return;
      }
      p.lastProgress = now();
      this.stats.retransmits++;
      for (const x of s.unacked) { if (!this.sendSession(p, x.f)) break; this.stats.retransmittedFrames++; }
      this.flushBatch(p);
    }
    /** Seal and send queued units while the window and the path allow (one pump per peer at a time). */
    async pump(p) {
      if (p.pumping) { p.pumpAgain = true; return; }
      p.pumping = true;
      try {
        do {
          p.pumpAgain = false;
          for (;;) {
            const s = p.sess;
            if (!s || this.closed) break;
            if (!this.writable(p)) { this.stats.stopPath = (this.stats.stopPath || 0) + 1; break; }
            let q;
            if (p.resend.length) q = p.resend;
            else if (p.ctlq.length) q = p.ctlq;
            else if (!p.ready || !p.up) break;
            else if (p.msgq.length) q = p.msgq;
            else if (p.blobq.length) q = p.blobq;
            else { this.stats.stopEmpty = (this.stats.stopEmpty || 0) + 1; break; }
            // A unit resting on the tunnel that the relay would refuse: drop the
            // session rather than seal a frame that gets us closed with 4031.
            if (p.path === "tunnel" && !q[0].plain && q[0].offset + q[0].data.length > RELAY_BLOB_CAP) {
              this.resetSession(p);
              return;
            }
            if (!s.fits(unitLen(q[0]), this.window)) { this.stats.stopWindow = (this.stats.stopWindow || 0) + 1; break; }
            const u = q.shift();
            if (s.inflight === 0) p.lastProgress = now();
            const f = await s.seal(u);
            if (p.sess !== s) break;
            this.sendSession(p, f);
          }
          this.flushBatch(p);
        } while (p.pumpAgain);
      } finally { p.pumping = false; }
    }

    // ---------------- timers
    async tick() {
      if (this.closed || this.ticking) return;
      this.ticking = true;
      try { await this.tickInner(); } catch (e) { console.error(e); } finally { this.ticking = false; }
    }
    async tickInner() {
      const t = this.t;
      const n = now();
      if (this.relayUp && this.ws) {
        if (n - this.lastPing > t.relayKeepalive) { this.lastPing = n; try { this.ws.send("ping"); } catch (_) { /* closing */ } }
        if (n - this.lastRelayRx > t.relayDead) { const ws = this.ws; this.ws = null; try { ws.close(); } catch (_) { /* gone */ } this.relayDown("timeout"); }
      }
      for (const p of [...this.peersMap.values()]) {
        if (p.directDeadline && n > p.directDeadline) this.dropDirect(p, "ice timeout", true);
        this.maybeOffer(p);
        if (!p.onRelay && !p.dcOpen && p.leftAt !== null && n - p.leftAt > t.leaveGrace) { this.peerDown(p, "left", true); continue; }
        if ((p.up || p.sess) && n - p.lastRx > t.peerTimeout) { this.peerDown(p, "timeout", true); continue; }
        if (!p.sess && !p.up && !p.onRelay && !p.hsInit && !p.hsResp && n - p.lastRx > t.peerTimeout) { dropInit(p); dropResp(p); this.peersMap.delete(p.id); continue; }
        if (p.hsResp && n - p.hsResp.at > t.handshakeMax) dropResp(p);
        if (p.hsInit && n - p.hsInit.at > p.hsBackoff) { dropInit(p); p.hsBackoff = Math.min(p.hsBackoff * 2, t.handshakeMax); p.nextInitAt = n; }
        if (p.nextInitAt !== null && n >= p.nextInitAt && !p.hsInit && (p.onRelay || p.dcOpen)) {
          p.nextInitAt = null;
          const marker = { at: n, st: null };
          p.hsInit = marker;
          const r = await initiate(this.ctx, this.id, p.id);
          if (p.hsInit === marker) { marker.st = r.state; this.sendRaw(p, r.frame); }
        }
        const s = p.sess;
        if (!s) continue;
        // Acks give the sender's window back: not while the application is stuck on one chunk (hold) or more than half
        // of the window is queued here (the queue behind a slow writer: `deliver`); an ack for chunks that are queued
        // but not handled yet is all right, they are in memory and the window bounds them.
        const stuck = p.rxBusySince !== null && n - p.rxBusySince > 1000;
        // While a range preview is asked for (`blob_range` sent a moment ago) the holder needs window to send it, and the
        // download in front of it uses all of it: acks then wait only for a full window of queued chunks (memory: at most
        // twice the window with what is in flight), else for half of it.
        const backlog = p.dq.bytes > (n < p.rangeUntil ? this.window : this.window / 2);
        const hold = stuck || backlog;
        const due = s.ackUrgent || s.sinceAck >= t.ackBytes || (s.ackPendingSince !== null && n - s.ackPendingSince >= t.ackDelay);
        if (due && !hold) { this.stats.acksSent++; this.sendSession(p, await s.makeAck(0)); }
        else if (hold && n - p.lastTx > 1000) this.sendSession(p, await s.makeHoldAck());
        if (n - p.lastTx > t.peerKeepalive && n - p.lastRx > t.peerKeepalive) this.sendSession(p, await (hold ? s.makeHoldAck(ACK_PING) : s.makeAck(ACK_PING)));
        const stalled = s.unacked.length > 0 && !p.peerHolds && n - p.lastProgress > t.rto;
        if (stalled) {
          if (p.path === "direct" && n - p.lastRxDirect > t.directStall) this.dropDirect(p, "direct path stalled", true);
          else this.retransmit(p);
        }
        this.flushBatch(p);
        this.pump(p);
      }
    }

    // ---------------- API
    peers() { return [...this.peersMap.values()].filter((p) => p.up).map((p) => p.id); }
    pathOf(peer) { const p = this.peersMap.get(peer); return p && p.up ? p.path : null; }
    send(peer, msg) {
      const p = this.peersMap.get(peer);
      if (!p || !p.up) throw new Error("NotConnected");
      if (msg && msg.t === "blob_range") p.rangeUntil = now() + RANGE_EAGER_MS; // see tickInner: acks give the preview its share of the window
      p.msgq.push(...fragments(KIND_APP, te.encode(JSON.stringify(msg))));
      this.pump(p);
    }
    /** Resolves once the chunk fits into the peer's window (backpressure); rejects if the peer goes down or on timeout. */
    sendBlob(peer, stream, offset, data, { timeout = 30000 } = {}) {
      const p = this.peersMap.get(peer);
      if (!p || !p.up) return Promise.reject(new Error("NotConnected"));
      if (data.length > MAX_BLOB) return Promise.reject(new Error("TooBig"));
      const epoch = p.epoch;
      const queue = () => { if (p.up && p.epoch === epoch) { p.blobq.push({ stream, offset, data: new Uint8Array(data) }); this.pump(p); } };
      if (p.waiters.length === 0 && (p.used === 0 || p.used + data.length <= this.window)) { p.used += data.length; queue(); return Promise.resolve(); }
      return new Promise((resolve, reject) => {
        const w = { n: data.length, resolve: () => { clearTimeout(w.timer); queue(); resolve(); }, reject: (e) => { clearTimeout(w.timer); reject(e); } };
        w.timer = setTimeout(() => { const i = p.waiters.indexOf(w); if (i >= 0) p.waiters.splice(i, 1); reject(new Error("WouldBlock")); }, timeout);
        p.waiters.push(w);
      });
    }
    trySendBlob(peer, stream, offset, data) {
      const p = this.peersMap.get(peer);
      if (!p || !p.up || data.length > MAX_BLOB) return false;
      if (p.waiters.length || !(p.used === 0 || p.used + data.length <= this.window)) return false;
      p.used += data.length;
      p.blobq.push({ stream, offset, data: new Uint8Array(data) });
      this.pump(p);
      return true;
    }
    setDirect(on) {
      this.directAllowed = !!on && typeof globalThis.RTCPeerConnection === "function";
      for (const p of this.peersMap.values()) {
        if (on) { p.directNext = now(); p.directBackoff = this.t.directRetry; } else if (p.pc) this.dropDirect(p, "direct disabled", true);
      }
    }
    /** After a "duplicate" event: reconnect with a new device id (new peer id). */
    async rejoin(device) {
      this.cfg.device = device;
      this.id = await peerIdFor(this.cfg.secrets.psk, device);
      this.parked = false;
      this.connectRelay();
    }
    async close() {
      if (this.closed) return;
      for (const p of this.peersMap.values()) {
        if (p.up && p.sess) { p.ctlq.push(...fragments(KIND_CTL, te.encode('{"c":"bye"}'))); await this.pump(p); }
      }
      this.closed = true;
      clearInterval(this.timer);
      clearTimeout(this.reconnectTimer);
      for (const p of this.peersMap.values()) { dropInit(p); dropResp(p); this.closeDirect(p); for (const w of p.waiters.splice(0)) w.reject(new Error("Closed")); }
      const ws = this.ws;
      this.ws = null;
      if (ws) { await new Promise((r) => setTimeout(r, 50)); try { ws.close(1000); } catch (_) { /* gone */ } }
    }
    /** Test hooks. */
    get test() {
      return {
        relayReconnect: () => { if (this.ws) { this.reconnectNow = true; this.ws.close(); } },
        blockDirect: (on) => { this.blockDirect = !!on; },
      };
    }
  }

  /** Join a relay room. cfg: { relay, secrets: {room, psk}, device, kind, instance?, peerId?, stun?, direct?, window?, timeouts? } */
  const connect = (cfg) => new Net(cfg).start();

  // ------------------------------------------------------------------ pairing
  async function pairNet(relay, secrets, kind, timeouts) {
    return connect({ relay, secrets, device: "pair-" + hex(rnd(6)), kind, peerId: "p" + hex(rnd(8)), direct: false, timeouts });
  }
  /** Existing device: { code: "XXXX-XXXX-XXXX", done: Promise<{kind,name}>, cancel() }. */
  // `member` (membership, docs/PROTOCOL.md §9.4): async (pair_hello) => fields to add to the
  // bundle (certificate or admission, documents, links); throwing refuses the device. The hello
  // it gets has `session` = {room, offer, join} as this side sees it (a re-pair's proof covers it).
  /** Resolve once the relay is up (the code must not appear before the offerer is in the room). */
  function waitRelay(net, timeout = 10000) {
    return new Promise((resolve, reject) => {
      let done = false;
      const finish = (ok) => {
        if (done) return;
        done = true;
        clearTimeout(t);
        clearInterval(check);
        ok ? resolve() : reject(new Error("Relay"));
      };
      const check = setInterval(() => { if (net.roomPresence() !== null) finish(true); }, 50);
      const t = setTimeout(() => finish(false), timeout);
      net.on("relay", ({ up }) => { if (up && net.roomPresence() !== null) finish(true); });
    });
  }
  async function pairOffer({ relay, bundle, kind = "web", expiry = 600000, maxFailures = 5, code, iter = PAIR_ITER, timeouts, member }) {
    code = code ? normalizeCode(code) : newCode();
    if (!code) throw new Error("BadCode");
    const secrets = await secretsFromCode(code, iter);
    const net = await pairNet(relay, secrets, kind, timeouts);
    try {
      await waitRelay(net);
    } catch (e) {
      await net.close();
      throw e;
    }
    let finish;
    const done = new Promise((resolve, reject) => { finish = (err, v) => { clearTimeout(timer); net.close(); if (err) reject(new Error(err)); else resolve(v); }; });
    const timer = setTimeout(() => finish("Expired"), expiry);
    let serving = null, used = false, failures = 0, over = false;
    const end = (err, v) => { if (!over) { over = true; finish(err, v); } };
    net.on("auth_failed", () => { if (++failures >= maxFailures) end("TooManyAttempts"); });
    net.on("message", ({ peer, msg }) => {
      if (msg.t === "pair_hello") {
        if ((serving && serving.peer !== peer) || (!serving && used)) { net.send(peer, { t: "pair_refused", why: "used" }); return; }
        used = true;
        serving = { peer, kind: String(msg.kind || ""), name: String(msg.name || "") };
        if (!member) { net.send(peer, { ...bundle, t: "pair_bundle" }); return; }
        const session = { room: secrets.room, offer: net.id, join: peer };
        Promise.resolve().then(() => member({ ...msg, session })).then((extra) => net.send(peer, { ...bundle, ...extra, t: "pair_bundle" }), (e) => {
          net.send(peer, { t: "pair_refused", why: "member" });
          serving.confirmed = true; // over: its leaving now says nothing new
          // Let the refusal leave before closing, else the other device waits for nothing.
          setTimeout(() => end("Protocol: " + (e && e.message || e)), 200);
        });
      } else if (msg.t === "pair_done" && serving && serving.peer === peer) {
        net.send(peer, { t: "pair_bye" });
        const joined = { kind: serving.kind, name: serving.name };
        serving.confirmed = true;
        // Let the goodbye leave before closing.
        setTimeout(() => end(null, joined), 200);
      }
    });
    net.on("peer_down", ({ peer }) => { if (serving && serving.peer === peer && !serving.confirmed) end("Protocol: new device left before confirming"); });
    return { code: formatCode(code), done, cancel: () => end("Cancelled") };
  }
  /** New device: resolves to the bundle (wrapped DK etc.). */
  // NoOffer: the relay said the code's room stayed empty for absentGrace (a
  // wrong, expired or used code; the offer leaves its room when it ends).
  // NotFound: someone was there but never answered within `timeout`.
  // `hello`: fields for pair_hello (membership: v, sign, rk; a re-pair adds repair: true, chain, proof),
  // or an async (session = {room, offer, join}) => fields, once the offering device is there.
  // RelayDown: the relay never said `welcome` within relayWait (down, or not reachable from here): neither a wrong code nor an absent device.
  async function pairJoin({ relay, code, kind = "web", name = "", timeout = 60000, absentGrace = 4000, relayWait = 10000, iter = PAIR_ITER, timeouts, hello = {} }) {
    const c = normalizeCode(code);
    if (!c) throw new Error("BadCode");
    const secrets = await secretsFromCode(c, iter);
    const net = await pairNet(relay, secrets, kind, timeouts);
    return new Promise((resolve, reject) => {
      let offerer = null, over = false, emptySince = null;
      const started = Date.now();
      const end = async (err, v) => { if (over) return; over = true; clearTimeout(timer); clearInterval(watch); await net.close(); if (err) reject(new Error(err)); else resolve(v); };
      const timer = setTimeout(() => end("NotFound"), timeout);
      const watch = setInterval(() => {
        if (offerer) return;
        if (net.roomPresence() === null && Date.now() - started >= relayWait) { end("RelayDown"); return; }
        if (net.roomPresence() === 0) {
          if (emptySince === null) emptySince = Date.now();
          if (Date.now() - emptySince >= absentGrace) end("NoOffer");
        } else emptySince = null;
      }, 200);
      net.on("peer_up", ({ peer }) => {
        if (offerer) return;
        offerer = peer;
        Promise.resolve()
          .then(() => (typeof hello === "function" ? hello({ room: secrets.room, offer: peer, join: net.id }) : hello))
          .then((h) => { if (!over) net.send(peer, { ...h, t: "pair_hello", kind, name }); }, (e) => end("Protocol: " + (e && e.message || e)));
      });
      net.on("message", ({ peer, msg }) => {
        if (peer !== offerer) return;
        if (msg.t === "pair_bundle") {
          const b = { ...msg };
          delete b.t;
          if (typeof b.lib !== "string" || typeof b.wrapped_dk !== "string") { end("Protocol: bad bundle"); return; }
          net.send(peer, { t: "pair_done" });
          const fin = () => end(null, b);
          const tm = setTimeout(fin, 3000);
          net.on("message", ({ msg: m }) => { if (m.t === "pair_bye") { clearTimeout(tm); fin(); } });
          net.on("peer_down", () => { clearTimeout(tm); fin(); });
        } else if (msg.t === "pair_refused") end(msg.why === "member" ? "Protocol: the offering device refused this device" : "Used");
      });
    });
  }

  return {
    connect, secretsFromDk, secretsFromCode, peerIdFor, randomPeerId, repairProof, repairProofOk, relayQrForm, relayFromQr, relayQrEncode, relayQrTag, relayQrOk, relayQrParams, pairLinkExtra, newCode, formatCode, normalizeCode, pairOffer, pairJoin, PAIR_ITER,
    // Exposed for tests and the vectors (docs/PROTOCOL.md §11).
    _: { hex, unhex, cat, hkdf384Salt, hmac384, hmacKey384, sha384, initiate, respond, finish, confirm, newMlKem, sealData, sealBlob, sealAck, openFrame, openAck, fragments, Session, b64url, aesKey, Net },
  };
})();
if (typeof module !== "undefined" && module.exports) module.exports = HNet;
