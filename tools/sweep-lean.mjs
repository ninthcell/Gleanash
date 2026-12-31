// The Lean suites of the sweep (lean:build, lean:segments): `lake build [target…]` in verify/, kept inside the
// machine's memory.
//
//   node tools/sweep-lean.mjs [target…]
//
// A plain `lake build` took the whole machine with it:
//  - lake runs a `lean` for every hardware thread, and one that imports much of Mathlib commits 4.5 GB and more on Windows
//    (measured: the models alone, 32 threads, 19 at once: 51.6 GB committed and 0.5 GB of the commit charge left; RAM was
//    not short, the memory is promised, not used). Whatever ran beside it then failed to allocate: Rust tests ended with
//    "memory allocation of N bytes failed", Lean itself with "failed to allocate" or "failed to create thread: 1455",
//    browsers closed. A build with nothing to compile starts them too, for some seconds. So the number of threads
//    follows the commit charge that is free when the build starts (LEAN_NUM_THREADS; KEEP_GB stay free for the others).
//    Other systems map the compiled files instead: no limit there.
//  - in a work tree where Mathlib is not built yet, it compiled all of Mathlib from source (some 6,700 files). `lake exe
//    cache get` takes the compiled files from Mathlib's cache instead (kept on the machine after the first download); if
//    that fails the build compiles what is missing, as before.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const VERIFY = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "verify");
const WIN = process.platform === "win32";
/** What one `lean` that imports much of Mathlib commits (4.5 GB of its own, and three at once took 19 GB of the commit charge). */
const PER_LEAN_GB = 6.5;
/** Left free for whatever else runs on the machine. */
const KEEP_GB = 8;

/** The commit charge still free, in GB (RAM + page file not promised to a process yet); the free RAM when it cannot be read. */
function freeGB() {
  const r = spawnSync("powershell", ["-NoProfile", "-NonInteractive", "-Command", "(Get-CimInstance Win32_OperatingSystem).FreeVirtualMemory"], { encoding: "utf8", windowsHide: true, timeout: 30000 });
  const kb = Number(String(r.stdout || "").trim());
  return r.status === 0 && kb > 0 ? kb / 2 ** 20 : os.freemem() / 2 ** 30;
}

const env = { ...process.env };
if (WIN && !env.LEAN_NUM_THREADS) {
  const free = freeGB();
  const threads = Math.max(1, Math.min(os.availableParallelism(), Math.floor((free - KEEP_GB) / PER_LEAN_GB)));
  env.LEAN_NUM_THREADS = String(threads);
  console.log(`# ${free.toFixed(1)} GB of the commit charge free: LEAN_NUM_THREADS=${threads} (${PER_LEAN_GB} GB each, ${KEEP_GB} GB left free)`);
}
const lake = (args) => { console.log(`$ lake ${args.join(" ")}`); return spawnSync("lake", args, { cwd: VERIFY, stdio: "inherit", env }).status ?? 1; };

if (!fs.existsSync(path.join(VERIFY, ".lake", "packages", "mathlib", ".lake", "build", "lib"))) {
  console.log("# Mathlib is not built in this work tree: its compiled files are taken from the cache");
  const code = lake(["exe", "cache", "get"]);
  if (code !== 0) console.log(`# lake exe cache get: exit ${code}; the build compiles what is missing`);
}
process.exit(lake(["build", ...process.argv.slice(2)]));
