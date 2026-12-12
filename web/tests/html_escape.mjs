// Ids and folder colours come from synced records, so another device chooses
// them. The core leaves unsafe ones out of the view (core/src/merge.rs
// `safe_id`, `safe_color`); the page escapes them all the same. A scan of
// web/js for an id put into markup as it is, and the colour helper itself.
//   node web/tests/html_escape.mjs
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const JS = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "js");
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : `  — got ${JSON.stringify(got)}`)); if (!ok) fails++; };

/** A `data-…="…"` attribute (its value may hold `${…}` with quotes inside). */
const DATA_ATTR = /\bdata-[a-z-]+="((?:\$\{(?:[^{}]|\{[^{}]*\})*\}|[^"$`])*)"/g;
const HOLE = /\$\{((?:[^{}]|\{[^{}]*\})*)\}/g;
const NAMES_AN_ID = /\b(id|fid|kid|member|device)\b/;
const ESCAPED = /^\s*(esc|CSS\.escape|encodeURIComponent)\(/;
/** An id as the text of an element. */
const BARE_TEXT = />\s*\$\{\s*(?:[\w$]+\.)*(?:id|fid|kid)\s*\}/g;
/** A record's colour written into a style by hand (`folderColorStyle` checks it). */
const RAW_COLOR = /style="[^"]*\$\{[^}]*\.color\b/g;

export function unescaped(src) {
  const found = [];
  src.split("\n").forEach((line, i) => {
    for (const a of line.matchAll(DATA_ATTR)) {
      for (const h of a[1].matchAll(HOLE)) if (NAMES_AN_ID.test(h[1]) && !ESCAPED.test(h[1])) found.push(`${i + 1}: ${a[0]}`);
    }
    for (const re of [BARE_TEXT, RAW_COLOR]) for (const m of line.matchAll(re)) found.push(`${i + 1}: ${m[0]}`);
  });
  return found;
}

// The scan sees what it is for.
for (const bad of ['`<img data-orig="${it.id}">`', '`<b data-v="folder:${f.id}">`', '`<b data-to="${fid || ""}">`', "`<b>${f.id}</b>`", '`style="color:${esc(f.color)}"`']) {
  check(unescaped(bad).length === 1, `the scan finds ${bad}`, unescaped(bad));
}

const files = fs.readdirSync(JS).filter((f) => f.endsWith(".js"));
const found = files.flatMap((f) => unescaped(fs.readFileSync(path.join(JS, f), "utf8")).map((x) => `${f}:${x}`));
check(files.length > 30 && found.length === 0, "no id or colour goes into markup as it is", found);

const core = fs.readFileSync(path.join(JS, "1-core.js"), "utf8");
const line = (name) => core.split("\n").find((l) => l.startsWith(`const ${name} = `));
const { esc, folderColorStyle } = new Function(`${line("esc")}\n${line("folderColorStyle")}\nreturn { esc, folderColorStyle };`)();
check(esc(`"><meta x='1'>&`) === "&quot;&gt;&lt;meta x=&#39;1&#39;&gt;&amp;", "esc closes no attribute and opens no element");
check(folderColorStyle("#8a5a44") === 'style="color:#8a5a44"', "a #rrggbb colour is used");
const bad = ["", undefined, "red", "#fff", "#123456;position:fixed;inset:0", '#123456" onclick="x', "url(x)"];
check(bad.every((c) => folderColorStyle(c) === ""), "any other colour is dropped", bad.map(folderColorStyle));

console.log(fails ? `${fails} FAILED` : "all html escape checks passed");
process.exit(fails ? 1 : 0);
