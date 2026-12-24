// The `mac:rust` suite of tools/sweep.mjs (macOS only):
// the workspace's Rust tests as they run on a Mac, in steps, each reported on its own line at the end.
//
//   node tools/sweep-mac-rust.mjs            (from anywhere; PATH needs $HOME/.cargo/bin)
//
//   1. `cargo test --workspace` in debug with small simulation seeds (3 each: SIM_SEEDS, MSIM_SEEDS, MSYNC_SEEDS, MODEL_SEEDS; a seed count
//      that is already in the environment is kept). Skipped by exact name: `live` (sync/tests/live.rs: starts the relay with wrangler),
//      `machine_refines_blob_model` (debug takes over 5 minutes; step 3), `simulation_archive_window` (step 2).
//   2. `simulation_archive_window` (sync/tests/sim.rs) at its own default seeds: it needs more than 3 and fails at SIM_SEEDS=3.
//   3. `machine_refines_blob_model` (sync/tests/model_blobs.rs) in the `simcheck` profile (release optimisation, assertions on), as renderpc runs it.
//   4. Only where the login keychain is locked, which it always is in an ssh session: the Keychain tests, left out of step 1, run in this
//      user's login session (a one-off launchd job). Without a login session on the Mac this step fails.
//
// The tests that are `cfg(windows)` are not compiled here; the ones with a Mac stand-in run. Exit code 1 if a step failed.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SEEDS = { SIM_SEEDS: "3", MSIM_SEEDS: "3", MSYNC_SEEDS: "3", MODEL_SEEDS: "3" };
const small = Object.fromEntries(Object.entries(SEEDS).map(([k, v]) => [k, process.env[k] || v]));
const KEYCHAIN = ["keychain::tests::keychain_round_trip", "keychain::tests::erase_all_removes_every_item_of_the_service_only"];
const locked = spawnSync("security", ["show-keychain-info"], { stdio: "ignore" }).status !== 0;

const steps = [
  { name: "workspace", env: small, args: ["test", "--workspace", "--", "--exact", ...["live", "machine_refines_blob_model", "simulation_archive_window", ...(locked ? KEYCHAIN : [])].flatMap((t) => ["--skip", t])] },
  { name: "archive_window", env: { SIM_SEEDS: undefined }, args: ["test", "-p", "gleanash-sync", "--test", "sim", "--", "--exact", "simulation_archive_window"] },
  { name: "blob_model", env: {}, args: ["test", "-p", "gleanash-sync", "--test", "model_blobs", "--profile", "simcheck", "--", "--exact", "machine_refines_blob_model"] },
  ...(locked ? [{ name: "keychain", env: {}, run: keychainInLoginSession }] : []),
];

/** `argv` in the login session of this user (launchd's gui domain), its output printed when it ends. True when it exits with 0. */
function inLoginSession(argv, seconds) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gl-login-")), out = path.join(dir, "out.txt"), plist = path.join(dir, "job.plist");
  const domain = `gui/${process.getuid()}`, label = `gleanash.mac-rust.${process.pid}`;
  const text = (s) => `<string>${s.replace(/&/g, "&amp;").replace(/</g, "&lt;")}</string>`;
  fs.writeFileSync(plist, `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key>${text(label)}
<key>ProgramArguments</key><array>${["/bin/sh", "-c", '"$0" "$@"; echo "exit $?"', ...argv].map(text).join("")}</array>
<key>RunAtLoad</key><true/>
<key>StandardOutPath</key>${text(out)}
<key>StandardErrorPath</key>${text(out)}
</dict></plist>
`);
  const read = () => { try { return fs.readFileSync(out, "utf8"); } catch { return ""; } };
  const r = spawnSync("launchctl", ["bootstrap", domain, plist], { encoding: "utf8" });
  if (r.status === 0) for (const t0 = Date.now(); !/^exit \d+$/m.test(read()) && Date.now() - t0 < seconds * 1000;) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200);
  else console.log(`no job in the login session (${domain}): ${(r.stderr || "").trim()}. Is someone logged in on this Mac?`);
  spawnSync("launchctl", ["bootout", `${domain}/${label}`], { stdio: "ignore" });
  const said = read();
  console.log(said);
  fs.rmSync(dir, { recursive: true, force: true });
  return /^exit 0$/m.test(said);
}

function keychainInLoginSession() {
  const b = spawnSync("cargo", ["test", "-p", "gleanash", "--lib", "--no-run", "--message-format=json-render-diagnostics"], { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28 });
  const exe = (b.stdout || "").split("\n").filter((l) => l.startsWith("{")).map((l) => JSON.parse(l)).find((m) => m.reason === "compiler-artifact" && m.profile.test && m.executable);
  if (!exe) { console.log(`no test binary of gleanash: ${(b.stderr || "").slice(-1500)}`); return false; }
  return inLoginSession([exe.executable, "--exact", ...KEYCHAIN], 120);
}

const done = [];
for (const st of steps) {
  const env = { ...process.env, ...st.env };
  for (const [k, v] of Object.entries(env)) if (v === undefined) delete env[k];
  console.log(`\n# mac:rust ${st.name}: ${st.run ? "the login keychain is locked here; in the login session" : `cargo ${st.args.join(" ")}  ${JSON.stringify(st.env)}`}`);
  const t0 = Date.now();
  const ok = st.run ? st.run() : spawnSync("cargo", st.args, { cwd: ROOT, env, stdio: "inherit" }).status === 0;
  done.push({ name: st.name, ok, seconds: (Date.now() - t0) / 1000 });
}
console.log("\n# mac:rust " + done.map((d) => `${d.name} ${d.ok ? "ok" : "FAILED"} ${d.seconds.toFixed(0)} s`).join(", "));
process.exit(done.every((d) => d.ok) ? 0 : 1);
