// Node-side helpers for the core tests: core.wasm through the app's own
// loader (web/js/0-core.js), Web Crypto through web/js/0-crypto.js, and a
// small in-memory "session" that seals and commits exactly the way
// web/js/1b-session.js does (open.pending → decrypt → open.provide; edit
// helper → seal → replica.commit with expect).
import { createRequire } from "node:module";
import { buildWasm } from "../wasm.mjs";

const require = createRequire(import.meta.url);
export const HCore = require("../js/0-core.js");
export const HCrypto = require("../js/0-crypto.js");

let loaded = false;
export async function loadCore() {
  if (loaded) return HCore;
  await HCore.load(buildWasm());
  loaded = true;
  return HCore;
}

export class MiniSession {
  /** dk: CryptoKey; h: library handle (replica.new / replica.restore). */
  constructor(h, dk, device) {
    this.h = h;
    this.dk = dk;
    this.vaults = new Map();
    this.clock = HCore.call("clock.new", { device: device || HCore.call("replica.info", { h }).device }).h;
  }
  keys() { return [...this.vaults.keys()]; }
  async open() {
    for (;;) {
      const list = HCore.call("open.pending", { h: this.h, keys: this.keys(), limit: 2000 });
      if (!list.length) return;
      const items = await Promise.all(list.map(async (x) => {
        const key = x.k ? this.vaults.get(x.k) : this.dk;
        return { dot: x.dot, plain: key ? await HCrypto.openRecord(key, x.kind, x.id, x.v) : null };
      }));
      HCore.call("open.provide", { h: this.h, items });
    }
  }
  async view() { await this.open(); return HCore.call("merge.view", { h: this.h, keys: this.keys() }); }
  /** `prepare` returns edit-helper ops; sealed with `extra` keys too; committed as one unit. */
  async write(prepare, extra = new Map()) {
    await this.open();
    const out = prepare();
    const list = (out == null ? [] : Array.isArray(out) ? out : out.ops ? out.ops : [out]).filter(Boolean);
    const ops = [], expect = {};
    for (const o of list) {
      expect[o.id] = o.base || [];
      if (o.delete) { ops.push({ t: "delete", id: o.id }); continue; }
      const key = o.key ? extra.get(o.key) || this.vaults.get(o.key) : this.dk;
      if (!key) throw new Error("key not open: " + o.key);
      const op = { t: "put", id: o.id, kind: o.kind, v: await HCrypto.sealRecord(key, o.kind, o.id, o.doc) };
      if (o.key) op.k = o.key;
      ops.push(op);
    }
    if (!ops.length) return null;
    return HCore.call("replica.commit", { h: this.h, ops, expect });
  }
  meta(id, kind, set, now = Date.now()) { return this.write(() => HCore.call("merge.edit_meta", { h: this.h, clock: this.clock, now, id, kind, set })); }
}

export function checker() {
  let fails = 0;
  const check = (ok, what, got) => {
    console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400)));
    if (!ok) fails++;
    return ok;
  };
  return { check, done: () => { console.log(fails ? `${fails} FAILED` : "all checks passed"); process.exit(fails ? 1 : 0); }, get fails() { return fails; } };
}
