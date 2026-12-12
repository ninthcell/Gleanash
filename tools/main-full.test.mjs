// `node tools/main-full.mjs failing`: reading the result files, skipping runs that did not finish, failing
// when there is no result. Node only; run: node tools/main-full.test.mjs
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./main-full.mjs", import.meta.url));
const homes = [];
process.on("exit", () => { for (const h of homes) fs.rmSync(h, { recursive: true, force: true }); });

const newHome = () => { const h = fs.mkdtempSync(path.join(os.tmpdir(), "main-full-test-")); homes.push(h); return h; };
const suite = (name, status = "pass", phase = "test") => ({ suite: name, phase, status });
// A results folder as `run` names it (UTC start of the run); the sweep inside started `started` (default: a minute later).
function addRun(home, stamp, short, suites, { tier = "full", started, retry, text } = {}) {
  const dir = path.join(home, "main-full", "results", `${stamp}-${short}`);
  fs.mkdirSync(dir, { recursive: true });
  if (suites === null) return dir; // cut off: nothing was copied
  const at = started || new Date(Date.parse(`${stamp.slice(0, 10)}T${stamp.slice(11, 19).replace(/-/g, ":")}Z`) + 60e3).toISOString();
  fs.writeFileSync(path.join(dir, "sweep-result.json"), text ?? JSON.stringify({ tier, started: at, suites }));
  if (retry) {
    fs.mkdirSync(path.join(dir, "retry"));
    fs.writeFileSync(path.join(dir, "retry", "sweep-result.json"), JSON.stringify({ tier, started: at, suites: retry }));
  }
  return dir;
}
function failing(home) {
  const env = { ...process.env, MAIN_FULL_HOME: home };
  delete env.MAIN_FULL_RECORD;
  const r = spawnSync(process.execPath, [SCRIPT, "failing"], { env, encoding: "utf8" });
  return { code: r.status, out: r.stdout.replace(/\r/g, ""), err: r.stderr };
}

test("prints the commit, the time and the failed suites of the latest run", () => {
  const home = newHome();
  addRun(home, "2026-12-05T19-00-00-000", "aaaaaaa", [suite("web:back", "fail")]);
  addRun(home, "2026-12-06T19-00-00-000", "bbbbbbb", [
    suite("build:wasm", "pass", "build"), suite("web:sync_flow", "fail"), suite("web:drawer", "flaky"),
    suite("gui:tauri_e2e", "skipped"), suite("node:net_unit", "fail"), suite("node:contrast"),
  ]);
  const r = failing(home);
  assert.equal(r.code, 0, r.err);
  assert.equal(r.out, "# commit: bbbbbbb\n# at: 2026-12-07T04:01:00+09:00\nweb:sync_flow\nnode:net_unit\n");
});

test("nothing failed: the two # lines only", () => {
  const home = newHome();
  addRun(home, "2026-12-06T19-00-00-000", "bbbbbbb", [suite("node:contrast")]);
  const r = failing(home);
  assert.equal(r.code, 0, r.err);
  assert.equal(r.out, "# commit: bbbbbbb\n# at: 2026-12-07T04:01:00+09:00\n");
});

test("the full sha comes from the record, or from git", () => {
  const home = newHome();
  const full = "bbbbbbb" + "0".repeat(33);
  addRun(home, "2026-12-06T19-00-00-000", "bbbbbbb", [suite("node:contrast")]);
  fs.writeFileSync(path.join(home, "main-full.json"), JSON.stringify({ history: [{ sha: full }] }));
  assert.match(failing(home).out, new RegExp(`^# commit: ${full}\n`));
  const head = spawnSync("git", ["rev-parse", "HEAD"], { cwd: path.dirname(SCRIPT), encoding: "utf8" }).stdout?.trim();
  if (!head) return; // not a git checkout
  addRun(home, "2026-12-07T19-00-00-000", head.slice(0, 7), [suite("node:contrast")]);
  assert.match(failing(home).out, new RegExp(`^# commit: ${head}\n`));
});

test("skips runs that did not finish and uses the one before", () => {
  const home = newHome();
  addRun(home, "2026-12-01T19-00-00-000", "1111111", [suite("web:back", "fail")]);
  addRun(home, "2026-12-02T19-00-00-000", "2222222", [suite("build:rust-debug", "fail", "build"), suite("rs:core/lib", "fail")]);
  addRun(home, "2026-12-03T19-00-00-000", "3333333", [suite("web:drawer", "fail")], { started: "2026-12-01T19:01:00.000Z" }); // left over in target/
  addRun(home, "2026-12-04T19-00-00-000", "4444444", [suite("web:drawer", "fail")], { tier: "fast" });
  addRun(home, "2026-12-05T19-00-00-000", "5555555", [suite("build:wasm", "pass", "build"), suite("gui:tauri_e2e", "skipped")]);
  addRun(home, "2026-12-06T19-00-00-000", "6666666", [], { text: "{ cut" });
  addRun(home, "2026-12-07T19-00-00-000", "7777777", null);
  const r = failing(home);
  assert.equal(r.code, 0, r.err);
  assert.equal(r.out, "# commit: 1111111\n# at: 2026-12-02T04:01:00+09:00\nweb:back\n");
  for (const n of ["2222222", "3333333", "4444444", "5555555", "6666666", "7777777"]) assert.match(r.err, new RegExp(`skipped \\S+-${n}: `));
});

test("a suite that passed on the second try is not failing", () => {
  const home = newHome();
  addRun(home, "2026-12-06T19-00-00-000", "bbbbbbb", [suite("web:back", "fail"), suite("web:drawer", "fail")], { retry: [suite("web:back"), suite("web:drawer", "fail")] });
  assert.equal(failing(home).out, "# commit: bbbbbbb\n# at: 2026-12-07T04:01:00+09:00\nweb:drawer\n");
});

test("no result: non-zero exit, nothing on stdout, the reason on stderr", () => {
  const none = failing(newHome());
  assert.notEqual(none.code, 0);
  assert.equal(none.out, "");
  assert.match(none.err, /cannot read/);
  const home = newHome();
  addRun(home, "2026-12-07T19-00-00-000", "7777777", null);
  const cut = failing(home);
  assert.notEqual(cut.code, 0);
  assert.equal(cut.out, "");
  assert.match(cut.err, /no finished full run.*7777777: no sweep-result\.json/);
});

test("a split suite fails under every name of its family (old whole name, new shard names)", () => {
  const home = newHome();
  addRun(home, "2026-12-06T19-00-00-000", "bbbbbbb", [suite("rel:core/membership#3", "fail"), suite("rel:core/membership#1", "fail"), suite("node:net_unit", "fail")]);
  const fam = "rel:core/membership\nrel:core/membership#1\nrel:core/membership#2\nrel:core/membership#3\nrel:core/membership#4\n";
  assert.equal(failing(home).out, `# commit: bbbbbbb\n# at: 2026-12-07T04:01:00+09:00\n${fam}node:net_unit\n`);
  const old = newHome();
  addRun(old, "2026-12-06T19-00-00-000", "bbbbbbb", [suite("rel:core/membership", "fail")]);
  assert.equal(failing(old).out, `# commit: bbbbbbb\n# at: 2026-12-07T04:01:00+09:00\n${fam}`);
});
