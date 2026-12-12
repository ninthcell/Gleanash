// The `mac:rust` suite of tools/sweep.mjs (macOS only):
// the workspace's Rust tests as they run on a Mac, in three steps, each reported on its own line at the end.
//
//   node tools/sweep-mac-rust.mjs            (from anywhere; PATH needs $HOME/.cargo/bin)
//
//   1. `cargo test --workspace` in debug with small simulation seeds (3 each: SIM_SEEDS, MSIM_SEEDS, MSYNC_SEEDS, MODEL_SEEDS; a seed count
//      that is already in the environment is kept). Skipped by exact name: `live` (sync/tests/live.rs: starts the relay with wrangler),
//      `machine_refines_blob_model` (debug takes over 5 minutes; step 3), `simulation_archive_window` (step 2).
//   2. `simulation_archive_window` (sync/tests/sim.rs) at its own default seeds: it needs more than 3 and fails at SIM_SEEDS=3.
//   3. `machine_refines_blob_model` (sync/tests/model_blobs.rs) in the `simcheck` profile (release optimisation, assertions on), as renderpc runs it.
//
// The tests that are `cfg(windows)` are not compiled here; the ones with a Mac stand-in run. Exit code 1 if a step failed.
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SEEDS = { SIM_SEEDS: "3", MSIM_SEEDS: "3", MSYNC_SEEDS: "3", MODEL_SEEDS: "3" };
const small = Object.fromEntries(Object.entries(SEEDS).map(([k, v]) => [k, process.env[k] || v]));

const steps = [
  { name: "workspace", env: small, args: ["test", "--workspace", "--", "--exact", "--skip", "live", "--skip", "machine_refines_blob_model", "--skip", "simulation_archive_window"] },
  { name: "archive_window", env: { SIM_SEEDS: undefined }, args: ["test", "-p", "gleanash-sync", "--test", "sim", "--", "--exact", "simulation_archive_window"] },
  { name: "blob_model", env: {}, args: ["test", "-p", "gleanash-sync", "--test", "model_blobs", "--profile", "simcheck", "--", "--exact", "machine_refines_blob_model"] },
];

const done = [];
for (const st of steps) {
  const env = { ...process.env, ...st.env };
  for (const [k, v] of Object.entries(env)) if (v === undefined) delete env[k];
  console.log(`\n# mac:rust ${st.name}: cargo ${st.args.join(" ")}  ${JSON.stringify(st.env)}`);
  const t0 = Date.now();
  const r = spawnSync("cargo", st.args, { cwd: ROOT, env, stdio: "inherit" });
  done.push({ name: st.name, ok: r.status === 0, seconds: (Date.now() - t0) / 1000 });
}
console.log("\n# mac:rust " + done.map((d) => `${d.name} ${d.ok ? "ok" : "FAILED"} ${d.seconds.toFixed(0)} s`).join(", "));
process.exit(done.every((d) => d.ok) ? 0 : 1);
