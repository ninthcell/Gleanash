// Text contrast of the colour tokens in web/style.css, light (mist) and dark
// (graphite): every text token on every background it is used on, with
// translucent fills composited over the surface under them (WCAG 2 ratio).
// Also checks that the two copies of the dark block (system setting / manual
// choice) are equal.
//   node web/tests/contrast.mjs [--all]
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const css = fs.readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "style.css"), "utf8");
const block = (re) => { const m = css.match(re); if (!m) throw new Error("block not found: " + re); return m[1]; };
const light = block(/\n:root \{([\s\S]*?)\n\}/);
const darkSys = block(/:root:not\(\[data-theme="light"\]\) \{([\s\S]*?)\n  \}/);
const darkMan = block(/:root\[data-theme="dark"\] \{([\s\S]*?)\n\}/);
const norm = (s) => s.split("\n").map((l) => l.trim()).filter(Boolean).join("\n");
let fails = 0;
if (norm(darkSys) !== norm(darkMan)) { console.log("FAIL the two dark blocks differ"); fails++; } else console.log("ok   the two dark blocks are equal");

const vars = (text, base = {}) => {
  const v = { ...base };
  for (const m of text.matchAll(/--([a-z0-9-]+):\s*([^;]+);/g)) v[m[1]] = m[2].trim();
  return v;
};
const L = vars(light), D = vars(darkSys, L);
const resolve = (v, s, d = 0) => { if (d > 8) throw new Error(s); return s.replace(/var\(--([a-z0-9-]+)\)/g, (_, n) => resolve(v, v[n], d + 1)); };
const parse = (s) => {
  s = s.trim();
  let m = s.match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i);
  if (m) { let h = m[1]; if (h.length === 3) h = [...h].map((c) => c + c).join(""); return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)).concat(1); }
  m = s.match(/^rgba?\(([^)]+)\)$/);
  if (m) { const p = m[1].split(",").map((x) => parseFloat(x)); return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1]; }
  throw new Error("colour? " + s);
};
const over = (top, under) => { const a = top[3]; return [0, 1, 2].map((i) => top[i] * a + under[i] * (1 - a)).concat(1); };
const lum = (c) => { const f = (x) => { x /= 255; return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]); };
const ratio = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
const hex = (c) => "#" + c.slice(0, 3).map((x) => Math.round(x).toString(16).padStart(2, "0")).join("");

const rows = [];
function theme(name, v) {
  const col = (n) => parse(resolve(v, `var(--${n})`));
  // A surface is a token, or "fill over surface".
  const surf = (spec) => spec.split(" over ").reverse().map(col).reduce((under, top) => over(top, under));
  const pairs = [
    // text on the window background (lightest and darkest end of the gradient)
    ...["ink", "muted", "accent", "ok", "warn", "danger"].flatMap((t) => ["bg-0", "bg-2"].map((b) => [t, b])),
    // text on the surfaces: sheet (base), opaque buttons (solid), cards
    ...["ink", "muted", "accent", "ok", "warn", "danger"].flatMap((t) => ["base", "solid", "card"].map((b) => [t, b])),
    // fills (chips, secondary buttons, notes) and selection
    ...["ink", "muted"].flatMap((t) => ["fill over base", "fill over bg-0", "fill over bg-2", "fill-2 over base", "sel over base", "sel over bar over bg-2", "bar over bg-0", "bar over bg-2"].map((b) => [t, b])),
    ["ink", "fill over card"],
    // inverted: selected chip, primary button, toast
    ["base", "ink"], ["on-accent", "accent"], ["on-status", "ok"], ["on-status", "danger"], ["on-status", "warn"],
    // status text on its own tinted background (banners, destructive buttons, notices)
    ["ok", "ok-soft"], ["warn", "warn-soft"], ["danger", "danger-soft"],
    ["danger", "fill over base"],
  ];
  for (const [t, b] of pairs) {
    const bg = surf(b), fg = col(t), r = ratio(fg, bg);
    rows.push({ theme: name, text: t, bg: b, at: hex(bg), r });
    if (r < 4.5) fails++;
  }
  // over photographs (same in both themes): ink on the white pills over black and white pictures
  for (const photo of [[0, 0, 0, 1], [255, 255, 255, 1]]) {
    for (const [pill, texts] of [["on-photo", [[30, 34, 40, 1]]], ["on-photo-strong", [[30, 34, 40, 1], [75, 81, 91, 1]]]]) {
      const bg = over(col(pill), photo);
      for (const fg of texts) { const r = ratio(fg, bg); rows.push({ theme: name, text: hex(fg), bg: `${pill} over ${photo[0] ? "white" : "black"} photo`, at: hex(bg), r }); if (r < 4.5) fails++; }
    }
  }
}
theme("light", L);
theme("dark", D);
const all = process.argv.includes("--all");
console.log("| theme | text | background | at | ratio |\n|---|---|---|---|---|");
for (const x of rows) if (all || x.r < 4.5) console.log(`| ${x.theme} | ${x.text} | ${x.bg} | ${x.at} | ${x.r.toFixed(2)}${x.r < 4.5 ? " FAIL" : ""} |`);
console.log(fails ? `${fails} below 4.5:1` : "all pairs 4.5:1 or more");
process.exit(fails ? 1 : 0);
