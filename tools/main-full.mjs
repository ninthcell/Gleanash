#!/usr/bin/env node
// tools/main-full.mjs: `tools/sweep full` on main. Runs on renderpc.
//
//   node tools/main-full.mjs run [--if-changed] [--force] [--gui auto|on|off] [--ref origin/main] [--no-fetch]
//                                [--timeout MIN] [--sweep-args "full --skip x"] [--dry-run]
//   node tools/main-full.mjs after-merge [--limit 5] [--dry-run]   count merges; run when due and not running
//   node tools/main-full.mjs count [--head REF] [--since run|ok|SHA] [--fetch]
//   node tools/main-full.mjs status
//   node tools/main-full.mjs failing    the suites that failed in the latest finished full run (Paseo's merge batch)
//   node tools/main-full.mjs draft-issue --result sweep-result.json [--head SHA] [--out DIR]   (a test aid; `run` does it itself)
//
// What `run` does: fetch origin/main, put the work tree <rx root>\main-full-src on that commit (detached),
// run `tools/sweep full` there through rx (name `main-full`, so it waits in the rx line and posts its board
// note), copy the sweep's result to <rx root>\main-full\results\<time>, and write the record
// <rx root>\main-full.json: the last run, the last pass and the last failure (commit and time), and what runs now.
// - --if-changed (the 04:00 schedule): nothing to do when origin/main is the commit of the last run.
// - The Tauri e2e (`gui`) is skipped when the board shows a person using renderpc (--gui auto, the default).
// - A failure whose suites are all on the load-sensitive list is tried once more (--only those suites);
//   passing then counts as a pass and is noted. Any other failure writes an issue draft (issue-draft.json/.md next to
//   the result) for the agent to create as a GL bug (label 버그, no assignee). Main is never reverted here.
// - Only one run at a time (main-full.lock with the pid); a second call says so and exits 0.
// Merge count: first-parent commits of origin/main since the last run (a merge commit or a squash commit is one each).
// Env for tests: MAIN_FULL_HOME (default the rx root, tools/rx-root.mjs), MAIN_FULL_RECORD, MAIN_FULL_SRC.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { rxRoot } from "./rx-root.mjs";
import { sameSuite } from "./sweep-shards.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const HOME = process.env.MAIN_FULL_HOME || rxRoot();
const RECORD = process.env.MAIN_FULL_RECORD || `${HOME}/main-full.json`;
const SRC = process.env.MAIN_FULL_SRC || `${HOME}/main-full-src`;
const WORK = `${HOME}/main-full`; // results\<time>, logs
const LOCK = `${HOME}/main-full.lock`;
const RX_NAME = "main-full";
const WT = `${HOME}/wt/${RX_NAME}`;
const BOARD = path.join(os.homedir(), ".paseo", "plugin-data", "vikunja-bridge", "board.d");
const LIMIT_DEFAULT = 5;
// Suites that failed only under load (the known list plus sweep.mjs FLAKY). All-of-these failing earns one more try.
const LOAD_SENSITIVE = ["web:pwa_flow", "web:member_flow", "web:modal_stack", "web:back", "web:drawer", "web:desk_", "web:store_crash", "relay:test", "rs:app/lib"];

const argv = process.argv.slice(2);
const cmd = argv[0];
const opt = (n, d) => { const i = argv.indexOf(`--${n}`); return i >= 0 && i + 1 < argv.length ? argv[i + 1] : d; };
const flag = (n) => argv.includes(`--${n}`);
const out = (s = "") => console.log(s);
const die = (s, code = 64) => { console.error(`main-full: ${s}`); process.exit(code); };
const now = () => new Date().toISOString();

function git(cwd, ...args) {
  const r = spawnSync("git", args, { cwd, encoding: "utf8", windowsHide: true, maxBuffer: 64 << 20 });
  return { ok: r.status === 0, out: (r.stdout || "").trim(), err: (r.stderr || "").trim() };
}
// The repository this script belongs to (its origin has main).
const REPO = (() => { const r = git(HERE, "rev-parse", "--show-toplevel"); return r.ok ? r.out : HERE; })();
const fetchMain = () => { const r = git(REPO, "fetch", "-q", "origin", "main"); if (!r.ok) console.error(`main-full: git fetch origin main failed: ${r.err}`); return r.ok; };
const rev = (cwd, ref) => { const r = git(cwd, "rev-parse", "--verify", "-q", `${ref}^{commit}`); return r.ok ? r.out : null; };

// ------------------------------------------------------------ the record
function readRecord() { try { return JSON.parse(fs.readFileSync(RECORD, "utf8")); } catch (_) { return { version: 1, history: [] }; } }
function writeRecord(rec) {
  fs.mkdirSync(path.dirname(RECORD), { recursive: true });
  const t = `${RECORD}.${process.pid}.tmp`;
  fs.writeFileSync(t, JSON.stringify(rec, null, 1) + "\n");
  fs.renameSync(t, RECORD);
}
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch (e) { return e.code === "EPERM"; } };
function lockHolder() {
  try { const l = JSON.parse(fs.readFileSync(LOCK, "utf8")); return alive(l.pid) ? l : null; } catch (_) { return null; }
}
function takeLock(info) {
  for (let i = 0; i < 2; i++) {
    try { fs.writeFileSync(LOCK, JSON.stringify({ pid: process.pid, startedAt: now(), ...info }), { flag: "wx" }); return true; }
    catch (e) { if (e.code !== "EEXIST") throw e; if (lockHolder()) return false; try { fs.unlinkSync(LOCK); } catch (_) {} }
  }
  return false;
}
const dropLock = () => { try { fs.unlinkSync(LOCK); } catch (_) {} };

// ------------------------------------------------------------ counting
// First-parent commits of `head` after `base`. null when base is unknown there.
function countMerges(head, base) {
  if (!base) return { n: null, why: "no earlier full run on record" };
  if (!rev(REPO, base)) return { n: null, why: `${base.slice(0, 7)} is not in this repository` };
  const r = git(REPO, "rev-list", "--first-parent", "--count", `${base}..${head}`);
  return r.ok ? { n: +r.out } : { n: null, why: r.err };
}
function mergeList(head, base, max = 40) {
  const args = ["log", "--first-parent", "--format=%h %s", `-${max}`, base && rev(REPO, base) ? `${base}..${head}` : head];
  const r = git(REPO, ...args);
  return r.ok && r.out ? r.out.split("\n") : [];
}
function baseFor(rec, since) {
  if (since === "ok") return rec.lastOk?.sha;
  if (since === "run" || !since) return rec.lastRun?.sha;
  return rev(REPO, since) || since;
}

function cmdCount() {
  if (flag("fetch")) fetchMain();
  const rec = readRecord();
  const headRef = opt("head", "origin/main");
  const head = rev(REPO, headRef);
  if (!head) die(`cannot resolve ${headRef}`);
  const since = opt("since", "run");
  const base = baseFor(rec, since);
  const c = countMerges(head, base);
  const what = since === "ok" ? "last passing full" : since === "run" ? "last full run" : `${since}`;
  if (c.n === null) out(`merges since ${what}: unknown (${c.why}); head ${head.slice(0, 7)}`);
  else out(`merges since ${what}: ${c.n} (base ${base.slice(0, 7)}, head ${head.slice(0, 7)} = ${headRef})`);
  return c.n;
}

function cmdStatus() {
  const rec = readRecord();
  const l = lockHolder();
  const show = (k, r) => out(`${k.padEnd(9)} ${r ? `${r.sha.slice(0, 7)}  ${r.result}  ${r.endedAt}  ${Math.round(r.seconds / 60)} min${r.failed?.length ? `  failed: ${r.failed.join(", ")}` : ""}${r.retried?.length ? `  passed on retry: ${r.retried.join(", ")}` : ""}${r.gui === "off" ? "  (gui skipped)" : ""}` : "-"}`);
  show("lastRun", rec.lastRun); show("lastOk", rec.lastOk); show("lastFail", rec.lastFail);
  out(`running   ${l ? `pid ${l.pid} since ${l.startedAt}, ${l.sha ? l.sha.slice(0, 7) : "?"}` : "no"}`);
  out(`record    ${RECORD}`);
}

// ------------------------------------------------------------ failing
// What main itself fails, for Paseo's merge batch (.paseo/merge-batch.json `baseFailing`): it does not blame a PR for
// these. stdout is the contract: `# commit:`, `# at:`, then one suite name per line, as in sweep-result.json.
const kst = (ms) => `${new Date(ms + 9 * 3600e3).toISOString().slice(0, 19)}+09:00`;
const readSweep = (dir) => JSON.parse(fs.readFileSync(`${dir}/sweep-result.json`, "utf8"));
// The sweep result of one results folder, or why it does not count as a finished full run.
function finishedRun(dir, folderAt) {
  let r;
  try { r = readSweep(dir); } catch (e) { return { why: e.code === "ENOENT" ? "no sweep-result.json" : `unreadable sweep-result.json (${e.message})` }; }
  if (r.tier !== "full" || !Array.isArray(r.suites)) return { why: "not a result of `sweep full`" };
  // rx keeps target/ between runs: a run cut off before its end leaves the earlier run's result to be copied.
  if (!(Date.parse(r.started) >= folderAt)) return { why: "its sweep-result.json is from an earlier run" };
  const build = r.suites.find((s) => s.phase === "build" && s.status === "fail");
  if (build) return { why: `${build.suite} failed` };
  if (!r.suites.some((s) => s.phase === "test" && s.status !== "skipped")) return { why: "no test ran" };
  return { r };
}
function cmdFailing() {
  const root = `${WORK}/results`;
  let names;
  try { names = fs.readdirSync(root); } catch (e) { die(`cannot read ${root} (the results are on renderpc): ${e.message}`, 66); }
  const runs = names.map((n) => /^(\d{4}-\d\d-\d\d)T(\d\d)-(\d\d)-(\d\d)-(\d{3})-([0-9a-f]{7,40})$/.exec(n)).filter(Boolean).sort((a, b) => (a[0] < b[0] ? 1 : -1));
  const skipped = [];
  for (const [name, day, h, m, s, ms, short] of runs) {
    const dir = `${root}/${name}`;
    const { r, why } = finishedRun(dir, Date.parse(`${day}T${h}:${m}:${s}.${ms}Z`));
    if (!r) { skipped.push(`${name}: ${why}`); continue; }
    // A suite that passed on `run`'s second try counts as passed, as in the record.
    let again = [];
    try { again = readSweep(`${dir}/retry`).suites.filter((x) => x.status === "pass" || x.status === "flaky").map((x) => x.suite); } catch (_) {}
    const sha = rev(REPO, short) || (readRecord().history || []).find((x) => x.sha?.startsWith(short))?.sha || short;
    for (const x of skipped) console.error(`main-full: skipped ${x}`);
    out(`# commit: ${sha}`);
    out(`# at: ${kst(Date.parse(r.started))}`);
    // A split suite's failure is printed with every name of its family (tools/sweep-shards.mjs): the merge batch checks
    // with fast or affected, which run `rel:core/membership` whole, while full runs it as `#1`..`#4`, and results
    // from before the split have the whole name. Either form then excuses the other.
    const shown = new Set();
    for (const n of failedNames(r)) if (!again.includes(n)) for (const m of sameSuite(n)) if (!shown.has(m)) { shown.add(m); out(m); }
    return 0;
  }
  die(`no finished full run in ${root}${skipped.length ? `: ${skipped.slice(0, 5).join("; ")}` : ""}`, 66);
}

// ------------------------------------------------------------ the board
// Is a person using renderpc (a live note that says in-use)? Then no windows: --skip gui.
function boardInUse() {
  let files = [];
  try { files = fs.readdirSync(BOARD).filter((f) => f.endsWith(".json")); } catch (_) { return null; }
  for (const f of files) {
    try {
      const n = JSON.parse(fs.readFileSync(path.join(BOARD, f), "utf8"));
      if (n.expiresAt && Date.parse(n.expiresAt) < Date.now()) continue;
      if (n.pid && !alive(n.pid)) continue;
      if (/in-use|사용 중|보이는 창|visible window/i.test(`${f} ${n.body || ""}`)) return `${f}: ${String(n.body || "").slice(0, 100)}`;
    } catch (_) {}
  }
  return null;
}

// ------------------------------------------------------------ running sweep through rx
function prepareSrc(sha) {
  if (!fs.existsSync(path.join(SRC, ".git"))) {
    git(REPO, "worktree", "prune");
    const r = git(REPO, "worktree", "add", "-q", "--detach", SRC, sha);
    if (!r.ok) die(`cannot create the work tree ${SRC}: ${r.err}`, 70);
  } else {
    let r = git(SRC, "checkout", "-q", "-f", "--detach", sha);
    if (!r.ok) die(`cannot check out ${sha.slice(0, 7)} in ${SRC}: ${r.err}`, 70);
    git(SRC, "clean", "-fdq");
  }
}
function runRx(sweepArgs, timeoutMin, logFile) {
  return new Promise((resolve) => {
    const rx = path.join(SRC, "tools", "rx.ps1");
    const line = `node tools/sweep.mjs ${sweepArgs}`;
    const log = fs.openSync(logFile, "a");
    fs.writeSync(log, `# ${now()} rx ${RX_NAME}: ${line}\n`);
    const p = spawn("pwsh", ["-NoProfile", "-NonInteractive", "-File", rx, "-As", RX_NAME, "-Timeout", String(timeoutMin), line], { cwd: SRC, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
    const pipe = (s) => { fs.writeSync(log, s); process.stdout.write(s); };
    p.stdout.on("data", pipe); p.stderr.on("data", pipe);
    p.on("close", (code) => { fs.writeSync(log, `# exit ${code}\n`); fs.closeSync(log); resolve(code ?? 1); });
    p.on("error", (e) => { fs.writeSync(log, `# spawn error ${e.message}\n`); resolve(127); });
  });
}
// Copy target/sweep of the rx work tree to a result folder; return the parsed result (logs point into the copy).
function collect(dest) {
  const from = path.join(WT, "target", "sweep");
  fs.mkdirSync(dest, { recursive: true });
  try { fs.cpSync(from, dest, { recursive: true, force: true }); } catch (e) { console.error(`main-full: could not copy ${from}: ${e.message}`); return null; }
  try {
    const r = JSON.parse(fs.readFileSync(path.join(dest, "sweep-result.json"), "utf8"));
    for (const s of r.suites) if (s.log && !/\/none$/.test(s.log)) s.log = path.join(dest, "logs", path.basename(s.log)).replace(/\\/g, "/");
    return r;
  } catch (_) { return null; }
}
const failedNames = (r) => r.suites.filter((s) => s.status === "fail").map((s) => s.suite);
const loadSensitive = (n) => LOAD_SENSITIVE.some((p) => n === p || n.startsWith(p));

// ------------------------------------------------------------ the issue draft
function makeDraft({ result, head, prevOkSha, prevOkAt, dest, logFile, gui, retried }) {
  const failed = result ? result.suites.filter((s) => s.status === "fail") : [];
  const suspects = mergeList(head, prevOkSha);
  const short = head.slice(0, 7);
  const names = failed.map((s) => s.suite);
  const title = `main의 sweep full 실패 (${short}): ${names.slice(0, 3).join(", ") || "결과 없음"}${names.length > 3 ? ` 외 ${names.length - 3}` : ""}`;
  const L = [];
  L.push(`main(\`${head}\`)에서 \`tools/sweep full\`이 실패했다. main은 되돌리지 않았다.`, "");
  L.push(`- 실행: ${new Date().toISOString()}, ${result ? `${Math.round(result.seconds / 60)}분, 실패 ${failed.length}개, 흔들림 ${result.flaky}개` : "결과 파일 없음(실행기가 끝나기 전에 끊김)"}${gui === "off" ? ", Tauri e2e(gui)는 건너뜀" : ""}`);
  L.push(`- 직전 통과: ${prevOkSha ? `\`${prevOkSha.slice(0, 7)}\` (${prevOkAt})` : "기록 없음"}`);
  if (retried?.length) L.push(`- 흔들리는 시험 목록의 시험이라 한 번 더 돌렸으나 다시 실패: ${retried.join(", ")}`);
  L.push(`- 결과 폴더(renderpc): \`${dest}\` (\`summary.txt\`, \`sweep-result.json\`, \`logs/\`); 실행기 로그: \`${logFile}\``, "");
  L.push("## 실패한 묶음", "");
  if (!failed.length) L.push("- (결과 파일에 실패 항목이 없다. 실행기 로그를 본다.)");
  for (const s of failed) L.push(`- \`${s.suite}\` (${s.why || "fail"}${s.retried ? ", 재시도 후에도 실패" : ""}) — 로그 \`${s.log}\``);
  L.push("", "## 범인 후보: 직전 통과 이후 main에 들어간 병합", "");
  if (!prevOkSha) L.push("(직전 통과 기록이 없어 main의 최근 병합만 적는다.)");
  if (!suspects.length) L.push("- (없음)");
  for (const s of suspects) L.push(`- ${s}`);
  L.push("", "## 다시 돌리기", "", "```", `node tools/main-full.mjs run --force`, "```");
  const description = L.join("\n") + "\n";
  const draft = { project: "GL", title, labels: ["버그"], assignee: null, description };
  fs.writeFileSync(path.join(dest, "issue-draft.json"), JSON.stringify(draft, null, 1) + "\n");
  fs.writeFileSync(path.join(dest, "issue-draft.md"), `# ${title}\n\n라벨: 버그 · 담당 없음\n\n${description}`);
  return draft;
}

function cmdDraftIssue() {
  const rf = opt("result");
  if (!rf) die("--result <sweep-result.json> needed");
  const rec = readRecord();
  const result = JSON.parse(fs.readFileSync(rf, "utf8"));
  const head = rev(REPO, opt("head", "origin/main"));
  if (!head) die("cannot resolve --head");
  const dest = path.resolve(opt("out", path.dirname(rf)));
  fs.mkdirSync(dest, { recursive: true });
  const d = makeDraft({ result, head, prevOkSha: rec.lastOk?.sha, prevOkAt: rec.lastOk?.endedAt, dest: dest.replace(/\\/g, "/"), logFile: "-", gui: "on" });
  out(`draft: ${path.join(dest, "issue-draft.md")}`);
  out(`title: ${d.title}`);
}

// ------------------------------------------------------------ run
async function cmdRun() {
  const dry = flag("dry-run");
  if (os.hostname().toUpperCase() !== (process.env.RX_HOST || "renderpc").toUpperCase() && !process.env.MAIN_FULL_HOME) die(`this runs on renderpc (this is ${os.hostname()}); use tools/rx --light or run it there`);
  const holder = lockHolder();
  if (holder) { out(`main-full: already running (pid ${holder.pid}, since ${holder.startedAt}, ${holder.sha?.slice(0, 7) || "?"}); not starting another`); return 0; }
  if (!flag("no-fetch") && !fetchMain()) die("cannot fetch origin/main", 69);
  const ref = opt("ref", "origin/main");
  const sha = rev(REPO, ref);
  if (!sha) die(`cannot resolve ${ref}`);
  const rec = readRecord();
  if (flag("if-changed") && !flag("force") && rec.lastRun?.sha === sha) { out(`main-full: ${ref} (${sha.slice(0, 7)}) is the commit of the last run (${rec.lastRun.result}, ${rec.lastRun.endedAt}); nothing to do`); return 0; }

  let gui = opt("gui", "auto");
  let guiWhy = "";
  if (gui === "auto") { const u = boardInUse(); gui = u ? "off" : "on"; guiWhy = u ? `board: ${u}` : ""; }
  const sweepArgs = opt("sweep-args", `full${gui === "off" ? " --skip gui" : ""}`);
  const timeout = +opt("timeout", "120");
  const stamp = now().replace(/[:.]/g, "-").replace(/Z$/, "");
  const dest = `${WORK}/results/${stamp}-${sha.slice(0, 7)}`;
  const logFile = `${WORK}/logs/${stamp}-${sha.slice(0, 7)}.log`;
  out(`main-full: ${ref} = ${sha.slice(0, 7)}; sweep ${sweepArgs}${guiWhy ? ` (${guiWhy})` : ""}; results ${dest}`);
  if (dry) { out("main-full: --dry-run, nothing started"); return 0; }

  if (!takeLock({ sha })) { out("main-full: another run took the lock; not starting"); return 0; }
  const startedAt = now();
  const t0 = Date.now();
  try {
    fs.mkdirSync(path.dirname(logFile), { recursive: true });
    prepareSrc(sha);
    let code = await runRx(sweepArgs, timeout, logFile);
    let result = collect(dest);
    const retried = [];
    let finalOk = code === 0 && !!result && !result.failed;
    // Only load-sensitive suites failed: once more, those only.
    if (!finalOk && result && result.failed) {
      const names = failedNames(result);
      if (names.length && names.every(loadSensitive)) {
        out(`main-full: only load-sensitive suites failed (${names.join(", ")}); trying those once more`);
        const code2 = await runRx(`full --only ${names.join(",")}${gui === "off" ? " --skip gui" : ""}`, timeout, logFile);
        const again = collect(`${dest}/retry`);
        if (code2 === 0 && again && !again.failed) { finalOk = true; retried.push(...names); }
      }
    }
    const endedAt = now();
    const base = { sha, startedAt, endedAt, seconds: Math.round((Date.now() - t0) / 1000), gui, rxExit: code, results: dest, log: logFile };
    const entry = finalOk
      ? { ...base, result: "ok", flaky: result?.suites.filter((s) => s.status === "flaky").map((s) => s.suite) || [], retried }
      : { ...base, result: "fail", failed: result ? failedNames(result) : [], retried: [] };
    const rec2 = readRecord();
    rec2.version = 1; rec2.history = rec2.history || [];
    const prevOk = rec2.lastOk;
    rec2.lastRun = entry;
    if (finalOk) rec2.lastOk = entry; else rec2.lastFail = entry;
    rec2.history = [...rec2.history, { sha, result: entry.result, endedAt, seconds: entry.seconds }].slice(-30);
    let draft = null;
    if (!finalOk) {
      draft = makeDraft({ result, head: sha, prevOkSha: prevOk?.sha, prevOkAt: prevOk?.endedAt, dest, logFile, gui, retried: result && failedNames(result).every(loadSensitive) ? failedNames(result) : [] });
      entry.issueDraft = `${dest}/issue-draft.json`;
    }
    writeRecord(rec2);
    out("");
    out(`main-full: ${entry.result.toUpperCase()} ${sha.slice(0, 7)} in ${Math.round(entry.seconds / 60)} min; record ${RECORD}`);
    if (retried.length) out(`main-full: passed on the second try: ${retried.join(", ")}`);
    if (draft) {
      out(`main-full: ISSUE DRAFT ${dest}/issue-draft.json — create it as a GL bug: title "${draft.title}", label 버그, no assignee, description = the draft's description. Do not revert main.`);
      return 1;
    }
    return 0;
  } finally { dropLock(); }
}

async function cmdAfterMerge() {
  const limit = +opt("limit", LIMIT_DEFAULT);
  if (!flag("no-fetch")) fetchMain();
  const rec = readRecord();
  const head = rev(REPO, "origin/main");
  if (!head) die("cannot resolve origin/main");
  const c = countMerges(head, rec.lastRun?.sha);
  const holder = lockHolder();
  out(`main-full: ${c.n === null ? `merge count unknown (${c.why})` : `${c.n} merges on main since the last full run (limit ${limit})`}${holder ? `; a run is going (pid ${holder.pid})` : ""}`);
  if (holder) return 0;
  if (c.n !== null && c.n < limit) return 0;
  if (flag("dry-run")) { out("main-full: due; --dry-run, nothing started"); return 0; }
  out("main-full: due; starting a full run");
  return cmdRun();
}

try {
  let code = 0;
  switch (cmd) {
    case "run": code = await cmdRun(); break;
    case "after-merge": code = await cmdAfterMerge(); break;
    case "count": cmdCount(); break;
    case "status": cmdStatus(); break;
    case "failing": code = cmdFailing(); break;
    case "draft-issue": cmdDraftIssue(); break;
    default: console.log(fs.readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n").slice(1, 25).map((l) => l.replace(/^\/\/ ?/, "")).join("\n")); code = cmd ? 64 : 0;
  }
  process.exit(code || 0);
} catch (e) { dropLockIfMine(); console.error(e.stack || e); process.exit(70); }
function dropLockIfMine() { try { if (JSON.parse(fs.readFileSync(LOCK, "utf8")).pid === process.pid) dropLock(); } catch (_) {} }
