"use strict";
// Loader for core.wasm (crate wasm/, gleanash-wasm): the same Rust sync
// core as the desktop. A plain C ABI with
// JSON in and out, no generated glue: see wasm/src/lib.rs for the calls.
//   await HCore.load(urlOrBytes);  HCore.call("replica.new", { lib, device })
// Calls are synchronous once loaded. Bytes for the sync engine cross as raw
// memory (bytesIn / bytesOut), never as JSON. Failures throw HCore.Error with
// `.code` = the stable error name ("NotDurable", "NeedOpen", "Changed", …)
// and `.data`. No key material is ever passed in: sealed text goes in,
// plaintext JavaScript opened with Web Crypto comes back via open.provide.
const HCore = (() => {
  const te = new TextEncoder();
  const td = new TextDecoder();
  const API = 1;
  let ex = null;

  class CoreError extends Error {
    constructor(code, msg, data) {
      super(`${code}: ${msg}`);
      this.code = code;
      this.data = data;
    }
  }

  /**
   * The module's bytes. A fetch can fail on its way (the browser's HTTP cache failing to read an entry it
   * just wrote, net::ERR_CACHE_READ_FAILURE, seen once in ~100 loads on a busy machine; a network that
   * flaps): the page sees only "Failed to fetch". It is tried again, bypassing the cache, before it is
   * reported (an HTTP error status is not retried).
   */
  async function fetchBytes(src) {
    for (let attempt = 0; ; attempt++) {
      let res;
      try {
        res = await fetch(src, attempt ? { cache: "reload" } : undefined);
        if (res.ok) return await res.arrayBuffer();
      } catch (e) {
        if (attempt >= 2) throw e;
        await new Promise((r) => setTimeout(r, 300 * (attempt + 1)));
        continue;
      }
      throw new Error("core.wasm: HTTP " + res.status);
    }
  }

  let loading = null;
  /** Callers that come while a load is running share it (one fetch of the file, not two). */
  function load(src) {
    if (ex) return Promise.resolve();
    if (!loading) loading = loadOnce(src).finally(() => { loading = null; });
    return loading;
  }

  async function loadOnce(src) {
    if (ex) return;
    const bytes = typeof src === "string" ? await fetchBytes(src) : src;
    const { instance } = await WebAssembly.instantiate(bytes, {});
    ex = instance.exports;
    const v = call("version");
    if (v.api !== API) { ex = null; throw new Error(`core.wasm API ${v.api}, expected ${API}`); }
  }

  function put(bytes) {
    const p = ex.gl_alloc(bytes.length);
    new Uint8Array(ex.memory.buffer, p, bytes.length).set(bytes);
    return p;
  }
  /** The raw result text: {"ok":…} or {"err":…}. `argsText` is JSON text. */
  function raw(op, argsText) {
    if (!ex) throw new Error("core.wasm is not loaded");
    const o = te.encode(op), a = te.encode(argsText);
    const po = put(o), pa = put(a);
    const p = ex.gl_call(po, o.length, pa, a.length);
    const n = new DataView(ex.memory.buffer, p, 4).getUint32(0, true);
    const s = td.decode(new Uint8Array(ex.memory.buffer, p + 4, n));
    ex.gl_free(p, n + 4);
    return s;
  }
  function fail(s) {
    const e = JSON.parse(s);
    return new CoreError(e.err, e.msg, e.data);
  }
  /** Call with an args object; returns the parsed result. */
  function call(op, args = null) {
    const s = raw(op, JSON.stringify(args));
    if (s.startsWith('{"ok":')) return JSON.parse(s.slice(6, -1));
    throw fail(s);
  }
  /** Same, with args already as JSON text and the result as JSON text (big snapshots: no extra parse). */
  function callText(op, argsText) {
    const s = raw(op, argsText);
    if (s.startsWith('{"ok":')) return s.slice(6, -1);
    throw fail(s);
  }
  /** Raw bytes into module memory for a call that takes them over (sync.feed): [ptr, len]. */
  function bytesIn(u8) {
    if (!u8 || !u8.length) return [0, 0];
    return [put(u8), u8.length];
  }
  /** Bytes the module handed out ({ptr, len} of an action): copied, then freed. Call before any other call. */
  function bytesOut(ptr, len) {
    if (!ptr || !len) return new Uint8Array(0);
    const u = new Uint8Array(ex.memory.buffer, ptr, len).slice();
    ex.gl_free(ptr, len);
    return u;
  }
  /** Secret bytes the module handed out as [ptr, len] (`pqc.*`): copied, then zeroed and freed in the module. Wipe the copy after use. */
  function secretOut(at) {
    const [ptr, len] = at || [0, 0];
    if (!ptr || !len) return new Uint8Array(0);
    const u = new Uint8Array(ex.memory.buffer, ptr, len).slice();
    ex.gl_free_wipe(ptr, len);
    return u;
  }
  /** Secret bytes into the module for a `pqc.*` call (it takes them over and wipes them): [ptr, len]. Wipe `u8` yourself. */
  const secretIn = (u8) => bytesIn(u8);
  return { load, call, callText, bytesIn, bytesOut, secretIn, secretOut, Error: CoreError, get loaded() { return !!ex; }, get memoryBytes() { return ex ? ex.memory.buffer.byteLength : 0; } };
})();
if (typeof module !== "undefined" && module.exports) module.exports = HCore;
