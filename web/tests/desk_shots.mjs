// Screenshots of the desktop layout (html.desk, web/js/7-desktop.js) in headless
// Edge with a made-up library, into target/shots-desktop/ (git-ignored):
// the inspector open as a full-height panel flush to the right edge (and its long values), the
// sidebar flush to the left edge, the sidebar and the panel hidden, and one frame
// of a panel in flight (paused at 60 ms). It checks the geometry (no card under
// the panel, the 16 px scrollbar gap beside it, no rounded box: full height, only the
// border facing the gallery, the caption buttons inside the panel's top strip), the toolbar (one toggle for both sidebars, its inset,
// buttons over the gallery only), and that both cards and the pane's padding are
// tweened (the pane's padding is not: the grid is laid out once per toggle and its cards glide); the end states are read after the 240 ms
// transition. The Tauri shell itself opens no window on a machine without a
// display, so the desktop page is driven here with
// `window.__TAURI__` answering the command surface from a small library made in
// this file; the screen code, the stylesheet and the grid are the ones the shell
// embeds.
//   node web/tests/desk_shots.mjs [--port 8977] [--out target/shots-desktop]
// Prints the geometry it checks (a card under the panel fails the run).
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => {
  const i = argv.indexOf("--" + k);
  return i >= 0 ? argv[i + 1] : d;
};
const PORT = +arg("port", 8977);
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const W = 1200, H = 760;

// A library like the shell's demo (src/demo.rs): 24 landscape drawings, three
// folders, eight tags.
const NAMES = ["sunset_ridge_01", "harbor_morning", "night_sky_study", "pastel_hills", "lagoon_concept", "desert_glow",
  "storm_front", "spring_valley", "노을 스케치", "mountain_lineup", "dawn_layers", "violet_dusk",
  "coastline_wide", "forest_edge", "cloud_study_03", "afterglow", "minimal_landscape", "valley_mist",
  "red_canyon", "moonrise", "panorama_02", "sea_breeze", "high_plains", "twilight_town"];
const SIZES = [[1803, 1013], [1714, 1013], [1711, 949], [568, 1010], [574, 1017], [740, 417], [1024, 1284], [1280, 1526], [960, 800], [960, 800], [2560, 1440], [2560, 1440]];
const EXTS = ["jpg", "png", "jpg", "png", "webp", "jpg"];
const TAGS = ["노을", "배경", "레퍼런스", "컬러", "풍경", "하늘", "밤", "산"];
const FOLDERS = [["f-sky", "하늘 노을 새벽 풍경 레퍼런스 모음"], ["f-bg", "배경"], ["f-color", "색"]];
const PALETTE = ["245,214,170", "232,178,140", "160,199,228", "200,217,178", "228,183,168", "217,199,160", "181,199,217", "243,226,196"];

const ITEMS = NAMES.map((name, i) => {
  const [w, h] = SIZES[i % SIZES.length], ext = EXTS[i % EXTS.length];
  const tags = i % 3 === 0 ? [] : [...new Set([TAGS[(i * 3) % TAGS.length], TAGS[(i * 5 + 1) % TAGS.length]])];
  const folders = i % 6 < 3 ? ["f-sky"] : i % 6 === 3 ? ["f-bg"] : i % 6 === 4 ? ["f-color", "f-sky"] : [];
  return {
    id: "demo" + String(i).padStart(2, "0"), name, ext, mime: ext === "png" ? "image/png" : ext === "webp" ? "image/webp" : "image/jpeg",
    size: Math.round((w * h * 3) / (6 + (i % 5))), width: w, height: h, tags, folders, annotation: "", url: i % 4 === 0 ? "https://example.com/gallery/collections/landscape-drawings?from=2026-11-30&sort=newest&page=2&ref=inspector" : "",
    star: [0, 0, 5, 0, 4, 0, 3][i % 7], palette: [], added: 1763000000000 + i * 604800000, modified: 1763000000000 + i * 604800000,
    deleted: false, has_thumb: true, members: [], file: true,
  };
});
const COUNTS = {
  all: ITEMS.length,
  uncat: ITEMS.filter((x) => !x.folders.length).length,
  untagged: ITEMS.filter((x) => !x.tags.length).length,
  trash: 0,
  tags: [...new Set(ITEMS.flatMap((x) => x.tags))].map((tg) => [tg, ITEMS.filter((x) => x.tags.includes(tg)).length]),
  exts: [...new Set(ITEMS.map((x) => x.ext))].map((e) => [e, ITEMS.filter((x) => x.ext === e).length]),
  folders: Object.fromEntries(FOLDERS.map(([id]) => [id, ITEMS.filter((x) => x.folders.includes(id)).length])),
};

/** A preview: a sky gradient, two ridges, a sun — a data URL (the CSP allows it). */
const THUMB = `(it) => {
  const palette = ${JSON.stringify(PALETTE)};
  const i = +it.id.slice(4), c = palette[i % palette.length], w = 320, H = 240;
  const y = H * 0.62;
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="' + w + '" height="' + H + '"><defs><linearGradient id="g" x1="0" y1="0" x2=".3" y2="1">' +
    '<stop offset="0" stop-color="rgb(' + c + ')"/><stop offset="1" stop-color="rgb(' + c.split(",").map((v) => Math.round(v * 0.45)).join(",") + ')"/></linearGradient></defs>' +
    '<rect width="' + w + '" height="' + H + '" fill="url(#g)"/>' +
    '<circle cx="' + w * (0.72 - (i % 3) * 0.2) + '" cy="' + H * 0.24 + '" r="' + H * 0.08 + '" fill="rgba(255,246,224,.75)"/>' +
    '<path d="M0 ' + y + ' L' + w * 0.3 + ' ' + (y - H * 0.2) + ' L' + w * 0.55 + ' ' + y + ' L' + w * 0.75 + ' ' + (y - H * 0.13) + ' L' + w + ' ' + y + ' L' + w + ' ' + H + ' L0 ' + H + ' Z" fill="rgba(30,26,24,.42)"/>' +
    '<path d="M0 ' + (y + H * 0.14) + ' L' + w * 0.2 + ' ' + (y - H * 0.02) + ' L' + w * 0.45 + ' ' + (y + H * 0.16) + ' L' + w * 0.8 + ' ' + (y + H * 0.03) + ' L' + w + ' ' + (y + H * 0.18) + ' L' + w + ' ' + H + ' L0 ' + H + ' Z" fill="rgba(20,18,17,.55)"/></svg>';
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}`;

// The command surface (docs/DESKTOP_IPC.md §11): one envelope in, one answer out.
const TRANSPORT = `
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false }; // shell()
      const env = JSON.parse(new TextDecoder().decode(payload));
      const items = ${JSON.stringify(ITEMS)};
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return ${JSON.stringify(FOLDERS.map(([id, name]) => ({ id, name, parent: null, color: id === "f-color" ? "#3f6f86" : "", locked: false, open: false })))};
          case "counts": return ${JSON.stringify(COUNTS)};
          case "info": return { device: "DESKTOP-8F3K", dir: "C:\\\\Users\\\\halla\\\\Pictures\\\\Gleanash\\\\그림 스크랩북\\\\내 스크랩북 (2026)", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false,
            transfers: [], peers: [{ device: "dev-mac", name: "MacBook Air", kind: "mac", role: "cache", sync: "in_sync", direct: false }] };
          case "settings": return { lang: "ko", relay: "wss://relay.example.workers.dev", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [{ id: "dev-this", name: "DESKTOP-8F3K", kind: "desktop", role: "archive", this: true, member: "m1", connected: true, direct: false, sync: "in_sync" },
            { id: "dev-mac", name: "MacBook Air", kind: "mac", role: "cache", member: "m1", connected: true, direct: false, sync: "in_sync" }];
          case "members": return [{ id: "m1", name: "내 PC" }];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "item": return { id: env.id, original_here: true, local_only: false };
          case "list": return { rev: 1, total: items.length, offset: 0, items };
          case "recently_deleted": return [];
          case "missing_originals": return [];
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    },
  },
  event: { listen: async () => () => {} },
};
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-shots-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) {
  console.error(built.stderr || built.stdout);
  process.exit(1);
}
const srv = await serveDist(DIST, PORT);
let br = null, failed = 0;
try {
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= 12`, 30000))) {
    throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  }
  // Previews: drawings instead of gl.localhost.
  await t.js(`DS.thumb = ${THUMB}; HMUI.refresh(); true`);
  await wait(600);
  const first = await t.js(`document.querySelector(".card").dataset.id`);
  await t.js(`(() => { const el = document.querySelector('.card[data-id="${first}"]'), r = el.getBoundingClientRect();
    el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 1, button: 0, buttons: 1, clientX: r.left + 30, clientY: r.top + 30 }));
    el.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 1, button: 0, buttons: 0, clientX: r.left + 30, clientY: r.top + 30 }));
    if (!document.documentElement.classList.contains("insp-on")) HMUI.toggleInspector(); // open on the first start
    document.querySelector("#main").scrollTop = 0; return true; })()`);
  if (!(await t.until(`(() => { const p = document.querySelector("#d-insp-panel"); return !!p && getComputedStyle(p).visibility === "visible" && !!document.querySelector("#i-name"); })()`, 10000))) throw new Error("the inspector did not open");
  await t.js(`new Promise((r) => setTimeout(r, 350))`); // the panel slides in: measure after its 240 ms

  const geo = () => t.js(`(() => {
    const pane = document.querySelector("#main"), pr = pane.getBoundingClientRect(), ir = document.querySelector("#d-insp-panel").getBoundingClientRect();
    const sideEl = document.querySelector("#d-side"), side = sideEl.getBoundingClientRect(), grid = document.querySelector("#grid").getBoundingClientRect();
    const cards = [...document.querySelectorAll(".card")].map((c) => c.getBoundingClientRect());
    const sc = getComputedStyle(sideEl), ic = getComputedStyle(document.querySelector("#d-insp-panel"));
    const cap = document.querySelector("#d-caption").getBoundingClientRect(), first = document.querySelector("#d-insp-panel .d-insp-in").firstElementChild.getBoundingClientRect();
    const bw = (c) => [c.borderTopWidth, c.borderRightWidth, c.borderBottomWidth, c.borderLeftWidth];
    return { paneRight: pr.right, inspector: [ir.left, ir.right, ir.width], side: [side.left, side.right, side.width],
      rightMostCard: Math.max(...cards.map((r) => r.right)), gapLeft: grid.left - side.right, gapRight: ir.left - Math.max(...cards.map((r) => r.right)),
      sideRadius: [sc.borderTopLeftRadius, sc.borderTopRightRadius, sc.borderBottomLeftRadius, sc.borderBottomRightRadius],
      inspRadius: [ic.borderTopLeftRadius, ic.borderTopRightRadius, ic.borderBottomLeftRadius, ic.borderBottomRightRadius],
      sideBox: [side.top, side.bottom], inspBox: [ir.top, ir.bottom], sideBorder: bw(sc), inspBorder: bw(ic), shadows: [sc.boxShadow, ic.boxShadow],
      capBox: [cap.left, cap.top, cap.right, cap.bottom], inspFirstTop: first.top,
      pads: [getComputedStyle(pane).paddingLeft, getComputedStyle(pane).paddingRight] };
  })()`);
  const open = await geo();
  const ok = open.rightMostCard <= open.inspector[0] - 1 && Math.abs(open.inspector[1] - open.paneRight) <= 0.5
    && Math.abs(open.gapLeft - 8) <= 1.5 && Math.abs(open.gapRight - 16) <= 1.5;
  failed += ok ? 0 : 1;
  console.log(`${ok ? "ok  " : "FAIL"} inspector open: flush to the right edge, 16 px for the scrollbar`, JSON.stringify(open));

  const meters = await t.js(`(async () => {
    const panes = ["#main", ".d-scroll", "#d-insp-panel"].map((s) => document.querySelector(s));
    const thumbs = () => panes.map((p) => p.querySelector(":scope > .scroll-meter > span"));
    const idle = () => thumbs().every((s) => !s || +getComputedStyle(s).opacity === 0);
    const initial = idle();
    const fillers = panes.map((p) => {
      const e = p.appendChild(document.createElement("div"));
      e.style.height = "1500px";
      p.scrollTop = p.scrollHeight;
      return e;
    });
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const visible = thumbs().map((s, i) => {
      if (!s) return null;
      const thumb = s.getBoundingClientRect(), pane = panes[i].getBoundingClientRect();
      const rightEdge = i === 0 ? panes[2].getBoundingClientRect().left : pane.right;
      const bottom = pane.top + panes[i].clientTop + panes[i].clientHeight;
      return { width: thumb.width, right: rightEdge - thumb.right, bottom: bottom - thumb.bottom, opacity: +getComputedStyle(s).opacity };
    });
    await new Promise((r) => setTimeout(r, 240));
    const holds = thumbs().every((s) => s && +getComputedStyle(s).opacity === 1);
    await new Promise((r) => setTimeout(r, 700));
    const hidden = idle();
    fillers.forEach((e) => e.remove());
    panes.forEach((p) => { p.scrollTop = 0; });
    return { initial, visible, holds, hidden };
  })()`);
  const metersOk = meters.initial && meters.holds && meters.hidden && meters.visible.every((s) =>
    s && s.width === 4 && Math.abs(s.right - 6) <= 1 && Math.abs(s.bottom - 6) <= 1 && s.opacity === 1);
  failed += metersOk ? 0 : 1;
  console.log(`${metersOk ? "ok  " : "FAIL"} all three scroll thumbs: separate positions, inset, and automatic fade`, JSON.stringify(meters));

  // The shape: no rounded box. Both panels are flush to the window's edge and run its full height;
  // only the border that faces the gallery shows (right of the sidebar, left of the inspector), with
  // no corner radius and no shadow. The caption buttons then lie inside the inspector, below the
  // window's top edge nothing of a panel's border passes, and its content starts under them.
  const shape = open.side[0] === 0 && Math.abs(open.side[2] - 236) <= 0.5
    && open.sideRadius.every((r) => r === "0px") && open.inspRadius.every((r) => r === "0px")
    && open.sideBox[0] === 0 && open.sideBox[1] === H && open.inspBox[0] === 0 && open.inspBox[1] === H
    && open.sideBorder.join() === "0px,1px,0px,0px" && open.inspBorder.join() === "0px,0px,0px,1px"
    && open.shadows.every((x) => x === "none")
    && open.capBox[0] >= open.inspector[0] + 1 && open.capBox[1] === 0 && Math.abs(open.capBox[2] - W) <= 0.5
    && open.inspFirstTop >= open.capBox[3];
  failed += shape ? 0 : 1;
  console.log(`${shape ? "ok  " : "FAIL"} shape: both panels full height, flush, square, only the inner border; the caption buttons sit inside the inspector's top strip`, JSON.stringify({ side: open.side, sideBox: open.sideBox, inspBox: open.inspBox, sideBorder: open.sideBorder, inspBorder: open.inspBorder, shadows: open.shadows, capBox: open.capBox, inspFirstTop: open.inspFirstTop, sideRadius: open.sideRadius, inspRadius: open.inspRadius }));

  const shot = async (name) => {
    await wait(500);
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: W, height: H, scale: 1 } });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };
  await shot("inspector-column-after");

  // ---------------------------------------------------------------- long values
  // The address and the folder path are read in full (they wrap); each has a
  // copy button on the desktop (the phone copies by selecting).
  const BOX = `(e) => { const s = getComputedStyle(e), lh = parseFloat(s.lineHeight) || 18; const pad = parseFloat(s.paddingTop) + parseFloat(s.paddingBottom); return { lines: +(((e.getBoundingClientRect().height - pad) / lh).toFixed(1)), fits: e.scrollWidth <= e.clientWidth + 1, ws: s.whiteSpace, wb: s.wordBreak, ta: s.textAlign, fs: s.fieldSizing }; }`;
  const wrapped = await t.js(`(() => { const box = ${BOX}; return { url: box(document.querySelector("#i-url")), path: box(document.querySelector("#i-folders")), urlCopy: !!document.querySelector("#i-copyurl") }; })()`);
  const urlOk = wrapped.url.fits && wrapped.url.lines > 1.5 && wrapped.url.ta === "left";
  const pathOk = wrapped.path.fits && wrapped.path.lines > 1.5 && wrapped.path.wb === "keep-all" && wrapped.path.ta === "left";
  const btnsOk = wrapped.urlCopy;
  failed += urlOk && pathOk && btnsOk ? 0 : 1;
  console.log(`${urlOk && pathOk && btnsOk ? "ok  " : "FAIL"} long address and folder path wrap in full, left-aligned; words whole; the address has a copy button`, JSON.stringify(wrapped));

  // The label sits on the value's first line (not halfway down a tall row), and
  // a one-line value keeps the height of the rows around it.
  const labelled = await t.js(`(() => {
    const path = document.querySelector("#i-folders"), row = path.closest(".row");
    const gap = row.querySelector("span").getBoundingClientRect().top - path.getBoundingClientRect().top;
    const orig = document.querySelector("#i-orig").closest(".row"), origLabel = orig.querySelector("span");
    const origH = orig.getBoundingClientRect().height;
    const text = path.textContent; path.textContent = "하늘";
    const one = row.getBoundingClientRect().height;
    const top = row.querySelector("span").getBoundingClientRect().top - row.getBoundingClientRect().top;
    const topOrig = origLabel.getBoundingClientRect().top - orig.getBoundingClientRect().top;
    path.textContent = text;
    return { gap: +gap.toFixed(1), one: +one.toFixed(1), orig: +origH.toFixed(1), top: +top.toFixed(1), topOrig: +topOrig.toFixed(1) };
  })()`);
  const labelledOk = Math.abs(labelled.gap) <= 1.5 && Math.abs(labelled.one - labelled.orig) <= 1.5 && Math.abs(labelled.top - labelled.topOrig) <= 1.5;
  failed += labelledOk ? 0 : 1;
  console.log(`${labelledOk ? "ok  " : "FAIL"} the row's label is on the value's first line; a one-line value keeps the row height and the label's place`, JSON.stringify(labelled));
  await shot("inspector-long-values");

  // A one-line address: the copy button sits on the box's first line (not above it).
  await t.js(`(() => { document.querySelector("#i-url").value = "https://example.com/gallery"; return true; })()`);
  const align = await t.js(`(() => {
    const ta = document.querySelector("#i-url"), b = document.querySelector("#i-copyurl");
    const t = ta.getBoundingClientRect(), r = b.getBoundingClientRect(), s = getComputedStyle(ta);
    const lh = parseFloat(s.lineHeight) || 18, pt = parseFloat(s.paddingTop) || 0;
    return { icon: +(r.top + r.height / 2).toFixed(1), line: +(t.top + pt + lh / 2).toFixed(1), inside: r.top >= t.top - 0.5 && r.bottom <= t.bottom + 0.5 && r.right <= t.right + 0.5 };
  })()`);
  const alignOk = Math.abs(align.icon - align.line) <= 2 && align.inside;
  failed += alignOk ? 0 : 1;
  console.log(`${alignOk ? "ok  " : "FAIL"} the address's copy button is on the box's first line, inside it`, JSON.stringify(align));
  await shot("inspector-short-url");
  await t.js(`(() => { document.querySelector("#i-url").value = ${JSON.stringify(ITEMS[0].url)}; return true; })()`);

  // The copy button puts the address on the clipboard and says so.
  await t.js(`(() => { window.__copied = ""; if (!navigator.clipboard) Object.defineProperty(navigator, "clipboard", { value: {}, configurable: true }); navigator.clipboard.writeText = (v) => { window.__copied = v; return Promise.resolve(); }; return true; })()`);
  await t.js(`document.querySelector("#i-copyurl").click(); true`);
  const cp = await t.js(`(() => ({ text: window.__copied, done: document.querySelector("#i-copyurl").classList.contains("done"), toast: (document.querySelector("#toast") || {}).textContent || "" }))()`);
  const copyOk = cp.text === ITEMS[0].url && cp.done && cp.toast.includes("복사했습니다");
  failed += copyOk ? 0 : 1;
  console.log(`${copyOk ? "ok  " : "FAIL"} the address's copy button: clipboard, a check mark and the toast`, JSON.stringify(cp));
  await shot("inspector-url-copied");

  // Nothing selected: the library folder's path in this view.
  await t.js(`(() => { S.sel.clear(); S.focus = null; S.anchor = null; updateSel();
    if (document.activeElement && document.activeElement.blur) document.activeElement.blur(); return true; })()`);
  const vp = await t.js(`(() => { const box = ${BOX}; const e = document.querySelector("#v-dir"), b = document.querySelector("#v-copy-dir"); if (!e) return null; const gap = e.closest(".row").querySelector("span").getBoundingClientRect().top - e.getBoundingClientRect().top; return { path: box(e), copy: !!b, gap: +gap.toFixed(1) }; })()`);
  const viewOk = !!vp && vp.path.fits && vp.path.lines > 1.5 && vp.path.wb === "keep-all" && vp.path.ta === "left" && vp.copy && Math.abs(vp.gap) <= 1.5;
  failed += viewOk ? 0 : 1;
  console.log(`${viewOk ? "ok  " : "FAIL"} the library folder path wraps in full (left-aligned, words whole), with a copy button`, JSON.stringify(vp));
  await shot("view-path-wrap");

  // The two panels start at the window's top edge, and the toolbar lies over the gallery only: its right edge
  // (and the last button) stops clear of the inspector. With the panel open the caption buttons sit
  // above the panel instead, so nothing else has to be kept clear.
  const barGeo = await t.js(`(() => {
    const b = document.querySelector("#d-toolbar").getBoundingClientRect(), i = document.querySelector("#d-insp-panel").getBoundingClientRect();
    const s = document.querySelector("#d-side").getBoundingClientRect(), last = document.querySelector("#d-sort").getBoundingClientRect();
    return { bar: [b.left, b.right], sideTop: s.top, inspTop: i.top, inspLeft: i.left, lastRight: last.right };
  })()`);
  const barOk = barGeo.sideTop === 0 && barGeo.inspTop === 0
    && barGeo.bar[1] <= barGeo.inspLeft - 15.5 && barGeo.lastRight <= barGeo.inspLeft - 15.5;
  failed += barOk ? 0 : 1;
  console.log(`${barOk ? "ok  " : "FAIL"} both panels start at the window's top edge; the toolbar and its last button stop left of the panel`, JSON.stringify(barGeo));

  // The layout before this change, for the eye: both panels were rounded boxes 8 px from the top
  // and the caption buttons straddled the inspector's top border. The old look is put back with an
  // injected style, captured, then removed. The toast
  // and the focused card of the checks above are cleared so the frame shows only the layout.
  await t.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show");
    document.querySelectorAll(".card.focus").forEach((c) => c.classList.remove("focus")); return true; })()`);
  await t.js(`(() => { const st = document.createElement("style"); st.id = "__layout-before";
    st.textContent = ".d-side{top:8px!important;bottom:8px!important;border-width:1px 1px 1px 0!important;border-radius:0 18px 18px 0!important;box-shadow:var(--shadow)!important;padding-top:12px!important;padding-bottom:10px!important}"
      + ".d-insp{top:8px!important;bottom:12px!important;border-width:1px 0 1px 1px!important;border-radius:18px 0 0 18px!important;box-shadow:var(--shadow)!important}"
      + ".d-insp>.d-insp-in{padding-top:12px!important;padding-bottom:12px!important}";
    document.head.appendChild(st); return true; })()`);
  await shot("panels-edge-before");
  await t.js(`document.querySelector("#__layout-before").remove(); true`);
  await shot("panels-edge-after");

  // The toolbar: the first button is as far from the sidebar as from the window's top.
  const inset = await t.js(`(() => { const b = document.querySelector("#d-sidebtn").getBoundingClientRect(), s = document.querySelector("#d-side").getBoundingClientRect(); return { left: b.left - s.right, top: b.top }; })()`);
  const okInset = Math.abs(inset.left - inset.top) <= 1;
  failed += okInset ? 0 : 1;
  console.log(`${okInset ? "ok  " : "FAIL"} the sidebar toggle's left inset equals its top`, JSON.stringify(inset));
  // The tween: each card is moved by a 240 ms transform transition and the toolbar's left and right
  // follow it (the same curve). The pane's padding is NOT tweened: a width tween re-lays the masonry
  // out on every frame, and the pictures shuffle between the slots; the grid takes its new
  // width at once and the cards glide (checked below). The end states are checked after the
  // transition, and the transition itself must be declared (a regression to display:none fails).
  const tween = await t.js(`(() => { const g = (el) => { const c = getComputedStyle(el); return [c.transitionProperty, c.transitionDuration]; };
    return { side: g(document.querySelector("#d-side")), insp: g(document.querySelector("#d-insp-panel")), pane: g(document.querySelector("#main")), bar: g(document.querySelector("#d-toolbar")) }; })()`);
  const tw = (x) => x[0].includes("transform") && x[1].includes("0.24s");
  const panew = !tween.pane[0].includes("padding") && tween.bar[0].includes("left") && tween.bar[1].includes("0.24s");
  const okTween = tw(tween.side) && tw(tween.insp) && panew;
  failed += okTween ? 0 : 1;
  console.log(`${okTween ? "ok  " : "FAIL"} tween: 240 ms transform on both cards, the toolbar's left on the same clock, no padding tween on the pane`, JSON.stringify(tween));

  // One toggle for both sidebars: closing slides both cards out (and out of the tab order) while
  // the grid takes its new width at once.
  const gridW = await t.js(`document.querySelector("#grid").clientWidth`);
  // No flicker. A card is given its place in the masonry once per toggle (its inline
  // left/top/width change at most once); the cards glide by transition, they are not re-laid out on
  // every frame (which moved each picture to another column and back as the width tweened). Every
  // card keeps its screen place at the first frame (no jump), and the pictures stay in their cards.
  const flick = await t.js(`(async () => {
    const pane = document.querySelector("#main");
    const snap = () => { const m = {}; for (const c of document.querySelectorAll(".card")) { if (c.style.display === "none") continue; const r = c.getBoundingClientRect(); m[c.dataset.id] = { x: r.left, y: r.top + pane.scrollTop, css: c.style.cssText, src: c.querySelector("img")?.src || "" }; } return m; };
    const before = snap(), seen = {}, rows = [];
    document.querySelector("#d-sidebtn").click();
    for (let i = 0; i < 24; i++) {
      await new Promise((r) => requestAnimationFrame(r));
      const m = snap(); rows.push(m);
      for (const id in m) { const a = seen[id] || (seen[id] = { css: new Set(), src: new Set() }); a.css.add(m[id].css); a.src.add(m[id].src); }
      await new Promise((r) => setTimeout(r, 8));
    }
    let jump = 0, maxLayouts = 0, srcChanges = 0;
    for (const id in before) if (rows[0][id]) jump = Math.max(jump, Math.abs(rows[0][id].x - before[id].x), Math.abs(rows[0][id].y - before[id].y));
    for (const id in seen) if (before[id]) { maxLayouts = Math.max(maxLayouts, seen[id].css.size); srcChanges += seen[id].src.size - 1; }
    return { jump, maxLayouts, srcChanges, cards: Object.keys(before).length };
  })()`);
  const okFlick = flick.jump <= 2 && flick.maxLayouts <= 2 && flick.srcChanges === 0;
  failed += okFlick ? 0 : 1;
  console.log(`${okFlick ? "ok  " : "FAIL"} toggle: no flicker (the first frame keeps the cards' places, each card is laid out once, no picture swaps)`, JSON.stringify(flick));
  await t.js(`document.querySelector("#d-sidebtn").click()`);
  await t.js(`new Promise((r) => setTimeout(r, 400))`);
  // The toolbar's right group rides the panel's slide (not a one-step jump): sampled 60 ms into
  // the 240 ms transition it must sit between the two ends.
  const midBar = await t.js(`(async () => {
    document.querySelector("#d-sidebtn").click();
    await new Promise((r) => setTimeout(r, 60));
    const last = document.querySelector("#d-sort").getBoundingClientRect();
    const bar = document.querySelector("#d-toolbar").getBoundingClientRect();
    return { lastRight: last.right, barRight: bar.right, pad: parseFloat(getComputedStyle(document.querySelector("#d-toolbar")).paddingRight) };
  })()`);
  const midOk = midBar.lastRight > 910 && midBar.lastRight < 1040 && midBar.barRight > 0.5 && midBar.barRight < W - 0.5;
  failed += midOk ? 0 : 1;
  console.log(`${midOk ? "ok  " : "FAIL"} the toolbar's right group moves with the panel (sampled at 60 ms), not in one step`, JSON.stringify(midBar));
  await t.js(`new Promise((r) => setTimeout(r, 400))`);
  const closed = await t.js(`(() => { const s = document.querySelector("#d-side"), sr = s.getBoundingClientRect(), p = document.querySelector("#d-insp-panel"), pr = p.getBoundingClientRect(), c = getComputedStyle(document.querySelector("#main"));
    const bar = document.querySelector("#d-toolbar").getBoundingClientRect(), last = document.querySelector("#d-sort").getBoundingClientRect();
    return { sideRight: sr.right, sideVis: getComputedStyle(s).visibility, inspLeft: pr.left, inspVis: getComputedStyle(p).visibility,
      padLeft: parseFloat(c.paddingLeft), padRight: parseFloat(c.paddingRight), grid: document.querySelector("#grid").clientWidth,
      barRight: bar.right, lastRight: last.right }; })()`);
  // With both cards hidden the toolbar reaches the window and keeps the pre-column 154 px inset.
  const okClosed = closed.sideRight <= 0.5 && closed.sideVis === "hidden" && closed.inspVis === "hidden" && closed.inspLeft >= W - 0.5
    && Math.abs(closed.padLeft - 16) <= 0.5 && Math.abs(closed.padRight - 16) <= 0.5 && closed.grid > gridW + 150
    && Math.abs(closed.barRight - W) <= 0.5 && Math.abs(closed.lastRight - (W - 154)) <= 0.5;
  failed += okClosed ? 0 : 1;
  console.log(`${okClosed ? "ok  " : "FAIL"} one toggle hides both sidebars: off the edges, out of the tab order, the grid and the old toolbar take their place`, JSON.stringify(closed));
  await shot("sidebar-hidden");
  await t.js(`document.querySelector("#d-sidebtn").click()`);
  await t.js(`new Promise((r) => setTimeout(r, 400))`);
  const shown = await t.js(`(() => { const s = document.querySelector("#d-side"), sr = s.getBoundingClientRect(), p = document.querySelector("#d-insp-panel"), pr = p.getBoundingClientRect(), grid = document.querySelector("#grid").getBoundingClientRect(), c = getComputedStyle(document.querySelector("#main"));
    return { sideLeft: sr.left, sideRight: sr.right, sideVis: getComputedStyle(s).visibility, inspRight: pr.right, inspVis: getComputedStyle(p).visibility,
      gap: grid.left - sr.right, padLeft: parseFloat(c.paddingLeft), padRight: parseFloat(c.paddingRight) }; })()`);
  const okShown = shown.sideLeft === 0 && Math.abs(shown.sideRight - 236) <= 0.5 && shown.sideVis === "visible" && Math.abs(shown.gap - 8) <= 0.5
    && Math.abs(shown.padLeft - 244) <= 0.5 && shown.inspVis === "visible" && Math.abs(shown.inspRight - W) <= 0.5 && Math.abs(shown.padRight - 300) <= 0.5;
  failed += okShown ? 0 : 1;
  console.log(`${okShown ? "ok  " : "FAIL"} one toggle shows both: flush left and right, with the gallery's 8 and 16 px gaps`, JSON.stringify(shown));
  await shot("sidebar-flush");

  // The panel alone (Ctrl+I): it slides off the right edge and the board takes the width back.
  await t.js(`HMUI.toggleInspector()`);
  await t.js(`new Promise((r) => setTimeout(r, 400))`);
  const iclosed = await t.js(`(() => { const p = document.querySelector("#d-insp-panel"), r = p.getBoundingClientRect(), c = getComputedStyle(document.querySelector("#main"));
    return { left: r.left, right: r.right, vis: getComputedStyle(p).visibility, pad: parseFloat(c.paddingRight) }; })()`);
  const okI = iclosed.left >= W - 0.5 && iclosed.vis === "hidden" && Math.abs(iclosed.pad - 16) <= 0.5;
  failed += okI ? 0 : 1;
  console.log(`${okI ? "ok  " : "FAIL"} inspector closed alone: off the right edge, out of the tab order, the board takes the width back`, JSON.stringify(iclosed));

  // A card in flight, for the eye: the blur must travel with it (backdrop-filter on a composited
  // transform is the one place WebView2 and Chromium have misbehaved). The transition is paused at
  // 60 ms so the picture is reproducible; not a check.
  await t.js(`(() => { document.querySelector("#d-sidebtn").click();
    return new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => {
      window.__frozen = document.getAnimations().filter((x) => x instanceof CSSTransition);
      for (const x of window.__frozen) { x.pause(); x.currentTime = 60; }
      r(window.__frozen.length);
    }))); })()`);
  const flying = await t.js(`(() => { const s = document.querySelector("#d-side"), r = s.getBoundingClientRect();
    return { left: r.left, right: r.right, pad: parseFloat(getComputedStyle(document.querySelector("#main")).paddingLeft), grid: document.querySelector("#grid").getBoundingClientRect().left }; })()`);
  const mid = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: W, height: H, scale: 1 } });
  fs.mkdirSync(OUT, { recursive: true });
  fs.writeFileSync(path.join(OUT, "sidebar-sliding.png"), Buffer.from(mid.result.data, "base64"));
  console.log(`  sidebar-sliding.png (frozen at 60 ms: the card at [${flying.left.toFixed(1)}, ${flying.right.toFixed(1)}], the pane's padding ${flying.pad.toFixed(1)}, the grid at ${flying.grid.toFixed(1)})`);
  await t.js(`(() => { for (const x of window.__frozen || []) x.play(); return true; })()`);
  await t.js(`new Promise((r) => setTimeout(r, 400))`);

  // Desktop settings use the same square controls as other dialogs, with a shared right inset.
  await t.js(`openDeskSettings()`);
  await wait(250);
  const checks = await t.js(`Array.from(document.querySelectorAll("#settings input[type=checkbox]"), (input) => {
    const box = input.getBoundingClientRect(), row = input.closest("label").getBoundingClientRect();
    return { width: box.width, height: box.height, inset: row.right - box.right, offsetY: (box.top + box.bottom - row.top - row.bottom) / 2 };
  })`);
  const checksOk = checks.length === 4 && checks.every((c) => c.width === 20 && c.height === 20 && c.inset === 14 && Math.abs(c.offsetY) <= 0.5);
  failed += checksOk ? 0 : 1;
  console.log(`${checksOk ? "ok  " : "FAIL"} settings checkboxes: 20 px square, centered and aligned at the right`, JSON.stringify(checks));
  await shot("settings-controls");
  await t.js(`closeTop()`);

  // The invitation uses the QR component's size, with room to shrink in a narrow window.
  await t.js(`(() => {
    DS.pairOffer = async ({ onCode }) => {
      onCode({ code: "ABCD-EFGH-JKLM", link: "https://example.com/#j=ABCDEFGHJKLM" });
      return { cancel() {} };
    };
    return openAddDevice();
  })()`);
  await wait(250);
  const qrSize = () => t.js(`(() => {
    const qr = document.querySelector("#pair-qr svg").getBoundingClientRect();
    const card = document.querySelector("#pair-box").getBoundingClientRect();
    return { width: qr.width, height: qr.height, fits: qr.left >= card.left && qr.right <= card.right };
  })()`);
  const qr = await qrSize();
  await shot("invite-qr");
  await t.s("Emulation.setDeviceMetricsOverride", { width: 300, height: H, deviceScaleFactor: 1, mobile: false });
  const narrowQr = await qrSize();
  const qrOk = qr.width === 200 && qr.height === 200 && qr.fits
    && narrowQr.width > 100 && narrowQr.width < 200 && narrowQr.width === narrowQr.height && narrowQr.fits;
  failed += qrOk ? 0 : 1;
  console.log(`${qrOk ? "ok  " : "FAIL"} invite QR: 200 px square and fits a narrow window`, JSON.stringify({ qr, narrowQr }));
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.js(`closeTop()`);

  // The device dialog: the state of each device, no role to choose.
  await t.js(`openDevices()`);
  await wait(400);
  const devs = await t.js(`({ rows: Array.from(document.querySelectorAll("#dev-tab-list .dev-row"), (r) => r.textContent),
    noRoleUi: !document.querySelector(".role-pick, .role-opt, [data-role], #dev-role"), all: t("원본 전체 보관"), on: t("필요할 때 받기"),
    note: (document.querySelector("#dev-this-note") || {}).textContent === t("이 기기는 스크랩북의 모든 원본을 보관합니다.") })`);
  const devsOk = devs.noRoleUi && devs.note && devs.rows.length >= 1 && devs.rows[0].includes(devs.all) && !devs.rows[0].includes(devs.on);
  failed += devsOk ? 0 : 1;
  console.log(`${devsOk ? "ok  " : "FAIL"} device dialog: this desktop's line says it keeps every original, its sentence, no role cards`, JSON.stringify(devs));
  await shot("devices-dialog");
  await t.js(`closeTop()`);

  // Stacked dialogs: settings 560 → devices 512 → add device 440 → a confirmation 380, each
  // at least 48px narrower than the one below; the scrim of the first layer is 22%, of the later ones 16%.
  await t.js(`(() => {
    DS.pairOffer = async ({ onCode }) => { onCode({ code: "ABCD-EFGH-JKLM", link: "https://example.com/#j=ABCDEFGHJKLM" }); return { cancel() {} }; };
    openDeskSettings();
  })()`);
  const stackLook = () => t.js(`layers.map((l) => ({ w: l.el.offsetWidth, a: +getComputedStyle(l.scrim).backgroundColor.match(/[\\d.]+/g)[3] }))`);
  const stackSteps = [["stack-d1", ""], ["stack-d2", `openDevices()`], ["stack-d3", `openAddDevice()`], ["stack-d4", `askConfirm({ title: "Remove this?", body: "A confirmation is the narrowest step." })`]];
  const widths = [], alphas = [];
  for (const [name, open] of stackSteps) {
    if (open) await t.js(`${open}; 0`);
    await wait(400);
    const lk = await stackLook();
    widths.push(lk[lk.length - 1].w); alphas.push(lk[lk.length - 1].a);
    await shot(name);
  }
  const stackOk = widths.join() === "560,512,440,380" && alphas.join() === "0.22,0.16,0.16,0.16";
  failed += stackOk ? 0 : 1;
  console.log(`${stackOk ? "ok  " : "FAIL"} stacked dialogs: widths 560 / 512 / 440 / 380, scrim 22 / 16 / 16 / 16 %`, JSON.stringify({ widths, alphas }));
  await t.js(`closeAll()`);
  await wait(300);

  // The compact toolbar: in a narrow window with the sidebar open the title and the inline search
  // box no longer fit, so the title goes, search is a round button that opens a bar over the whole
  // top, and add floats at the gallery's bottom right (left of the inspector). With the sidebar
  // closed the toolbar takes the window and the wide layout stays, even in the same narrow window.
  await t.s("Emulation.setDeviceMetricsOverride", { width: 760, height: H, deviceScaleFactor: 1, mobile: false });
  await t.js(`(() => { if (!document.documentElement.classList.contains("side-off")) HMUI.toggleSidebar();
    if (document.documentElement.classList.contains("insp-on")) HMUI.toggleInspector(); return true; })()`);
  await wait(400);
  const wide = await t.js(`(() => {
    const css = (s) => getComputedStyle(document.querySelector(s));
    const add = document.querySelector("#d-add").getBoundingClientRect(), bar = document.querySelector("#d-toolbar").getBoundingClientRect();
    return { on: document.documentElement.classList.contains("d-compact"), title: css("#d-title").display, search: css(".d-search").display,
      btn: css("#d-searchbtn").display, addPos: css("#d-add").position, addRight: add.right, barRight: bar.right };
  })()`);
  const wideOk = !wide.on && wide.title !== "none" && wide.search !== "none" && wide.btn === "none"
    && wide.addPos === "static" && wide.addRight <= wide.barRight;
  failed += wideOk ? 0 : 1;
  console.log(`${wideOk ? "ok  " : "FAIL"} sidebar closed in a narrow window: the wide toolbar stays (title, search box, add in the bar)`, JSON.stringify(wide));
  const shot760 = async (name) => {
    await wait(400);
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: 760, height: H, scale: 1 } });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };
  await shot760("narrow-sidebar-closed");
  await t.js(`(() => { if (document.documentElement.classList.contains("side-off")) HMUI.toggleSidebar(); return true; })()`);
  await t.js(`(() => { if (!document.documentElement.classList.contains("insp-on")) HMUI.toggleInspector(); return true; })()`);
  await wait(400);
  const compact = await t.js(`(() => {
    const css = (s) => getComputedStyle(document.querySelector(s));
    const add = document.querySelector("#d-add").getBoundingClientRect(), insp = document.querySelector("#d-insp-panel").getBoundingClientRect();
    const acc = css("#d-add"), srch = css("#d-searchbtn");
    return { on: document.documentElement.classList.contains("d-compact"), title: css("#d-title").display, search: css(".d-search").display,
      btn: css("#d-searchbtn").display, add: [add.right, add.bottom], inspLeft: insp.left,
      addBg: acc.backgroundColor, addFg: acc.color, btnBg: srch.backgroundColor, btnFg: srch.color };
  })()`);
  const compactOk = compact.on && compact.title === "none" && compact.search === "none" && compact.btn === "grid"
    && compact.add[0] <= compact.inspLeft - 15 && Math.abs(compact.add[1] - (H - 16)) <= 0.5
    && compact.addBg === compact.btnBg && compact.addFg === compact.btnFg;
  failed += compactOk ? 0 : 1;
  console.log(`${compactOk ? "ok  " : "FAIL"} compact toolbar: title and search box gone, a search button, add floating at the gallery's bottom right in the same colour as it`, JSON.stringify(compact));
  const compactShot = shot760;
  await compactShot("compact-toolbar");
  await t.js(`document.querySelector("#d-searchbtn").click()`);
  await wait(250);
  const sbar = await t.js(`(() => {
    const b = document.querySelector("#d-searchbar"), r = b.getBoundingClientRect(), i = document.querySelector("#dq").getBoundingClientRect();
    return { hidden: b.hidden, rect: [r.left, r.top, r.right, r.height], inputH: i.height,
      focus: document.activeElement === document.querySelector("#dq"), inside: i.left >= r.left && i.right <= r.right && i.bottom <= r.bottom };
  })()`);
  // The bar covers the whole top edge; its input is as tall as the toolbar's buttons.
  const sbarOk = !sbar.hidden && sbar.rect[0] === 0 && sbar.rect[1] === 0 && Math.abs(sbar.rect[2] - 760) <= 0.5
    && sbar.rect[3] === 64 && sbar.inputH === 36 && sbar.focus && sbar.inside;
  failed += sbarOk ? 0 : 1;
  console.log(`${sbarOk ? "ok  " : "FAIL"} compact search: the bar covers the whole top, the input is button height and takes the focus`, JSON.stringify(sbar));
  await compactShot("compact-search");
  await t.js(`document.querySelector("#d-searchback").click()`);
  await t.js(`(() => { if (document.documentElement.classList.contains("insp-on")) HMUI.toggleInspector(); return true; })()`);
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await wait(400);

  // The start screen: a chosen folder beside its copy button.
  const PICK = "C:\\Users\\halla\\Pictures\\Gleanash\\그림 스크랩북\\내 스크랩북 (2026)";
  await t.js(`(() => { DK.pick = ${JSON.stringify(PICK)}; showDeskStart({ mode: "create" }); return true; })()`);
  const start = await t.js(`(() => { const p = document.querySelector("#dir"), c = document.querySelector("#copy-dir"); return p && c ? { path: p.textContent, copy: !c.hidden } : null; })()`);
  const startOk = !!start && start.copy && start.path === PICK;
  failed += startOk ? 0 : 1;
  console.log(`${startOk ? "ok  " : "FAIL"} the start screen's folder path has its copy button`, JSON.stringify(start));
  await shot("start-path-copy");
  if (t.errors.length) console.log("  page errors: " + t.errors.slice(0, 3).join(" · "));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
