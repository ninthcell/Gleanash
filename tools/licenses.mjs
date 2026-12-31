// The open-source licence notice of the apps.
//
//   node tools/licenses.mjs           writes web/third-party-licenses.json
//   node tools/licenses.mjs --check   exit 1 when that file is not what this script would write now, or a
//                                     shipped crate has a licence we do not allow (GPL family and the like)
//
// What ships: the Rust crates the desktop app (`gleanash-desktop`, Windows and macOS), the iPhone app (`gleanash-mobile`) and
// the web app's core (`gleanash-wasm`, wasm32) are built from, through normal dependencies only (build and dev dependencies are not in
// the program), read from `cargo metadata --locked`; plus the JavaScript we vendor (`web/vendor/`). Each crate's own
// licence files (LICENSE*, COPYING*, NOTICE*) are copied word for word, so its copyright lines are kept; identical texts
// are stored once. A crate without such a file gets the standard text of its licence (`tools/licenses/`).
// The web build (web/build.mjs) puts the file in the site; desktop and web show it under 설정 / 더 보기
// → 오픈소스 라이선스 (web/js/5c-install.js `openLicenses`).
//
// Needs the crates' sources in the cargo registry: run `cargo fetch --locked` first on a fresh machine.
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const OUT = path.join(ROOT, "web", "third-party-licenses.json");
const STD = path.join(ROOT, "tools", "licenses");

/** The programs we ship and the targets each is built for. */
const ROOTS = [
  { pkg: "gleanash-desktop", targets: ["x86_64-pc-windows-msvc", "aarch64-apple-darwin"] },
  { pkg: "gleanash-mobile", targets: ["aarch64-apple-ios"] },
  { pkg: "gleanash-wasm", targets: ["wasm32-unknown-unknown"] },
];

/**
 * Licences a shipped crate may carry (SPDX ids). Anything else, notably GPL / LGPL / AGPL / SSPL and unknown ones,
 * fails `--check`. The apps are GPL-3.0 (LICENSE at the root), but the owner also ships them as store builds; only
 * permissive crates keep that open. An `A OR B`
 * expression passes when one side passes; `A AND B` (and `WITH`) needs every licence to pass.
 */
const ALLOWED = new Set(["MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0",
  "Unicode-DFS-2016", "0BSD", "Unlicense", "CC0-1.0", "BSL-1.0", "MPL-2.0", "CDLA-Permissive-2.0", "LLVM-exception"]);

/**
 * What ships but is not a crate in cargo metadata: the JavaScript we vendor into the web app (web/vendor/, with the
 * licence file next to it) and the Rust standard library compiled into every binary (standard texts, `std`).
 */
const VENDORED = [
  { name: "jsQR", version: "1.4.0", license: "Apache-2.0", repository: "https://github.com/cozmo/jsQR", files: ["web/vendor/jsqr/LICENSE"] },
  {
    name: "pdf.js (pdfjs-dist)", version: "6.5.438", license: "Apache-2.0", repository: "https://github.com/mozilla/pdf.js",
    files: [
      "web/vendor/pdfjs/LICENSE",
      "web/vendor/pdfjs/cmaps/LICENSE",
      "web/vendor/pdfjs/standard_fonts/LICENSE_FOXIT",
      "web/vendor/pdfjs/standard_fonts/LICENSE_LIBERATION",
      "web/vendor/pdfjs/wasm/LICENSE_JBIG2",
      "web/vendor/pdfjs/wasm/LICENSE_OPENJPEG",
      "web/vendor/pdfjs/wasm/LICENSE_PDFJS_JBIG2",
      "web/vendor/pdfjs/wasm/LICENSE_PDFJS_OPENJPEG",
    ],
  },
  { name: "Rust standard library", version: "", license: "MIT OR Apache-2.0", repository: "https://github.com/rust-lang/rust", copyright: "Copyright (c) The Rust Project Developers", std: ["MIT", "Apache-2.0"] },
];

function metadata(target) {
  const out = execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", target], { cwd: ROOT, maxBuffer: 1 << 28, encoding: "utf8" });
  return JSON.parse(out);
}

/** The ids of the non-workspace packages `root` pulls in through normal dependencies on one target. */
function shipped(meta, root) {
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const start = meta.packages.find((p) => p.name === root && p.source == null);
  if (!start) throw new Error(`licenses.mjs: no workspace package ${root}`);
  const seen = new Set();
  const todo = [start.id];
  while (todo.length) {
    const id = todo.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    for (const d of nodes.get(id).deps) if (d.dep_kinds.some((k) => k.kind == null)) todo.push(d.pkg);
  }
  return [...seen];
}

const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)([-._].*)?$/i;

/** The crate's own licence files, sorted by name; `[]` when it has none. */
function licenceFiles(pkg) {
  const dir = path.dirname(pkg.manifest_path);
  const names = new Set();
  for (const f of fs.readdirSync(dir, { withFileTypes: true })) {
    if (f.isFile() && LICENSE_FILE.test(f.name)) names.add(f.name);
    // A few crates keep them in LICENSES/ or license/.
    if (f.isDirectory() && /^licen[cs]es?$/i.test(f.name)) for (const g of fs.readdirSync(path.join(dir, f.name), { withFileTypes: true })) if (g.isFile()) names.add(`${f.name}/${g.name}`);
  }
  if (pkg.license_file) names.add(path.relative(dir, path.resolve(dir, pkg.license_file)).replace(/\\/g, "/"));
  return [...names].filter((n) => !n.startsWith("..") && fs.existsSync(path.join(dir, n))).sort().map((n) => ({ name: n, text: fs.readFileSync(path.join(dir, n), "utf8") }));
}

/** The SPDX ids an expression names, without operators and brackets. */
const ids = (expr) => (expr || "").replace(/[()]/g, " ").split(/\s+/).filter((w) => w && !/^(AND|OR|WITH)$/.test(w)).map((w) => w.replace(/\+$/, ""));

/** Whether a licence expression is allowed (see ALLOWED). Old crates write `/` for OR. */
function allowed(expr) {
  if (!expr) return false;
  const e = expr.replace(/\//g, " OR ").trim();
  const or = splitTop(e, "OR");
  if (or.length > 1) return or.some(allowed);
  const and = splitTop(e, "AND");
  if (and.length > 1) return and.every(allowed);
  const w = splitTop(e, "WITH");
  if (w.length > 1) return w.every(allowed);
  if (e.startsWith("(") && e.endsWith(")")) return allowed(e.slice(1, -1));
  return ALLOWED.has(e.replace(/\+$/, ""));
}
/** `s` split at `op` outside brackets. */
function splitTop(s, op) {
  const parts = [];
  let depth = 0, cur = "";
  for (const tok of s.split(/(\(|\)|\s+)/).filter((x) => x !== undefined && x !== "")) {
    if (tok === "(") depth++;
    if (tok === ")") depth--;
    if (depth === 0 && tok === op) { parts.push(cur.trim()); cur = ""; continue; }
    cur += tok;
  }
  parts.push(cur.trim());
  return parts.filter(Boolean);
}

const norm = (t) => t.replace(/\r\n?/g, "\n").replace(/^﻿/, "").replace(/[ \t]+$/gm, "").trim() + "\n";

/** The standard text of an SPDX licence (tools/licenses/<id>.txt), or null. */
function standard(id) {
  const p = path.join(STD, `${id}.txt`);
  // The copyright line with placeholders goes: the entry names the crate's authors instead (`copyright`).
  return fs.existsSync(p) ? fs.readFileSync(p, "utf8").split(/\r?\n/).filter((l) => !/<year>/.test(l)).join("\n") : null;
}

export function build() {
  const pkgs = new Map();
  for (const r of ROOTS) for (const t of r.targets) {
    const meta = metadata(t);
    const byId = new Map(meta.packages.map((p) => [p.id, p]));
    for (const id of shipped(meta, r.pkg)) { const p = byId.get(id); if (p.source != null) pkgs.set(`${p.name} ${p.version}`, p); }
  }
  const texts = new Map(); // sha -> text
  const put = (text) => { const t = norm(text); const h = crypto.createHash("sha256").update(t).digest("hex").slice(0, 16); texts.set(h, t); return h; };
  const problems = [];
  const entries = [];
  for (const p of [...pkgs.values()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))) {
    const license = (p.license || "").replace(/\//g, " OR ").replace(/\s+/g, " ").trim();
    if (!allowed(license)) problems.push(`${p.name} ${p.version}: licence "${p.license || p.license_file || "none"}" is not allowed`);
    const files = licenceFiles(p).map((f) => ({ name: f.name, text: put(f.text) }));
    const entry = { name: p.name, version: p.version, license, repository: p.repository || p.homepage || `https://crates.io/crates/${p.name}`, files };
    if (!files.length) {
      // The holders as the crate names them (names only, no addresses).
      const who = (p.authors || []).map((a) => a.replace(/\s*<[^>]*>\s*/g, "").trim()).filter(Boolean);
      entry.copyright = `Copyright (c) ${who.length ? who.join(", ") : `the ${p.name} authors`}`;
      // No file in the package: the standard text of each licence it names.
      for (const id of [...new Set(ids(license))]) {
        const s = standard(id);
        if (s) files.push({ name: `${id} (standard text)`, text: put(s) });
        else problems.push(`${p.name} ${p.version}: no licence file and no standard text for ${id} in tools/licenses/`);
      }
    }
    entries.push(entry);
  }
  for (const v of VENDORED) {
    const files = (v.files || []).map((f) => ({ name: path.basename(f), text: put(fs.readFileSync(path.join(ROOT, f), "utf8")) }))
      .concat((v.std || []).map((id) => ({ name: `${id} (standard text)`, text: put(standard(id)) })));
    entries.push({ name: v.name, version: v.version, license: v.license, repository: v.repository, ...(v.copyright ? { copyright: v.copyright } : {}), files });
  }
  entries.sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()) || a.version.localeCompare(b.version));
  // Only the texts in use, in a stable order.
  const used = [...new Set(entries.flatMap((e) => e.files.map((f) => f.text)))].sort();
  const doc = { about: "Open-source software in Gleanash and Gleanash Go, written by tools/licenses.mjs; do not edit by hand.", packages: entries, texts: Object.fromEntries(used.map((h) => [h, texts.get(h)])) };
  return { json: JSON.stringify(doc, null, 1) + "\n", problems, count: entries.length, textCount: used.length };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const check = process.argv.includes("--check");
  const r = build();
  for (const p of r.problems) console.error("licenses: " + p);
  if (check) {
    const now = fs.existsSync(OUT) ? fs.readFileSync(OUT, "utf8").replace(/\r\n/g, "\n") : "";
    const stale = now !== r.json;
    if (stale) console.error("licenses: web/third-party-licenses.json is out of date: run `node tools/licenses.mjs` and commit it");
    if (stale || r.problems.length) process.exit(1);
    console.log(`licenses: ${r.count} packages, ${r.textCount} licence texts, up to date, all allowed`);
  } else {
    fs.writeFileSync(OUT, r.json);
    console.log(`licenses: wrote ${path.relative(ROOT, OUT)}: ${r.count} packages, ${r.textCount} licence texts, ${(r.json.length / 1024).toFixed(0)} KB${r.problems.length ? `, ${r.problems.length} problems` : ""}`);
    if (r.problems.length) process.exit(1);
  }
}
