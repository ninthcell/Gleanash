// The colour under the status bar against the page it frames. On Android the
// installed app's OS status bar (clock, wifi, battery) is painted with
// theme-color, so it must equal the colour at the top edge of the page or a seam
// shows. That edge is --bg-0 (the first stop of the window gradient, style.css
// §3), or --viewer-bg while the full-screen viewer covers it. On iOS 26+ an
// installed PWA gets no theme-color and is drawn fullscreen, and since iOS 27 the
// system blurs its top; the buttons at the top of a screen stand below that blur
// (--ios-top-blur). Checks the static metas in index.html, the values 1-core.js
// swaps in (theme choice, viewer, the installed-app class), that room, that the
// window gradient really paints, and the install manifest (one colour only: the
// light value).
//   node web/tests/theme_color.mjs
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => fs.readFileSync(path.join(WEB, p), "utf8");
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : `  — got ${JSON.stringify(got)}`)); if (!ok) fails++; };

// ---- the page colour per theme (style.css §1 tokens)
const css = read("style.css");
const block = (re) => { const m = css.match(re); if (!m) throw new Error("block not found: " + re); return m[1]; };
const vars = (text) => {
  const v = {};
  for (const m of text.matchAll(/--([a-z0-9-]+):\s*([^;]+);/g)) v[m[1]] = m[2].trim();
  return v;
};
const light = vars(block(/\n:root \{([\s\S]*?)\n\}/));
const dark = { ...light, ...vars(block(/:root:not\(\[data-theme="light"\]\) \{([\s\S]*?)\n  \}/)) };
const resolve = (v, s, d = 0) => {
  if (d > 8) throw new Error("--" + s);
  return s.replace(/var\(--([a-z0-9-]+)\)/g, (_, n) => resolve(v, v[n], d + 1));
};
const token = (v, name) => resolve(v, v[name]).toLowerCase();

// ---- the static metas (first paint, before app.js runs)
const metach = (scheme) => {
  const m = read("index.html").match(new RegExp(`<meta name="theme-color" content="(#[0-9a-fA-F]{3,8})" media="\\(prefers-color-scheme: ${scheme}\\)">`));
  return m && m[1].toLowerCase();
};
const metaLight = metach("light"), metaDark = metach("dark");
check(metaLight === token(light, "bg-0"), "index.html light theme-color is the page's top edge (--bg-0)", { meta: metaLight, "bg-0": token(light, "bg-0") });
check(metaDark === token(dark, "bg-0"), "index.html dark theme-color is the page's top edge (--bg-0)", { meta: metaDark, "bg-0": token(dark, "bg-0") });

// ---- the values the app swaps in (manual theme, and the viewer)
const core = read("js/1-core.js");
const map = (name) => {
  const m = core.match(new RegExp(`const ${name} = \\{ light: "(#[0-9a-fA-F]{3,8})", dark: "(#[0-9a-fA-F]{3,8})" \\};`));
  return m && { light: m[1].toLowerCase(), dark: m[2].toLowerCase() };
};
const want = map("THEME_COLORS"), viewer = map("VIEWER_THEME_COLORS");
check(!!want, "1-core.js has a THEME_COLORS map", want);
check(want && want.light === metaLight && want.dark === metaDark, "1-core.js THEME_COLORS equal the static metas", want);
check(viewer && viewer.light === token(light, "viewer-bg") && viewer.dark === token(dark, "viewer-bg"), "1-core.js VIEWER_THEME_COLORS equal --viewer-bg", { viewer, "viewer-bg": { light: token(light, "viewer-bg"), dark: token(dark, "viewer-bg") } });
check(/\bsetThemeColorViewer\(true\)/.test(read("js/4-viewer.js")) && /\bsetThemeColorViewer\(false\)/.test(read("js/4-viewer.js")), "the viewer sets its colour on open and restores it on close");

// ---- the install manifest: one colour for both schemes, so the light default
const manifest = JSON.parse(read("manifest.webmanifest"));
check(manifest.theme_color.toLowerCase() === metaLight, "manifest theme_color is the light value", { manifest: manifest.theme_color, meta: metaLight });

// ---- the top edge of the page. The window gradient
// must actually paint: body's own background would hide it, and the top edge
// would be flat --bg-1.
const htmlBody = css.match(/html, body \{([^}]*)\}/);
check(htmlBody && !/(^|;)\s*background\s*:/.test(htmlBody[1]), "style.css: body has no background of its own (it would hide the window gradient)", htmlBody && htmlBody[1].trim());
check(/\nhtml \{ background: var\(--bg-1\); \}/.test(css), "style.css: html carries the canvas colour (--bg-1)");
const gradient = css.match(/body::before \{([\s\S]*?)\n\}/);
check(gradient && /position: fixed; inset: 0; z-index: -1/.test(gradient[1]) && /linear-gradient\(170deg, var\(--bg-0\) 0%, var\(--bg-1\) 55%, var\(--bg-2\) 100%\)/.test(gradient[1]), "style.css: the window gradient paints below the page, --bg-0 at the top edge", gradient && gradient[1].trim());
check(/classList\.add\("ios-app"\)/.test(core) && /navigator\.standalone === true/.test(core) && /display-mode: standalone/.test(core), "1-core.js adds .ios-app only for an iPhone/iPad opened from the home screen");

// Since iOS 27 the system blurs the top of an installed app. Nothing is painted over it; the buttons at the top of a
// screen stand below it, by one value that is 0 everywhere else.
check(light["ios-top-blur"] === "0px", "style.css: --ios-top-blur is 0 by default", light["ios-top-blur"]);
check(/\nhtml\.ios-app \{ --ios-top-blur: \d+px; \}/.test(css), "style.css: an installed iOS app sets --ios-top-blur (one number to tune)");
for (const [what, re] of [
  ["the toolbar", /\n\.topbar \{ padding: calc\(([^;]*)\) max\(16px/],
  ["the drawer", /\n\.drawer \{[^}]*?padding: calc\(([^;]*)\) 0 /],
  ["the viewer's buttons", /\n\.viewer \.vtop \{[^}]*?top: calc\(([^;]*)\);/],
  ["the clip's pill under them", /\n\.viewer \.v-orig \{[^}]*?top: calc\(([^;]*)\);/],
  ["the transfer strip under them", /\.viewer\.with-info \.vstate\.strip \{ top: calc\(([^;]*)\);/],
]) {
  const m = css.match(re);
  check(!!m && m[1].includes("var(--safe-t) + var(--ios-top-blur)"), `style.css: ${what} stands below that room`, m && m[1]);
}
// The drawer and the viewer lock the page the same way on every platform.
check(/\nhtml\.drawer-shown \{ overflow: hidden; \}/.test(css), "style.css: the drawer locks the page through the root's overflow");

console.log(fails ? `${fails} mismatch(es): the top edge would not look right` : "the top edge matches the page in both themes, under the viewer and in the manifest, and an installed iOS app keeps its buttons below the system blur");
process.exit(fails ? 1 : 0);
