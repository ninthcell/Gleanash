#!/usr/bin/env node
// Links this worktree's `private/` to the main checkout's `private/`.
//
// `private/` is a folder git ignores: a clone of the private repository that holds the documents
// that are not public (others, design/, spikes/ ...). A worktree does not get
// ignored files, so without this link `private/docs/...` is missing there.
//
//   node tools/private-link.mjs            run once when you start in a worktree
//   node tools/private-link.mjs --check    only say what it would do (changes nothing)
//
// - In the main checkout, or when `private/` already exists here (a folder or a link, even a broken one): does nothing.
// - Otherwise: a directory junction (Windows; no administrator rights needed, same as `mklink /J`) or
//   a symlink (macOS, Linux) from `<worktree>/private` to `<main checkout>/private`.
// - The main checkout is the first entry of `git worktree list --porcelain`.
// - When the main checkout has no `private/` yet, it says so and exits 0 (nothing to link to).
// Exit codes: 0 done or nothing to do, 1 the link could not be made, 2 not inside a git worktree.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const dry = process.argv.includes("--check");
const git = (...a) => execFileSync("git", a, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();

let top, main;
try {
  top = path.resolve(git("rev-parse", "--show-toplevel"));
  const first = git("worktree", "list", "--porcelain").split(/\r?\n/).find((l) => l.startsWith("worktree "));
  if (!first) throw new Error("git worktree list printed no worktree");
  main = path.resolve(first.slice("worktree ".length));
} catch (e) {
  console.error(`private-link: not inside a git worktree (${String(e.stderr || e.message || e).trim()})`);
  process.exit(2);
}

const same = (a, b) => (process.platform === "win32" ? a.toLowerCase() === b.toLowerCase() : a === b);
const link = path.join(top, "private");
const target = path.join(main, "private");

if (same(top, main)) {
  console.log("private-link: this is the main checkout; its private/ is the real folder (clone Gleanash-private here), nothing to link");
  process.exit(0);
}
let have = false;
try { fs.lstatSync(link); have = true; } catch {}
if (have) {
  console.log(`private-link: ${link} already exists, nothing to do`);
  process.exit(0);
}
if (!fs.existsSync(target)) {
  console.log(`private-link: the main checkout has no private/ yet (${target}), nothing to link to`);
  process.exit(0);
}
if (dry) {
  console.log(`private-link: would link ${link} -> ${target}`);
  process.exit(0);
}
try {
  fs.symlinkSync(target, link, process.platform === "win32" ? "junction" : "dir");
} catch (e) {
  console.error(`private-link: could not link ${link} -> ${target}: ${e.message}`);
  process.exit(1);
}
console.log(`private-link: linked ${link} -> ${target}`);
