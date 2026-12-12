// The result cache of `tools/sweep fast|affected`: a suite that passed on the same
// inputs is not run again. Used by tools/sweep.mjs; the inputs of a suite are the table of tools/sweep-map.mjs.
//
// The key of a suite is a SHA-256 over
//   - the files the suite reads (suiteInputs of sweep-map.mjs: its own script, web/js, the crates it is built from, ...),
//     each as path + git mode + blob hash;
//   - the files every suite reads (`global`): everything `affected` escalates on (Cargo.toml, Cargo.lock, package*.json,
//     rust-toolchain*, .cargo/**, tools/sweep*, core/src/**, i18n/strings.json, shared vectors, verify/**) except tools/rx*,
//     and every file the table does not know at all (not a suite input, not in its NONE list) -- the cache has the same
//     safe side as `affected`: a file nobody mapped invalidates everything;
//   - the suite's own definition (kind, profile, target, args, env, argv) and the knobs of the process environment that
//     size a test (*_SEEDS, GLEANASH_*, ...);
//   - the tool versions: rustc, node, the platform and, for a browser suite, Edge.
// A suite with no entry in the table has no key and is never cached.
//
// File hashes come from git, for the work tree as it is: a temporary copy of the index gets `git add -A` (what tools/rx
// does for its snapshot), then `git ls-files -s` lists every file's blob hash, so uncommitted and new files count and the
// real index is not touched. Under rx the tree is a checkout of the snapshot commit and the same call gives the same hashes
// (the blob hashes of the commit); run directly in a worktree it gives the worktree's.
//
// The store is a folder of small JSON files (one per suite and key) shared by every worktree of the machine; a write goes
// to a temporary file that is renamed, so a reader never sees half an entry. Entries nobody used for 14 days are removed.
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ESCALATE, NONE, glob, suiteInputs } from "./sweep-map.mjs";
import { rxRoot } from "./rx-root.mjs";

export const KEEP_DAYS = 14;
const LOG_CAP = 1 << 20; // a stored log is cut to its last megabyte

const sha = (s) => crypto.createHash("sha256").update(s).digest("hex");
const fileName = (name) => name.replace(/[^A-Za-z0-9._-]+/g, "_");
const alt = (patterns) => new RegExp("^(?:" + patterns.map((p) => glob(p).source.slice(1, -1)).join("|") + ")$");

/** Where the shared store is: --cache-dir / SWEEP_CACHE_DIR, renderpc's <rx root>/sweep-cache, else target/ of this checkout. */
export function cacheDir(root, given) {
  if (given) return path.resolve(root, given);
  if (process.env.SWEEP_CACHE_DIR) return path.resolve(process.env.SWEEP_CACHE_DIR);
  if (fs.existsSync(rxRoot())) return `${rxRoot()}/sweep-cache`;
  return path.join(root, "target", "sweep-cache");
}

/** Every file of the work tree (tracked, modified, new and not ignored) as path -> "mode blob", or { error }. */
export function worktreeFiles(root) {
  const run = (args, env) => spawnSync("git", ["-c", "core.safecrlf=false", "-c", "core.quotepath=off", ...args], { cwd: root, encoding: "utf8", maxBuffer: 1 << 29, env: { ...process.env, ...env } });
  const ip = run(["rev-parse", "--path-format=absolute", "--git-path", "index"]);
  if (ip.status !== 0) return { error: "not a git work tree" };
  const tmp = path.join(os.tmpdir(), `sweep-index-${process.pid}-${Date.now()}`);
  try {
    const real = ip.stdout.trim();
    if (fs.existsSync(real)) fs.copyFileSync(real, tmp); // the stat cache: unchanged files are not read again
    const env = { GIT_INDEX_FILE: tmp };
    const add = run(["add", "-A", "--", "."], env);
    if (add.status !== 0) return { error: `git add failed: ${(add.stderr || "").trim().split("\n")[0]}` };
    const ls = run(["ls-files", "-s", "-z"], env);
    if (ls.status !== 0) return { error: `git ls-files failed: ${(ls.stderr || "").trim().split("\n")[0]}` };
    const files = new Map();
    for (const e of ls.stdout.split("\0")) {
      const m = /^(\d+) ([0-9a-f]+) \d\t(.+)$/s.exec(e);
      if (m && !m[3].startsWith(".claude/")) files.set(m[3], `${m[1]} ${m[2]}`);
    }
    if (!files.size) return { error: "git lists no files" };
    return { files };
  } finally {
    fs.rmSync(tmp, { force: true });
    fs.rmSync(tmp + ".lock", { force: true });
  }
}

/** One digest of a whole file map (to see whether the tree changed during a run). */
export const filesDigest = (files) => sha([...files].sort(([a], [b]) => (a < b ? -1 : 1)).map(([p, h]) => `${h} ${p}`).join("\n"));

/** The version of the installed Edge: its folder name next to msedge.exe, else "?". */
export function edgeVersion(exe) {
  try {
    const v = fs.readdirSync(path.dirname(exe)).filter((d) => /^\d+\.\d+\.\d+\.\d+$/.test(d)).sort((a, b) => a.split(".").map(Number).reduce((r, n, i) => r || n - +b.split(".")[i], 0)).at(-1);
    if (v) return v;
  } catch (_) { /* no such folder */ }
  return "?";
}

// What of the environment can change a test's size or behaviour (the ports and folders sweep gives each suite itself are not).
const ENV_KNOBS = /_SEEDS$|_STEP$|^GLEANASH_(?!APPDATA$|TEST_RELAY_PORT$|PROVERIF$|PQC_XCHECK$)|^IDENTITY_|^GL_/;

/**
 * The key function. `files`: worktreeFiles().files. `fastSuites`: name -> spec of the whole fast tier (the table's
 * view of which files some suite reads). `norm`: argv entry -> the same without machine paths. `tools(spec)`: the tool
 * versions this suite depends on. Returns { key(name, spec) -> hex | null, global: n, unknown: [paths] }.
 */
export function makeKeyer({ files, fastSuites, norm, tools }) {
  const paths = [...files.keys()].sort();
  const inputs = Object.fromEntries(Object.entries(fastSuites).map(([n, s]) => [n, suiteInputs(n, s)]));
  const mapped = Object.values(inputs).filter(Boolean).flat().map((x) => x.p);
  const everySuite = alt(mapped);
  const notRun = alt([...NONE.map((r) => r.p), "tools/rx*"]);
  const escalate = alt([...ESCALATE.map((r) => r.p).filter((p) => p !== "tools/rx*"), "**/Cargo.lock", "**/rust-toolchain*", "**/.cargo/**"]);
  const globalSet = new Set();
  const unknown = [];
  for (const f of paths) {
    if (escalate.test(f)) globalSet.add(f);
    else if (!everySuite.test(f) && !notRun.test(f)) { globalSet.add(f); unknown.push(f); }
  }
  const line = (f) => `${files.get(f)} ${f}`;
  const globalHash = sha([...globalSet].map(line).join("\n"));
  const envKnobs = Object.fromEntries(Object.entries(process.env).filter(([k]) => ENV_KNOBS.test(k)).sort(([a], [b]) => (a < b ? -1 : 1)));
  return {
    global: globalSet.size,
    unknown,
    key(name, spec) {
      const list = inputs[name];
      if (!list) return null;
      const re = alt(list.map((x) => x.p));
      const own = paths.filter((f) => !globalSet.has(f) && re.test(f));
      const def = { kind: spec.kind, profile: spec.profile, target: spec.target, args: spec.args, argv: spec.argv && spec.argv.map(norm), cwd: spec.cwd, env: { ...envKnobs, ...(spec.env || {}) } };
      return sha(JSON.stringify({ v: 1, suite: name, def, tools: tools(spec), global: globalHash, files: own.map(line) }));
    },
    ownFiles(name) { const list = inputs[name]; if (!list) return 0; const re = alt(list.map((x) => x.p)); return paths.filter((f) => !globalSet.has(f) && re.test(f)).length; },
  };
}

/** The shared folder of passes. */
export function openStore(dir) {
  const base = (suite, key) => `${fileName(suite)}.${key.slice(0, 40)}`;
  const writeAtomic = (file, data) => {
    const tmp = `${file}.${process.pid}.${crypto.randomBytes(4).toString("hex")}.tmp`;
    try { fs.writeFileSync(tmp, data); fs.renameSync(tmp, file); return true; } catch (_) { fs.rmSync(tmp, { force: true }); return false; }
  };
  const touch = (f) => { try { const t = new Date(); fs.utimesSync(f, t, t); } catch (_) { /* gone */ } };
  return {
    dir,
    /** The entry for this suite and key, or null. Its `logAbs` is the stored log. A use keeps the entry alive. */
    get(suite, key) {
      const file = path.join(dir, base(suite, key) + ".json");
      let e;
      try { e = JSON.parse(fs.readFileSync(file, "utf8")); } catch (_) { return null; }
      if (e.v !== 1 || e.suite !== suite || e.key !== key) return null;
      touch(file);
      const logAbs = e.log ? path.join(dir, e.log) : null;
      if (logAbs && fs.existsSync(logAbs)) touch(logAbs);
      return { ...e, logAbs: logAbs && fs.existsSync(logAbs) ? logAbs : null, file };
    },
    /** Store a pass (the caller says it passed first time). Returns the entry file, or null when the write failed. */
    put(suite, key, info, logPath) {
      try { fs.mkdirSync(path.join(dir, "logs"), { recursive: true }); } catch (_) { return null; }
      const b = base(suite, key);
      let log = null;
      try {
        const buf = fs.readFileSync(logPath);
        if (writeAtomic(path.join(dir, "logs", b + ".log"), buf.length > LOG_CAP ? Buffer.concat([Buffer.from("# (cut to the last 1 MB by tools/sweep-cache.mjs)\n"), buf.subarray(buf.length - LOG_CAP)]) : buf)) log = `logs/${b}.log`;
      } catch (_) { /* no log to keep */ }
      const file = path.join(dir, b + ".json");
      const entry = { v: 1, suite, key, passedAt: new Date().toISOString(), ...info, log, ranLog: logPath };
      return writeAtomic(file, JSON.stringify(entry, null, 1)) ? file : null;
    },
    remove(file) { fs.rmSync(file, { force: true }); },
    /** Remove what nobody used for KEEP_DAYS days (and stray temporary files after a day). */
    prune(days = KEEP_DAYS) {
      const now = Date.now();
      let n = 0;
      for (const d of [dir, path.join(dir, "logs")]) {
        let names; try { names = fs.readdirSync(d); } catch (_) { continue; }
        for (const f of names) {
          const p = path.join(d, f);
          try {
            const st = fs.statSync(p);
            if (!st.isFile()) continue;
            const limit = f.endsWith(".tmp") ? 864e5 : days * 864e5;
            if (now - st.mtimeMs > limit) { fs.rmSync(p, { force: true }); n++; }
          } catch (_) { /* gone meanwhile */ }
        }
      }
      return n;
    },
  };
}
