// Regression: the core loader (js/0-core.js) exposes `HCore` as a top-level
// lexical `const`, never as a property of globalThis. js/net.js must reach it
// the same way: the built PWA concatenates the two files into one script scope
// (web/build.mjs), and net_page.html loads them as two classic scripts in one
// page. coreCall once read only globalThis.HCore, so the first pairJoin threw
// "PQC core not loaded" in a real browser while net_unit.mjs passed: that
// suite injects globalThis.HCore for its separate CommonJS module.
//   node web/tests/core_binding.mjs
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";
import { buildWasm } from "../wasm.mjs";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = (p) => fs.readFileSync(path.join(ROOT, p), "utf8");

// Two classic scripts, one realm, as in net_page.html. No `module`, and no
// globalThis.HCore: only the lexical binding can satisfy net.js.
const ctx = vm.createContext({
  TextEncoder, TextDecoder, btoa, atob,
  crypto: globalThis.crypto,
  performance: globalThis.performance,
  setTimeout, setInterval, clearTimeout, clearInterval,
  console,
});
vm.runInContext(read("web/js/0-core.js"), ctx, { filename: "js/0-core.js" });
vm.runInContext(read("web/js/net.js"), ctx, { filename: "js/net.js" });
const HCore = vm.runInContext("HCore", ctx);
const HNet = vm.runInContext("HNet", ctx);

let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got)));
  if (!ok) fails++;
};

check(vm.runInContext("typeof globalThis.HCore", ctx) === "undefined", "no globalThis.HCore (the browser situation)");
await HCore.load(buildWasm());

// The first core call of pairJoin (initiate → newMlKem): the point is that
// the module finds the loader.
const ml = HNet._.newMlKem(new Uint8Array(64).fill(2));
check(ml.ek.length === 1568, "newMlKem uses the lexical HCore", ml.ek.length);

console.log(fails ? `${fails} FAILED` : "all core binding checks passed");
process.exit(fails ? 1 : 0);
