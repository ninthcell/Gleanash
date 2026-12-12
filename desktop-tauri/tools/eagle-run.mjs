// An Eagle library imported into a new temporary library in the real Tauri
// shell (temporary profile, CDP only), twice; prints numbers only — counts,
// time, the shell's peak memory, the library's size — never a name, tag,
// address or picture of the Eagle library (it may be personal). Checks that
// the Eagle folder is unchanged (paths, sizes, modified times). Everything
// temporary is deleted at the end.
//
//   node desktop-tauri/tools/eagle-run.mjs <path to X.library>      (GL_EXE: another gleanash-desktop.exe)
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.dirname(path.dirname(HERE));
const EXE = process.env.GL_EXE || path.join(ROOT, "target", "release", "gleanash-desktop.exe");
const EAGLE = path.resolve(process.argv[2] || "");
const TMP = path.join(os.tmpdir(), `gl-eagle-run-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), PORT = 9700 + (process.pid % 100);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function listing(dir) {
  const out = [];
  const walk = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name), s = fs.lstatSync(p); out.push(`${p}|${s.size}|${s.mtimeMs}`); if (e.isDirectory()) walk(p); } };
  walk(dir);
  return out.sort();
}
function dirSize(d) {
  let n = 0;
  for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); n += e.isDirectory() ? dirSize(p) : fs.statSync(p).size; }
  return n;
}
function mem(pid) {
  const o = execFileSync("powershell", ["-NoProfile", "-Command", `$p = Get-Process -Id ${pid}; "$($p.WorkingSet64) $($p.PeakWorkingSet64) $($p.PrivateMemorySize64)"`], { encoding: "utf8" }).trim().split(" ").map(Number);
  return { ws: o[0], peak_ws: o[1], private: o[2] };
}
const MB = (n) => Math.round(n / 1048576);

let p = null;
async function main() {
  if (!fs.existsSync(path.join(EAGLE, "metadata.json"))) throw new Error("not an Eagle library folder");
  fs.mkdirSync(PROFILE, { recursive: true });
  fs.writeFileSync(path.join(PROFILE, "config.json"), JSON.stringify({ lang: "ko", keep_running: false }));
  const before = listing(EAGLE);
  p = spawn(EXE, ["--library", LIB, "--cdp", String(PORT), "--pos", "40,40,980,640"], { env: { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" }, stdio: ["ignore", "ignore", "ignore"] });
  let c;
  for (let i = 0; ; i++) { try { c = await connect(PORT, { timeout: 30000 }); if (await c.evaluate(`typeof DS !== "undefined" && !!DS.caps`)) break; c.close(); } catch (e) { if (i > 40) throw e; } await sleep(500); }
  await c.evaluate(`DS.createLib({ dir: ${JSON.stringify(LIB)}, name: "eagle-run", password: "eagle-run-password" })`);
  await c.evaluate(`DS.shell("test_grant", { paths: [${JSON.stringify(EAGLE)}] })`);
  const probe = await c.evaluate(`DS.eagleProbe(${JSON.stringify(EAGLE)})`);
  const m0 = mem(p.pid);
  // Memory while it runs (every 200 ms).
  let peak = 0, stop = false;
  const poll = (async () => { while (!stop) { try { peak = Math.max(peak, mem(p.pid).ws); } catch {} await sleep(200); } })();
  const t0 = Date.now();
  const first = await c.evaluate(`DS.eagleImport(${JSON.stringify(EAGLE)}, {})`);
  const ms1 = Date.now() - t0;
  stop = true; await poll;
  const m1 = mem(p.pid);
  const t1 = Date.now();
  const second = await c.evaluate(`DS.eagleImport(${JSON.stringify(EAGLE)}, {})`);
  const ms2 = Date.now() - t1;
  const counts = await c.evaluate(`DS.call("counts")`);
  await c.evaluate(`DS.quit()`).catch(() => {});
  for (let i = 0; i < 100 && p.exitCode === null; i++) await sleep(100);
  const strip = (o) => { const { failures, protected: prot, ...rest } = o; return { ...rest, failures_by_why: (failures || []).reduce((m, f) => ((m[f.why] = (m[f.why] || 0) + 1), m), {}), protected: (prot || []).length }; };
  const { protected: pp, problems, name, ...probeNums } = probe;
  console.log(JSON.stringify({
    probe: { ...probeNums, protected: pp.length, problems: problems.length },
    first: { ...strip(first), wall_ms: ms1 }, second: { ...strip(second), wall_ms: ms2 },
    library_after: { all: counts.all, trash: counts.trash, folders: Object.keys(counts.folders).length, tags: counts.tags.length },
    memory_mb: { before_import_ws: MB(m0.ws), peak_ws_before_import: MB(m0.peak_ws), peak_ws_during_import_sampled: MB(peak), peak_ws_process: MB(m1.peak_ws), after_ws: MB(m1.ws), after_private: MB(m1.private) },
    library_size_mb: +(dirSize(LIB) / 1048576).toFixed(1), eagle_size_mb: +(dirSize(EAGLE) / 1048576).toFixed(1),
    eagle_unchanged: JSON.stringify(listing(EAGLE)) === JSON.stringify(before), eagle_entries: before.length,
    exit: p.exitCode,
  }, null, 1));
}
main().catch((e) => { console.error(String(e && e.message || e).slice(0, 300)); process.exitCode = 1; }).finally(async () => {
  if (p && p.exitCode === null) { try { execFileSync("taskkill", ["/F", "/T", "/PID", String(p.pid)]); } catch {} }
  try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }`]); } catch {}
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
  console.log("temp removed:", !fs.existsSync(TMP));
});
