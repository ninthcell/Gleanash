// Where do the videos of a library keep their `moov` box?
//
//   GL_PASSWORD=... node tools/moov-survey.mjs --library <folder of a COPY of the library> [--exe <gleanash-desktop.exe>]
//
// Starts the desktop program on the folder with a throw-away profile (test control
// channel, no sync, no window), opens the library with the password from GL_PASSWORD,
// asks for `moov_survey` and prints its answer: counts, shares and a size-class table.
// For each MP4 / QuickTime original held here the program decrypts the first 64 KiB
// plus one segment per skipped box, never the file; no item id, name or content is
// printed or written.
//
// Run it on a COPY of the library folder (opening a folder lets the program record a
// device marker in it), and never with the real profile: the profile used here is a
// temporary folder.
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const args = process.argv.slice(2);
const opt = (n, d) => { const i = args.indexOf(n); return i >= 0 ? args[i + 1] : d; };
const lib = opt("--library");
const exe = opt("--exe", path.join(ROOT, "target", "release", "gleanash-desktop.exe"));
const pw = process.env.GL_PASSWORD;
if (!lib || !pw) {
  console.error("usage: GL_PASSWORD=... node tools/moov-survey.mjs --library <folder of a copy of the library> [--exe <gleanash-desktop.exe>]");
  process.exit(2);
}
if (!fs.existsSync(exe)) { console.error(`no ${exe} (cargo build --release -p gleanash-desktop --features test-hooks, or --exe)`); process.exit(2); }

const profile = fs.mkdtempSync(path.join(os.tmpdir(), "gl-moov-"));
const p = spawn(exe, ["--background", "--no-sync"], { env: { ...process.env, GLEANASH_APPDATA: profile, GLEANASH_TEST_CONTROL: "1", GL_PASSWORD: "" }, stdio: ["pipe", "pipe", "inherit"] });
const waiting = new Map();
let buf = "";
p.stdout.on("data", (d) => {
  buf += d;
  for (let i; (i = buf.indexOf("\n")) >= 0;) {
    const line = buf.slice(0, i).trim();
    buf = buf.slice(i + 1);
    if (!line.startsWith("@")) continue;
    let m; try { m = JSON.parse(line.slice(1)); } catch { continue; }
    if (m.id !== undefined && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
  }
});
let n = 0;
const call = (cmd, timeoutMs = 600000) => new Promise((res, rej) => {
  const id = ++n;
  const t = setTimeout(() => rej(new Error(`${cmd.cmd}: no answer`)), timeoutMs);
  waiting.set(id, (m) => { clearTimeout(t); m.ok ? res(m.result) : rej(new Error(`${cmd.cmd}: ${m.code}: ${m.error}`)); });
  p.stdin.write(JSON.stringify({ v: 1, id, ...cmd }) + "\n");
});

let code = 0;
try {
  await call({ cmd: "open", dir: lib, password: pw });
  const r = await call({ cmd: "moov_survey" });
  console.log(JSON.stringify(r, null, 2));
  const pct = (x) => (x === null ? "-" : `${(x * 100).toFixed(1)} %`);
  console.error(`video files here: ${r.candidates - r.not_here} of ${r.candidates} (${r.not_here} not on this device); moov first ${r.front}, moov last ${r.back} → ${pct(r.back_ratio)} of the classified have moov last`);
  await call({ cmd: "close" }).catch(() => {});
} catch (e) {
  console.error(String(e.message || e));
  code = 1;
} finally {
  try { p.stdin.write(JSON.stringify({ v: 1, id: 0, cmd: "quit" }) + "\n"); } catch {}
  setTimeout(() => { p.kill(); fs.rmSync(profile, { recursive: true, force: true }); process.exit(code); }, 1500);
}
