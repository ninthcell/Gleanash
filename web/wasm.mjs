// Builds core.wasm (crate wasm/, gleanash-wasm) for wasm32-unknown-unknown
// with nothing but cargo. Its own target dir (target/wasm) and size settings
// passed on the command line, so it does not disturb other builds of the
// workspace (root Cargo.toml profiles stay as they are).
//   import { buildWasm } from "./wasm.mjs";  const bytes = buildWasm();
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
export const WASM_OUT = path.join(ROOT, "target", "wasm", "wasm32-unknown-unknown", "release", "gleanash_wasm.wasm");

/** Build (incrementally) and return the bytes; throws with cargo's output on failure. */
export function buildWasm({ locked = false } = {}) {
  const args = ["build", ...(locked ? ["--locked"] : []), "-p", "gleanash-wasm", "--target", "wasm32-unknown-unknown", "--release", "--target-dir", path.join(ROOT, "target", "wasm"),
    "--config", 'profile.release.opt-level="z"',
    // The lattice (libcrux) and hash crates for speed: opt-level z makes libcrux 3-9x slower;
    // opt-level 3 costs about 100 KB of module over z. Everything else stays small.
    ...["libcrux-ml-dsa", "libcrux-ml-kem", "libcrux-sha3", "libcrux-intrinsics", "sha2"].flatMap((p) => ["--config", `profile.release.package.${p}.opt-level=3`]),
    "--config", "profile.release.lto=true", "--config", "profile.release.codegen-units=1",
    "--config", 'profile.release.panic="abort"', "--config", "profile.release.strip=true"];
  const r = spawnSync("cargo", args, { cwd: ROOT, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  if (r.error || r.status !== 0) {
    throw new Error((r.stderr || String(r.error)) + "\ncore.wasm needs cargo and `rustup target add wasm32-unknown-unknown` (web/build.mjs also takes --wasm=<prebuilt .wasm>)");
  }
  return fs.readFileSync(WASM_OUT);
}
