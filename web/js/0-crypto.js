"use strict";
// End-to-end encryption with the browser's Web Crypto, byte for byte the
// formats of the desktop app (src/crypto.rs; cross-checked by
// web/tests/parity.mjs + wasm/tests/parity.rs):
//
// - password key  MK  = PBKDF2-HMAC-SHA384(password, salt, iter, 32 bytes)
// - wrapping key  KEK = HKDF-SHA384(MK, info "gleanash kek")
//   (since format v3: SHA-384 wherever a key is derived; the content hash stays SHA-256)
// - data key      DK  = 32 random bytes; key bundle {salt, iter, wrapped_dk}
//                       with wrapped_dk = seal(KEK, "gleanash:dk", DK)
// - seal(key, aad, data) = nonce(12) ‖ AES-256-GCM(key, nonce, data, aad)
// - record version = base64(seal(key, "gleanash:<item|folder|vault|meta|device>:"+id, JSON))
// - original / preview = segmented file under the item file key, AAD "gleanash:original:"+id /
//   "gleanash:thumb:"+id (docs/FILE_FORMAT.md); the older one-message format seal(fk, aad, bytes) is read only
// - folder password (vault record kid): key = PBKDF2(password, salt, iter);
//   check = base64(seal(key, "gleanash:lock:"+kid, "ok"))
//
// Keys stay non-extractable CryptoKeys. The raw DK exists only for a moment
// (new library, unwrapping after pairing, password change) and is wiped.
const HCrypto = (() => {
  const t = (k) => (typeof globalThis.t === "function" ? globalThis.t(k) : k);
  const te = new TextEncoder();
  const td = new TextDecoder();
  const subtle = () => {
    if (!globalThis.crypto || !globalThis.crypto.subtle) throw new Error(t("이 주소에서는 암호화를 쓸 수 없습니다 (https 주소로 열어 주세요)"));
    return globalThis.crypto.subtle;
  };
  const ITER = 600000;
  const random = (n) => globalThis.crypto.getRandomValues(new Uint8Array(n));

  function b64e(u8) {
    let s = "";
    for (let i = 0; i < u8.length; i += 0x8000) s += String.fromCharCode.apply(null, u8.subarray(i, i + 0x8000));
    return btoa(s);
  }
  function b64d(s) {
    const bin = atob(String(s).trim());
    const u = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
    return u;
  }

  async function pbkdf2(password, salt, iter) {
    const k = await subtle().importKey("raw", te.encode(password), "PBKDF2", false, ["deriveBits"]);
    return new Uint8Array(await subtle().deriveBits({ name: "PBKDF2", hash: "SHA-384", salt, iterations: iter }, k, 256));
  }
  async function hkdf(mk, info) {
    const k = await subtle().importKey("raw", mk, "HKDF", false, ["deriveBits"]);
    return new Uint8Array(await subtle().deriveBits({ name: "HKDF", hash: "SHA-384", salt: new Uint8Array(0), info: te.encode(info) }, k, 256));
  }
  /** AES-256-GCM key, not extractable. */
  const aesKey = (raw) => subtle().importKey("raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]);

  async function seal(key, aad, data, nonce) {
    nonce = nonce || random(12);
    const ct = new Uint8Array(await subtle().encrypt({ name: "AES-GCM", iv: nonce, additionalData: te.encode(aad) }, key, data));
    const out = new Uint8Array(12 + ct.length);
    out.set(nonce);
    out.set(ct, 12);
    return out;
  }
  async function open(key, aad, sealed) {
    if (!sealed || sealed.length < 28) return null;
    try {
      return new Uint8Array(await subtle().decrypt({ name: "AES-GCM", iv: sealed.subarray(0, 12), additionalData: te.encode(aad) }, key, sealed.subarray(12)));
    } catch (_) {
      return null;
    }
  }

  // ---------------------------------------------------------------- library key bundle
  async function kek(password, saltB64, iter) {
    const mk = await pbkdf2(password, b64d(saltB64), iter);
    const k = await hkdf(mk, "gleanash kek");
    mk.fill(0);
    const key = await aesKey(k);
    k.fill(0);
    return key;
  }
  /** A key bundle for the raw data key under a (new) password. */
  async function newBundle(password, rawDk, iter = ITER) {
    const salt = b64e(random(16));
    const k = await kek(password, salt, iter);
    return { salt, iter, wrapped_dk: b64e(await seal(k, "gleanash:dk", rawDk)) };
  }
  /**
   * `bundle` with the backup key BK added: `wrapped_bk` under the
   * password's key (the one `wrapped_dk` is under) and `bk` under the library key of the bundle's base epoch.
   * `rawBaseDk` and `rawBk` are 32 bytes; neither is wiped here.
   */
  async function withBk(bundle, password, rawBaseDk, rawBk) {
    const k = await kek(password, bundle.salt, bundle.iter);
    return { ...bundle, wrapped_bk: b64e(await seal(k, "gleanash:bk", rawBk)), bk: b64e(await seal(await aesKey(rawBaseDk), "gleanash:bk", rawBk)) };
  }
  /** The raw backup key `sealedB64` (`bk`, or the library record's `bk.<epoch id>`) holds under the library key `rawDk`, else null. */
  async function openBk(rawDk, sealedB64) {
    try {
      const raw = await open(await aesKey(rawDk), "gleanash:bk", b64d(sealedB64));
      return raw && raw.length === 32 ? raw : null;
    } catch (_) {
      return null;
    }
  }
  /** The raw backup key a password opens from a bundle (`wrapped_bk`), else null. */
  async function openBundleBk(password, bundle) {
    try {
      if (!bundle.wrapped_bk) return null;
      const raw = await open(await kek(password, bundle.salt, bundle.iter), "gleanash:bk", b64d(bundle.wrapped_bk));
      return raw && raw.length === 32 ? raw : null;
    } catch (_) {
      return null;
    }
  }
  /** The library record's field of the backup key of key epoch `eid` (a rekey's issuer writes it with the forward link). */
  const bkField = (eid) => "bk." + eid;
  /** The raw data key if the password fits (GCM checks it), else null. Wipe it after use. */
  async function openBundleRaw(password, bundle) {
    try {
      const raw = await open(await kek(password, bundle.salt, bundle.iter), "gleanash:dk", b64d(bundle.wrapped_dk));
      return raw && raw.length === 32 ? raw : null;
    } catch (_) {
      return null;
    }
  }

  // ---------------------------------------------------------------- records
  const WORD = { i: "item", f: "folder", v: "vault", n: "meta", d: "device" };
  const recordAad = (kind, id) => `gleanash:${WORD[kind] || kind}:${id}`;
  const sealRecord = async (key, kind, id, json) => b64e(await seal(key, recordAad(kind, id), te.encode(json)));
  async function openRecord(key, kind, id, sealedB64) {
    let bytes;
    try { bytes = b64d(sealedB64); } catch (_) { return null; }
    const p = await open(key, recordAad(kind, id), bytes);
    if (!p) return null;
    try { return td.decode(p); } catch (_) { return null; }
  }

  // ---------------------------------------------------------------- folder passwords (vault records)
  async function newLock(kid, password, iter = ITER) {
    const salt = random(16);
    const raw = await pbkdf2(password, salt, iter);
    const key = await aesKey(raw);
    raw.fill(0);
    const check = b64e(await seal(key, "gleanash:lock:" + kid, te.encode("ok")));
    return { lock: { salt: b64e(salt), iter, check }, key };
  }
  /** The key of vault record `kid` if the password is right, else null. */
  async function openLock(kid, lock, password) {
    try {
      const raw = await pbkdf2(password, b64d(lock.salt), lock.iter);
      const key = await aesKey(raw);
      raw.fill(0);
      const p = await open(key, "gleanash:lock:" + kid, b64d(lock.check));
      return p && td.decode(p) === "ok" ? key : null;
    } catch (_) {
      return null;
    }
  }

  // ---------------------------------------------------------------- files
  const newFileKey = () => b64e(random(32));
  const fileKeys = new Map();
  async function fileKey(fk) {
    let k = fileKeys.get(fk);
    if (!k) {
      k = await aesKey(b64d(fk));
      if (fileKeys.size > 2000) fileKeys.clear();
      fileKeys.set(fk, k);
    }
    return k;
  }
  const fileAad = (id, kind) => `gleanash:${kind}:${id}`;
  /** The legacy one-message format (read only; vectors). kind: "original" | "thumb" */
  const sealFileLegacy = async (fk, id, kind, data, nonce) => seal(await fileKey(fk), fileAad(id, kind), data, nonce);

  // ---------------------------------------------------------------- segmented files (docs/FILE_FORMAT.md)
  // header = MAGIC(8) ‖ 02 ‖ L ‖ salt(16) ‖ prefix(7); K = HKDF-SHA384(fk, salt, "gleanash:seg2:<L>:<aad>");
  // segment i = AES-256-GCM(K, prefix ‖ BE32(i) ‖ last, P_i, no AAD). Web Crypto has no streaming AES-GCM:
  // one encrypt/decrypt call per segment. A source is {size, read(off, len) → Promise<Uint8Array>}.
  const SEG_MAGIC = Uint8Array.of(0x89, 0x47, 0x4c, 0x53, 0x45, 0x47, 0x0d, 0x0a);
  const SEG_HEADER = 33, SEG_TAG = 16, SEG_LOG = 16, SEG_VERSION = 2, BLOCK_BYTES = 4 << 20;
  function isSegmented(b) {
    if (!b || b.length < 9) return false;
    for (let i = 0; i < 8; i++) if (b[i] !== SEG_MAGIC[i]) return false;
    return b[8] === SEG_VERSION;
  }
  function segHeader(b) {
    if (b.length < SEG_HEADER || !isSegmented(b) || b[9] < 10 || b[9] > 24) return null;
    return { segLog: b[9], salt: b.slice(10, 26), prefix: b.slice(26, 33) };
  }
  function headerBytes(h) {
    const b = new Uint8Array(SEG_HEADER);
    b.set(SEG_MAGIC); b[8] = SEG_VERSION; b[9] = h.segLog; b.set(h.salt, 10); b.set(h.prefix, 26);
    return b;
  }
  /** {segLog, plain, n} of a sealed length, or null if no file has it. */
  function segGeometry(segLog, sealedLen) {
    const s = 2 ** segLog, t = s + SEG_TAG, body = sealedLen - SEG_HEADER;
    if (body < SEG_TAG) return null;
    const n = Math.ceil(body / t), r = body - (n - 1) * t;
    if (r < SEG_TAG || (n > 1 && r === SEG_TAG) || n > 2 ** 32) return null;
    return { segLog, plain: body - n * SEG_TAG, n };
  }
  const sealedLength = (plain, segLog = SEG_LOG) => SEG_HEADER + plain + Math.max(1, Math.ceil(plain / 2 ** segLog)) * SEG_TAG;
  const segKeys = new Map();
  async function segCipher(fk, aad, h) {
    const ck = fk + "|" + aad + "|" + b64e(h.salt) + "|" + h.segLog;
    let key = segKeys.get(ck);
    if (!key) {
      const raw = typeof fk === "string" ? b64d(fk) : fk;
      const ikm = await subtle().importKey("raw", raw, "HKDF", false, ["deriveKey"]);
      key = await subtle().deriveKey({ name: "HKDF", hash: "SHA-384", salt: h.salt, info: te.encode(`gleanash:seg2:${h.segLog}:${aad}`) }, ikm, { name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
      if (segKeys.size > 500) segKeys.clear();
      segKeys.set(ck, key);
    }
    return { key, prefix: h.prefix, segLog: h.segLog };
  }
  function segNonce(prefix, i, last) {
    const n = new Uint8Array(12);
    n.set(prefix);
    new DataView(n.buffer).setUint32(7, i);
    n[11] = last ? 1 : 0;
    return n;
  }
  const segError = (i) => Object.assign(new Error(`segment ${i} does not open with this key`), { segment: i, notAuthentic: true });
  async function openSegment(c, i, last, ct) {
    try { return new Uint8Array(await subtle().decrypt({ name: "AES-GCM", iv: segNonce(c.prefix, i, last) }, c.key, ct)); } catch (_) { throw segError(i); }
  }
  const bytesSource = (u8) => ({ size: u8.length, read: async (o, l) => u8.subarray(o, o + l) });
  const blobSource = (blob) => ({ size: blob.size, read: async (o, l) => new Uint8Array(await blob.slice(o, o + l).arrayBuffer()) });
  const asSource = (x) => (x instanceof Uint8Array ? bytesSource(x) : typeof Blob !== "undefined" && x instanceof Blob ? blobSource(x) : x);

  /**
   * Seal `src` (Uint8Array, Blob or source) segment by segment; each sealed piece goes to `sink(u8)` (awaited)
   * in order (in blocks of segments). `onPlain(u8)` sees the plaintext (hashing). Returns the sealed length.
   * `h` (tests and vectors only): a fixed {segLog, salt, prefix}.
   */
  async function sealFileTo(fk, id, kind, src, sink, { onPlain, h } = {}) {
    src = asSource(src);
    h = h || { segLog: SEG_LOG, salt: random(16), prefix: random(7) };
    const c = await segCipher(fk, fileAad(id, kind), h);
    const s = 2 ** h.segLog, n = Math.max(1, Math.ceil(src.size / s));
    // Reads and writes go in blocks of up to BLOCK_SEGS segments (a Blob read and an OPFS write are each
    // a round trip to the browser process); the next block is read while this one is sealed.
    // Memory: two blocks (≤ 8 MiB with 64 KiB segments).
    const per = Math.max(1, Math.floor(BLOCK_BYTES / s)), blocks = Math.ceil(n / per);
    const readBlock = (k) => src.read(k * per * s, Math.min(per * s, Math.max(0, src.size - k * per * s)));
    let out = SEG_HEADER;
    const head = headerBytes(h);
    let next = readBlock(0);
    for (let k = 0; k < blocks; k++) {
      const block = await next;
      if (k + 1 < blocks) next = readBlock(k + 1);
      if (onPlain) onPlain(block);
      const first = k * per, count = Math.min(per, n - first);
      const cts = await Promise.all(Array.from({ length: count }, (_, j) => {
        const i = first + j;
        return subtle().encrypt({ name: "AES-GCM", iv: segNonce(c.prefix, i, i + 1 === n) }, c.key, block.subarray(j * s, Math.min((j + 1) * s, block.length)));
      }));
      let len = k === 0 ? head.length : 0;
      for (const x of cts) len += x.byteLength;
      const buf = new Uint8Array(len);
      let at = 0;
      if (k === 0) { buf.set(head); at = head.length; }
      for (const x of cts) { buf.set(new Uint8Array(x), at); at += x.byteLength; }
      await sink(buf);
      out += len - (k === 0 ? head.length : 0);
    }
    return out;
  }
  /** Seal a small file in memory (previews, tests): the sealed bytes. */
  async function sealFile(fk, id, kind, data, h) {
    const parts = [];
    await sealFileTo(fk, id, kind, data, async (u) => { parts.push(u); }, { h: h && h.segLog ? h : undefined });
    let len = 0;
    for (const p of parts) len += p.length;
    const out = new Uint8Array(len);
    let at = 0;
    for (const p of parts) { out.set(p, at); at += p.length; }
    return out;
  }
  /**
   * Open a sealed file (either format) from a source: a reader {len, legacy, readRange(off, len), copyTo(sink),
   * verify()} whose reads decrypt only the segments they cover and throw ({segment, notAuthentic}) at one that
   * does not open, never returning its bytes. Null if it is not a file of either format, or a legacy file
   * that does not open.
   */
  async function openFileReader(fk, id, kind, src) {
    src = asSource(src);
    const aad = fileAad(id, kind);
    const head = await src.read(0, Math.min(SEG_HEADER, src.size));
    if (!isSegmented(head)) {
      const plain = await open(await fileKey(fk), aad, await src.read(0, src.size));
      if (!plain) return null;
      return { len: plain.length, legacy: true, readRange: async (o, l) => plain.slice(o, o + l), copyTo: async (sink) => { await sink(plain); return plain.length; }, verify: async () => plain.length };
    }
    const h = segHeader(head), g = h && segGeometry(h.segLog, src.size);
    if (!g) return null;
    const c = await segCipher(fk, aad, h);
    const s = 2 ** g.segLog, t = s + SEG_TAG;
    let cache = null; // the last segment read: [i, bytes]
    async function segment(i) {
      if (cache && cache[0] === i) return cache[1];
      const plen = i + 1 < g.n ? s : g.plain - (g.n - 1) * s;
      const p = await openSegment(c, i, i + 1 === g.n, await src.read(SEG_HEADER + i * t, plen + SEG_TAG));
      cache = [i, p];
      return p;
    }
    return {
      len: g.plain, legacy: false, geometry: g, segment,
      async readRange(off, len) {
        if (off > g.plain) throw Object.assign(new Error("range starts past the end"), { range: true });
        const end = Math.min(off + len, g.plain);
        const out = new Uint8Array(Math.max(0, end - off));
        if (end <= off) return out;
        const i0 = Math.floor(off / s), i1 = Math.floor((end - 1) / s);
        if (i0 === i1) { const p = await segment(i0); out.set(p.subarray(off - i0 * s, end - i0 * s)); return out; }
        // Several segments: one read of their ciphertext, then one decrypt call each (in parallel).
        const base = SEG_HEADER + i0 * t, last = Math.min(SEG_HEADER + (i1 + 1) * t, src.size);
        const ct = await src.read(base, last - base);
        const ps = await Promise.all(Array.from({ length: i1 - i0 + 1 }, (_, j) => openSegment(c, i0 + j, i0 + j + 1 === g.n, ct.subarray(j * t, Math.min((j + 1) * t, ct.length)))));
        for (let j = 0; j < ps.length; j++) {
          const i = i0 + j, a = Math.max(off, i * s), b = Math.min(end, i * s + ps[j].length);
          out.set(ps[j].subarray(a - i * s, b - i * s), a - off);
        }
        cache = [i1, ps[ps.length - 1]];
        return out;
      },
      /** Every segment in order into `sink` (awaited; blocks of segments); stops at the first that does not open. */
      async copyTo(sink) {
        const per = Math.max(1, Math.floor(BLOCK_BYTES / s)), blocks = Math.ceil(g.n / per);
        const readBlock = (k) => { const a = SEG_HEADER + k * per * t; return src.read(a, Math.min(per * t, src.size - a)); };
        let next = readBlock(0);
        for (let k = 0; k < blocks; k++) {
          const ct = await next;
          if (k + 1 < blocks) next = readBlock(k + 1);
          const first = k * per, count = Math.min(per, g.n - first);
          const ps = await Promise.allSettled(Array.from({ length: count }, (_, j) => openSegment(c, first + j, first + j + 1 === g.n, ct.subarray(j * t, Math.min((j + 1) * t, ct.length)))));
          // In order: the authentic segments before the first that failed, then the failure.
          for (const p of ps) { if (p.status === "rejected") throw p.reason; await sink(p.value); }
        }
        return g.plain;
      },
      async verify() { return this.copyTo(async () => {}); },
    };
  }
  /** Does it open (streaming, one segment in memory)? The plaintext length, or null. */
  async function verifyFile(fk, id, kind, src) {
    try { const r = await openFileReader(fk, id, kind, src); return r ? await r.verify() : null; } catch (_) { return null; }
  }
  /** The whole plaintext of a sealed file held in memory (either format), or null. */
  async function openFile(fk, id, kind, data) {
    try {
      const r = await openFileReader(fk, id, kind, data);
      if (!r) return null;
      const out = new Uint8Array(r.len);
      let at = 0;
      await r.copyTo(async (p) => { out.set(p, at); at += p.length; });
      return out;
    } catch (_) { return null; }
  }

  // ---------------------------------------------------------------- incremental SHA-256 (content hash of large files)
  // Web Crypto digests only whole buffers; files larger than what is read into memory are hashed here while
  // they are sealed. Checked against crypto.subtle in web/tests/parity.mjs.
  const K256 = new Uint32Array([0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2]);
  function sha256() {
    const H = new Uint32Array([0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19]);
    const W = new Uint32Array(64), buf = new Uint8Array(64);
    let fill = 0, total = 0;
    function block(b, o) {
      for (let i = 0; i < 16; i++) W[i] = (b[o + 4 * i] << 24) | (b[o + 4 * i + 1] << 16) | (b[o + 4 * i + 2] << 8) | b[o + 4 * i + 3];
      for (let i = 16; i < 64; i++) {
        const x = W[i - 15], y = W[i - 2];
        W[i] = (((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3)) + W[i - 7] + (((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10)) + W[i - 16];
      }
      let a = H[0], b1 = H[1], c = H[2], d = H[3], e = H[4], f = H[5], g = H[6], h = H[7];
      for (let i = 0; i < 64; i++) {
        const t1 = (h + (((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7))) + ((e & f) ^ (~e & g)) + K256[i] + W[i]) | 0;
        const t2 = ((((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10))) + ((a & b1) ^ (a & c) ^ (b1 & c))) | 0;
        h = g; g = f; f = e; e = (d + t1) | 0; d = c; c = b1; b1 = a; a = (t1 + t2) | 0;
      }
      H[0] += a; H[1] += b1; H[2] += c; H[3] += d; H[4] += e; H[5] += f; H[6] += g; H[7] += h;
    }
    return {
      update(u8) {
        total += u8.length;
        let i = 0;
        if (fill) {
          const k = Math.min(64 - fill, u8.length);
          buf.set(u8.subarray(0, k), fill);
          fill += k;
          i = k;
          if (fill === 64) { block(buf, 0); fill = 0; }
        }
        for (; i + 64 <= u8.length; i += 64) block(u8, i);
        if (i < u8.length) { buf.set(u8.subarray(i), 0); fill = u8.length - i; }
      },
      digest() {
        const bits = total * 8, pad = new Uint8Array((fill < 56 ? 56 : 120) - fill + 8);
        pad[0] = 0x80;
        const dv = new DataView(pad.buffer);
        dv.setUint32(pad.length - 8, Math.floor(bits / 2 ** 32));
        dv.setUint32(pad.length - 4, bits >>> 0);
        this.update(pad);
        const out = new Uint8Array(32), ov = new DataView(out.buffer);
        for (let i = 0; i < 8; i++) ov.setUint32(4 * i, H[i]);
        return out;
      },
    };
  }

  // ---------------------------------------------------------------- identities and key epochs, format v4
  // The same formats as ident/src/lib.rs and gleanash-pqc, pinned by
  // ident/tests/vectors.json and pqc/tests/vectors_v4.json. The core (core.wasm) builds every signed text and AAD
  // and does all of the post-quantum cryptography (`pqc.*`, the desktop's own code):
  // - signature: pure ML-DSA-87 (FIPS 204), hedged, empty context, from a 32-byte seed.
  // - wrap: HPKE base mode (RFC 9180) with ML-KEM-1024, HKDF-SHA384, AES-256-GCM.
  // - identity: { v: 4, k: a non-extractable AES-GCM key and s: the ML-DSA seed (32) and ML-KEM seed (64)
  //   sealed under it; signPub, rkPub }. Stored in IndexedDB as is.
  // Seeds, keys and wrapped data cross into wasm as bytes (HCore.secretIn), secret results come back the same way
  // (HCore.secretOut); the module wipes its copies.
  const SIGN_LEN = 2592, SIG_LEN = 4627, RK_LEN = 1568;
  const IDENT_AAD = "gleanash:pq-ident:v4";
  const core = () => {
    const c = typeof HCore !== "undefined" ? HCore : globalThis.HCore;
    if (!c || !c.loaded) throw new Error("core.wasm is not loaded");
    return c;
  };
  const cat = (...parts) => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let i = 0;
    for (const p of parts) { out.set(p, i); i += p.length; }
    return out;
  };
  const hex = (u8) => Array.from(u8, (x) => x.toString(16).padStart(2, "0")).join("");
  const hexBytes = (h) => Uint8Array.from(String(h).match(/../g) || [], (x) => parseInt(x, 16));
  const sha = async (alg, ...parts) => new Uint8Array(await subtle().digest(alg, cat(...parts)));
  /** A secret into core.wasm: the module takes the copy and wipes it; `u8` stays the caller's. */
  const secretIn = (u8) => core().secretIn(u8.slice());

  /** Signatures that verified (SHA-384 of key, text, signature): each card and document is verified once. */
  const verified = new Set();
  const VERIFIED_MAX = 65536;
  async function checkKey(key, text, sig) {
    const len = (s) => { const b = te.encode(s); const n = new Uint8Array(8); new DataView(n.buffer).setBigUint64(0, BigInt(b.length)); return cat(n, b); };
    return hex(await sha("SHA-384", len(key), len(text), len(sig)));
  }
  /** Verify an ML-DSA-87 signature (base64 key and signature) over the UTF-8 of `text`. */
  async function verifyText(pub, text, sig) {
    try {
      const id = await checkKey(pub, text, sig);
      if (verified.has(id)) return true;
      const k = b64d(pub), s = b64d(sig);
      if (k.length !== SIGN_LEN || s.length !== SIG_LEN) return false;
      if (!core().call("pqc.verify", { sign: pub, msg: text, sig }).ok) return false;
      if (verified.size >= VERIFIED_MAX) verified.clear();
      verified.add(id);
      return true;
    } catch (_) {
      return false;
    }
  }
  /** The checks ({key, msg, sig}) the core asked for that verify (each distinct check once). */
  async function verifyChecks(checks) {
    const seen = new Map();
    for (const c of checks) {
      const k = `${c.key}\n${c.sig}\n${c.msg}`;
      if (!seen.has(k)) seen.set(k, verifyText(c.key, c.msg, c.sig));
    }
    const ok = await Promise.all(checks.map((c) => seen.get(`${c.key}\n${c.sig}\n${c.msg}`)));
    return checks.filter((_, i) => ok[i]);
  }

  /** The ML-DSA and ML-KEM seeds of an identity (32 ‖ 64). WIPE the result after use. */
  async function identSeeds(id) {
    const raw = await open(id.k, IDENT_AAD, b64d(id.s));
    if (!raw || raw.length !== 96) throw new Error("identity");
    return raw;
  }
  async function sealSeeds(mlSeed, kemSeed) {
    const k = await subtle().generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
    const plain = cat(mlSeed, kemSeed);
    try {
      return { k, s: b64e(await seal(k, IDENT_AAD, plain)) };
    } finally {
      plain.fill(0);
    }
  }
  async function makeIdentity(mlSeed, kemSeed) {
    const signPub = hexBytes(core().call("pqc.sign_public", { seed: secretIn(mlSeed) }).pk);
    const rkPub = hexBytes(core().call("pqc.mlkem_public", { seed: secretIn(kemSeed) }).ek);
    const sealed = await sealSeeds(mlSeed, kemSeed);
    return { v: 4, k: sealed.k, s: sealed.s, signPub: b64e(signPub), rkPub: b64e(rkPub) };
  }
  /** A new device identity (format v4). No private byte is stored unsealed. */
  async function newIdentity() {
    const mlSeed = random(32), kemSeed = random(64);
    try {
      return await makeIdentity(mlSeed, kemSeed);
    } finally {
      mlSeed.fill(0);
      kemSeed.fill(0);
    }
  }
  /** An identity from its 96 private bytes (hex: ML-DSA seed 32, ML-KEM seed 64): vectors and tests only. */
  async function importIdentity(skHex) {
    const sk = hexBytes(skHex);
    try {
      if (sk.length !== 96) throw new Error("identity: 96 bytes");
      return await makeIdentity(sk.subarray(0, 32), sk.subarray(32, 96));
    } finally {
      sk.fill(0);
    }
  }
  /** Base64 ML-DSA-87 signature over the UTF-8 of `text` with identity `id`; `rnd` (32 bytes) only for vectors. */
  async function signText(id, text, rnd) {
    const seeds = await identSeeds(id);
    try {
      const r = rnd || random(32);
      return b64e(hexBytes(core().call("pqc.sign", { seed: secretIn(seeds.subarray(0, 32)), msg: text, rnd: hex(r) }).sig));
    } finally {
      seeds.fill(0);
    }
  }

  /** Wrap raw bytes (a new library key, or a key ring) to a recipient key (base64): base64 wrap (HPKE base mode).
   *  `fixed` ({m: bytes}) only for vectors. */
  async function wrapTo(toRk, aad, data, fixed) {
    if (b64d(toRk).length !== RK_LEN) throw new Error("recipient key");
    const m = fixed ? fixed.m.slice() : random(32);
    try {
      return core().call("pqc.wrap_seal", { rk: toRk, aad, data: secretIn(data), m: secretIn(m) }).wrap;
    } finally {
      m.fill(0);
    }
  }
  /** Open a wrap made for identity `id`; null if it is not mine (or altered). WIPE the result after use. */
  async function unwrapFrom(id, wrap, aad) {
    let seeds = null;
    try {
      seeds = await identSeeds(id);
      const r = core().call("pqc.wrap_open", { seed: secretIn(seeds.subarray(32, 96)), aad, wrap });
      return r.data ? core().secretOut(r.data) : null;
    } catch (_) {
      return null;
    } finally {
      if (seeds) seeds.fill(0);
    }
  }
  /** Key ring bundle {salt, iter, wrapped_dk} (add e / eid of the base epoch); `aad` from the core (base 0: "gleanash:dk"). */
  async function newRingBundle(password, aad, ring, iter = ITER, salt = random(16), nonce) {
    const s = b64e(salt);
    return { salt: s, iter, wrapped_dk: b64e(await seal(await kek(password, s, iter), aad, ring, nonce)) };
  }
  /** The raw key ring (32 bytes per epoch) if the password fits, else null. Wipe it after use. */
  async function openRingRaw(password, bundle, aad) {
    try {
      const raw = await open(await kek(password, bundle.salt, bundle.iter), aad, b64d(bundle.wrapped_dk));
      return raw && raw.length === 32 * ((bundle.e || 0) + 1) ? raw : null;
    } catch (_) {
      return null;
    }
  }

  /** Record / device / library ids: 14 letters (same alphabet as the desktop's new_id). */
  function newId() {
    const A = "abcdefghijkmnpqrstuvwxyz23456789";
    return Array.from(random(14), (b) => A[b % A.length]).join("");
  }

  return { ITER, b64e, b64d, random, pbkdf2, hkdf, aesKey, seal, open, kek, newBundle, withBk, openBk, openBundleBk, bkField, openBundleRaw, recordAad, sealRecord, openRecord, newLock, openLock, newFileKey, sealFile, openFile, newId,
    fileAad, sealFileLegacy, sealFileTo, openFileReader, verifyFile, isSegmented, segGeometry, sealedLength, bytesSource, blobSource, sha256, SEG_HEADER, SEG_TAG, SEG_LOG,
    newIdentity, importIdentity, signText, verifyText, verifyChecks, wrapTo, unwrapFrom, newRingBundle, openRingRaw,
    _pq: { hex, hexBytes } };
})();
if (typeof module !== "undefined" && module.exports) module.exports = HCrypto;
