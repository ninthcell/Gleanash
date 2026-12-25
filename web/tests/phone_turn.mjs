// A phone with its camera in the screen, upright and on both sides, one with its display zoomed, one that folds, and a small
// window of an iPad: on every screen, nothing to read or press lies under the camera, the status bar or the home bar, past the
// edge or under something else of the page. On its side only the camera's end is left free (web/js/2-main.js `cameraSide`; the
// iPhone app frees the other end itself). What was in the middle stays there when it is turned: a board shown whole, a picture
// zoomed in. With the keyboard up on a phone's side, about 110 points are left: the field typed into is in them.
//
//   node web/tests/phone_turn.mjs [browser.exe] [--only "a screen,another"] [--shots=DIR]
//
// (In the screenshots a PDF's pages are too small: the emulated phone does not reach a frame with a process of its own.)
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
const ONLY = argv.includes("--only") ? argv[argv.indexOf("--only") + 1].split(",") : null;
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900)));
  if (!ok) fails++;
  return ok;
};

/** Width, height, orientation, angle, and what the system wants left free: top, right, bottom, left. */
const POSES = {
  upright: [402, 874, "portraitPrimary", 0, [62, 0, 34, 0]],
  "camera left": [874, 402, "landscapePrimary", 90, [0, 62, 20, 62]],
  "camera right": [874, 402, "landscapeSecondary", 270, [0, 62, 20, 62]],
  "camera right, the iPhone app": [874, 402, "landscapeSecondary", 270, [0, 62, 20, 0]],
  "display zoom": [320, 693, "portraitPrimary", 0, [48, 0, 28, 0]],
  // The camera and the clock are in a column at the right, closed and open.
  "a folding iPhone, closed": [466, 678, "portraitPrimary", 0, [0, 84, 34, 0]],
  "a folding iPhone, open": [951, 669, "landscapePrimary", 0, [0, 84, 34, 0]],
  "an iPad's small window": [375, 486, "portraitPrimary", 0, [32, 0, 10, 0]],
};
/** Every screen by what opens it. `item(name)`: the viewer on that item. */
const SCREENS = {
  library: "scrollTo(0, 0)",
  "the library's end": "scrollTo(0, 1e6)",
  search: "setSearch(true)",
  sidebar: "openDrawer()",
  filter: "openFilterSheet()",
  "view settings": "openViewSheet()",
  add: "openAddSheet()",
  more: "openMoreSheet()",
  devices: "openDevices()",
  selection: "beginSelecting(); S.list.slice(0, 3).forEach((x) => S.sel.add(x.id)); updateSel()",
  tags: "openTagSheet(S.list.slice(0, 2).map((x) => x.id))",
  "a question": `void askConfirm({ title: "확인하는 물음의 제목이 길면 어떻게 되는지", body: "본문 ".repeat(40), danger: true, ok: "지우기" })`,
  "a message": `toast("공유한 항목 3개를 추가했습니다", "ok", 60000, { label: "보기", fn: () => {} })`,
  "a tall picture": "item('tall')",
  "a wide picture": "item('wide')",
  "a square picture": "item('square')",
  "a recording": "item('녹음 파일의 이름이 꽤 길어서 한 줄에 다 들어가지 않는 경우')",
  "an address": "openViewer(S.list.findIndex((x) => x.pending))",
  "a picture's menu": "item('wide'); await pause(400); document.querySelector('#v-more').click()",
  "a picture's details": "item('tall'); await pause(400); openInfo(S.list.find((x) => x.name === 'tall'), null, document.querySelector('.viewer')); document.querySelector('.viewer').classList.add('with-info'); await pause(200); document.querySelector('#info-sheet').dispatchEvent(new WheelEvent('wheel', { deltaY: 20 }))",
  "a PDF": "item('paper'); await until(() => document.querySelector('#v-pdf-total').textContent === '3')",
  "a PDF's search": "item('paper'); await until(() => document.querySelector('#v-pdf-total').textContent === '3'); document.querySelector('#v-pdf-find').click()",
  board: "await board()",
  "a board's selection": "await board(); BOARD.els.slice(0, 2).forEach((e) => BOARD.sel.add(e.id)); boardSelection(BOARD)",
  "adding to a board": "await board(); [...document.querySelectorAll('.bd-bar .rbtn')][0].click()",
};

/** What the page is asked with: the pictures, a PDF, a recording, an address, a board; `look()`: what is wrong on the screen. */
const PAGE = `
window.pause = (ms) => new Promise((r) => setTimeout(r, ms));
window.until = async (f, ms = 10000) => { for (const end = Date.now() + ms; Date.now() < end; await pause(60)) { try { if (f()) return true; } catch (_) { /* not yet */ } } throw new Error("timed out: " + f); };
window.item = (name) => openViewer(S.list.findIndex((x) => x.name === name));
window.board = async () => { openBoard(S.list.find((x) => x.board).id); await until(() => BOARD && BOARD.root.dataset.state === "ready" && !BOARD.anim); await pause(150); };
window.shut = async () => {
  if (S.selecting) endSelecting();
  for (let i = 0; i < 12 && document.querySelector(".sheet, .viewer, .mboard, #drawer"); i++) { closeAll(); await pause(80); }
  if (document.activeElement) document.activeElement.blur();
  document.querySelectorAll(".toast").forEach((x) => { x.className = "toast"; x.replaceChildren(); });
  setSearch(false); scrollTo(0, 0);
};
window.look = () => {
  const W = innerWidth, H = innerHeight, tol = 1.5, out = new Set();
  const probe = document.body.appendChild(document.createElement("i"));
  probe.style.cssText = "position:fixed;visibility:hidden;padding:env(safe-area-inset-top) env(safe-area-inset-right) env(safe-area-inset-bottom) env(safe-area-inset-left)";
  const p = getComputedStyle(probe), side = document.documentElement.dataset.camera;
  const free = { t: parseFloat(p.paddingTop), r: side === "left" ? 0 : parseFloat(p.paddingRight), b: parseFloat(p.paddingBottom), l: side === "right" ? 0 : parseFloat(p.paddingLeft) };
  probe.remove();
  const shown = (e) => { const r = e.getBoundingClientRect(), c = getComputedStyle(e); return r.width > 0 && r.height > 0 && c.visibility !== "hidden" && Number(c.opacity) > 0.05; };
  const top = (q) => [...document.querySelectorAll(q)].filter(shown).pop();
  const layer = top(".sheet") || top("#drawer") || top(".mboard") || top(".viewer") || document.querySelector("#app");
  // (the pictures before and after stand beside the screen)
  const slide = layer.querySelector(".track") && layer.querySelector(".track").children[1];
  const words = (e) => { const g = document.createRange(); g.selectNodeContents(e); return g.getBoundingClientRect(); };
  for (const e of [...layer.querySelectorAll("button, a[href], input, textarea, select, [role=button], img, video, h2, h3, .slide p, .card, .bd-el")].filter(shown)) {
    if (e.classList.contains("sr-only") || (slide && e.closest(".slide") && !slide.contains(e))) continue;
    // The part of it that the boxes it scrolls or is cut in leave, and whether scrolling brings the rest.
    const r = e.tagName === "P" ? words(e) : e.getBoundingClientRect(), s = { l: r.left, t: r.top, r: r.right, b: r.bottom };
    let sx = false, sy = false, fixed = getComputedStyle(e).position === "fixed";
    for (let q = e.parentElement; q && q !== document.body && !fixed; q = q.parentElement) {
      const c = getComputedStyle(q), b = q.getBoundingClientRect();
      if (c.position === "fixed") fixed = true;
      if (c.overflowX === "visible" && c.overflowY === "visible") continue;
      if (/auto|scroll/.test(c.overflowY) && q.scrollHeight > q.clientHeight + 1) sy = true;
      if (/auto|scroll/.test(c.overflowX) && q.scrollWidth > q.clientWidth + 1) sx = true;
      s.l = Math.max(s.l, b.left); s.r = Math.min(s.r, b.right); s.t = Math.max(s.t, b.top); s.b = Math.min(s.b, b.bottom);
    }
    if (!fixed && document.documentElement.scrollHeight > H + 1) sy = true;
    const press = /^(BUTTON|A|INPUT|TEXTAREA|SELECT)$/.test(e.tagName) || e.getAttribute("role") === "button";
    const say = (what, by = "") => out.add(what + ": " + e.tagName.toLowerCase() + (e.id ? "#" + e.id : "." + String(e.className).split(" ")[0]) + " " + (e.getAttribute("aria-label") || e.textContent || "").trim().slice(0, 20) + " [" + [s.l, s.t, s.r, s.b].map(Math.round) + "]" + by);
    const c = getComputedStyle(e);
    if (c.display.includes("flex") && c.overflowX === "hidden" && e.scrollWidth > e.clientWidth + 1) say("cut without an ellipsis");
    if (s.r - s.l < 2 || s.b - s.t < 2) { if (!sx && !sy) say("nothing of it to see"); continue; }
    if ((s.l < -tol || s.r > W + tol) && !sx) say("past the side");
    if ((s.t < -tol || s.b > H + tol) && !sy) say("past the top or the end");
    const bare = c.backgroundColor === "rgba(0, 0, 0, 0)" ? [parseFloat(c.paddingLeft), parseFloat(c.paddingRight)] : [0, 0]; // (no shape of its own: its words count)
    if (s.l + bare[0] < free.l - tol || s.r - bare[1] > W - free.r + tol) say("under the camera");
    if (press && !sy && s.t < free.t - tol) say("under the status bar");
    if (press && !sy && s.b > H - free.b + tol) say("under the home bar");
    if (press) {
      const x = (Math.max(s.l, 0) + Math.min(s.r, W)) / 2, y = (Math.max(s.t, 0) + Math.min(s.b, H)) / 2, at = document.elementFromPoint(x, y);
      const mine = at && (e.contains(at) || at.contains(e) || (e.labels && [...e.labels].some((l) => l.contains(at))));
      if (at && !mine && getComputedStyle(e).pointerEvents !== "none") say("covered", " by " + at.tagName.toLowerCase() + "." + String(at.className).split(" ")[0]);
    }
  }
  if (document.documentElement.scrollWidth > W + 1) out.add("the page is wider than the screen: " + document.documentElement.scrollWidth);
  if (layer.scrollWidth > layer.clientWidth + 1) out.add("wider than its sheet: " + layer.scrollWidth + " of " + layer.clientWidth);
  return [...out];
};
window.seed = async () => {
  const pic = (w, h, hue, name) => new Promise((done) => {
    const c = document.createElement("canvas"); c.width = w; c.height = h;
    const g = c.getContext("2d"), k = Math.round(Math.min(w, h) / 40);
    g.fillStyle = "hsl(" + hue + " 45% 55%)"; g.fillRect(0, 0, w, h); g.strokeStyle = "#e00"; g.lineWidth = k; g.strokeRect(k / 2, k / 2, w - k, h - k);
    g.fillStyle = "#fff"; g.font = "bold " + Math.round(Math.min(w, h) / 6) + "px sans-serif"; g.textAlign = "center"; g.fillText(name, w / 2, h / 2);
    c.toBlob((b) => done(new File([b], name + ".jpg", { type: "image/jpeg" })), "image/jpeg", 0.8);
  });
  const objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Count 3 /Kids [4 0 R 6 0 R 8 0 R] >>", "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"];
  for (let i = 0; i < 3; i++) {
    const s = "BT /F1 40 Tf 80 640 Td (Page " + (i + 1) + ") Tj ET";
    objs.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents " + (5 + i * 2) + " 0 R /Resources << /Font << /F1 3 0 R >> >> >>", "<< /Length " + s.length + " >>\\nstream\\n" + s + "\\nendstream");
  }
  let pdf = "%PDF-1.4\\n"; const at = [];
  objs.forEach((o, i) => { at.push(pdf.length); pdf += (i + 1) + " 0 obj\\n" + o + "\\nendobj\\n"; });
  const x = pdf.length;
  pdf += "xref\\n0 " + (objs.length + 1) + "\\n0000000000 65535 f \\n" + at.map((n) => String(n).padStart(10, "0") + " 00000 n \\n").join("") + "trailer\\n<< /Size " + (objs.length + 1) + " /Root 1 0 R >>\\nstartxref\\n" + x + "\\n%%EOF\\n";
  for (const n of ["여름 여행", "아주 긴 이름을 가진 폴더가 좁은 화면에서 어떻게 잘리는지 보기", "포스터"]) await DS.createFolder(n);
  const folder = DS.folders()[0].id, ids = [];
  const add = async (f, meta) => { const id = await DS.addFile(f, meta); return typeof id === "string" ? id : id && id.id; };
  for (let i = 0; i < 12; i++) { const [w, h] = [[600, 800], [800, 600], [700, 700]][i % 3]; ids.push(await add(await pic(w, h, i * 30, "p" + i), { tags: ["바다", "태그" + i], folders: i % 2 ? [folder] : [] })); }
  await add(new File([pdf], "paper.pdf", { type: "application/pdf" }), {});
  const wav = new Uint8Array(44 + 8000), dv = new DataView(wav.buffer), put = (i, s) => [...s].forEach((c, k) => { wav[i + k] = c.charCodeAt(0); });
  put(0, "RIFF"); dv.setUint32(4, 36 + 8000, true); put(8, "WAVEfmt "); dv.setUint32(16, 16, true); dv.setUint16(20, 1, true); dv.setUint16(22, 1, true);
  dv.setUint32(24, 8000, true); dv.setUint32(28, 8000, true); dv.setUint16(32, 1, true); dv.setUint16(34, 8, true); put(36, "data"); dv.setUint32(40, 8000, true); wav.fill(128, 44);
  await add(new File([wav], "녹음 파일의 이름이 꽤 길어서 한 줄에 다 들어가지 않는 경우.wav", { type: "audio/wav" }), {});
  await DS.addAddress("https://example.com/a/rather/long/address/of/a/page/that/does/not/fit/on/one/line.html");
  await add(await pic(1206, 2622, 10, "tall"), { tags: ["세로", "아주 긴 이름을 가진 태그가 좁은 화면에서 어떻게 잘리는지 보기"], url: "https://example.com/a/page" });
  await add(await pic(2622, 1206, 200, "wide"), {});
  await add(await pic(1500, 1500, 60, "square"), {});
  await refreshLib();
  const live = S.list.filter((q) => /^p\\d/.test(q.name)).map((q) => q.id), b = await DS.boardNew("색감 모음", null, []);
  await DS.boardEdit(b, Object.fromEntries(live.slice(0, 9).map((src, i) => ["e" + i, { t: "img", src, x: (i % 3) * 3200, y: Math.floor(i / 3) * 4400, w: 3000, z: "a" + i }])), []);
  await refreshLib();
  return [S.list.length, live.length];
};
true`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-turn-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST);
let br = null;
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  const turn = async ([width, height, type, angle, [top, right, bottom, left]], ms = 500) => {
    await t.s("Emulation.setSafeAreaInsetsOverride", { insets: { top, right, bottom, left } });
    await t.s("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 2, mobile: true, screenOrientation: { type, angle } });
    await wait(ms);
  };
  const shot = async (name) => {
    if (!SHOTS) return;
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, name.replace(/[^\w가-힣 ]/g, "") + ".png"), Buffer.from(r.result.data, "base64"));
  };
  const at = (x, y) => t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  const up = () => t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  const twice = async (x, y) => { for (let i = 0; i < 2; i++) { await at(x, y); await up(); await wait(60); } await wait(600); };

  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] }); // (sheets are where they belong at once)
  await turn(POSES.upright);
  await t.go("/");
  await t.until(`!!document.querySelector("#w-create")`, 20000);
  await t.js(`createLibrary("돌려 보기", "turning password 1")`);
  await t.until(`!!L.store && !!S.lib`, 40000);
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#fab")`, 20000), "a scrapbook");
  await t.js(PAGE);
  const seeded = await t.long(`seed()`, 120000);
  check(Array.isArray(seeded) && seeded[0] === 19 && seeded[1] === 12, "pictures, a PDF, a recording, an address and a board", seeded);

  // ---------------------------------------------------------------- which end the camera is at
  const ends = async (pose) => { await turn(POSES[pose]); return t.js(`({ side: document.documentElement.dataset.camera || "", l: document.querySelector("#b-drawer").getBoundingClientRect().left, r: innerWidth - Math.max(...[...document.querySelectorAll("#top button")].map((b) => b.getBoundingClientRect().right)) })`); };
  for (const [pose, side, l, r] of [["camera left", "left", 62, 16], ["camera right", "right", 16, 62], ["upright", "", 16, 16], ["camera right, the iPhone app", "", 16, 62]]) {
    const e = await ends(pose);
    check(e.side === side && Math.abs(e.l - l) < 2 && Math.abs(e.r - r) < 2, `${pose}: the toolbar starts at ${l} and ends ${r} before the edge`, e);
  }

  // ---------------------------------------------------------------- every screen, every way
  for (const [pose, how] of Object.entries(POSES)) {
    await t.js(`shut()`);
    await turn(how);
    const bad = {};
    for (const [name, open] of Object.entries(SCREENS)) {
      if (ONLY && !ONLY.includes(name)) continue;
      await t.js(`shut()`);
      const r = await t.js(`(async () => { ${open}; await pause(200); return look(); })()`);
      await shot(`${pose} - ${name}`);
      if (!Array.isArray(r) || r.length) bad[name] = r;
    }
    check(!Object.keys(bad).length, `${pose}: nothing is hidden on ${ONLY ? ONLY.length : Object.keys(SCREENS).length} screens`, bad);
  }

  // ---------------------------------------------------------------- turned while something is open
  await t.js(`shut()`);
  await turn(POSES.upright);
  await t.js(`board()`);
  const whole = `(() => { const b = [...document.querySelectorAll(".mboard .bd-el")].map((e) => e.getBoundingClientRect()), min = (k) => Math.min(...b.map((r) => r[k])), max = (k) => Math.max(...b.map((r) => r[k]));
    return { size: [innerWidth, innerHeight], box: [min("left"), min("top"), max("right"), max("bottom")].map(Math.round), bad: look() }; })()`;
  for (const pose of ["camera left", "camera right", "upright", "an iPad's small window", "upright"]) {
    await turn(POSES[pose], 700);
    const b = await t.js(whole);
    const [, , , , [top, , bottom]] = POSES[pose], tall = b.box[3] - b.box[1], room = b.size[1] - top - bottom;
    check(b.box[0] >= 0 && b.box[2] <= b.size[0] && b.box[1] >= top && b.box[3] <= b.size[1] - bottom && (tall > room * 0.55 || b.box[2] - b.box[0] > b.size[0] * 0.6) && !b.bad.length,
      `a whole board stays whole: ${pose}`, b);
  }

  // The point of the picture in the middle of the screen, from 0 to 1.
  const middle = `(() => { const v = document.querySelector(".viewer .track").children[1], r = v.querySelector("img").getBoundingClientRect(); return { x: +((innerWidth / 2 - r.left) / r.width).toFixed(3), y: +((innerHeight / 2 - r.top) / r.height).toFixed(3), w: Math.round(r.width) }; })()`;
  await t.js(`shut()`);
  await t.js(`(async () => { item("square"); await pause(700); })()`);
  await twice(120, 420);
  const zoomed = await t.js(middle);
  check(zoomed.w > 402 * 1.5 && zoomed.x < 0.45, "a picture zoomed in, left of its middle", zoomed);
  for (const pose of ["camera left", "camera right", "upright"]) {
    await turn(POSES[pose], 700);
    const m = await t.js(middle);
    check(Math.abs(m.x - zoomed.x) < 0.03 && Math.abs(m.y - zoomed.y) < 0.03, `turned, the same point is in the middle: ${pose}`, { m, zoomed });
  }
  // Dragged as far as it goes, then turned: it is still over the middle of the screen.
  await at(60, 300);
  for (let i = 1; i <= 6; i++) { await t.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: 60 + i * 50, y: 300 + i * 80 }] }); await wait(16); }
  await up();
  await wait(500);
  for (const pose of ["camera left", "upright"]) {
    await turn(POSES[pose], 700);
    const m = await t.js(middle);
    check(m.x >= -0.01 && m.x <= 1.01 && m.y >= -0.01 && m.y <= 1.01, `a picture dragged aside does not leave the screen: ${pose}`, m);
  }

  // ---------------------------------------------------------------- the keyboard, on a phone's side
  const low = [874, 110, "landscapePrimary", 90, [0, 62, 0, 62]];
  const typed = {
    "a name asked for": [`void askText({ title: "새 폴더 이름", icon: "folderPlus", ok: "새 폴더" })`, ".sheet input"],
    "the tags' field": [`openTagSheet(S.list.slice(0, 2).map((x) => x.id))`, ".sheet input"],
  };
  for (const [name, [open, field]] of Object.entries(typed)) {
    await t.js(`shut()`);
    await turn(POSES["camera left"]);
    await t.js(`(async () => { ${open}; await pause(500); [...document.querySelectorAll(${JSON.stringify(field)})].filter((e) => e.offsetParent).pop().focus(); })()`);
    await turn(low, 800);
    const f = await t.js(`(() => { const e = document.activeElement, r = e.getBoundingClientRect(), at = document.elementFromPoint(r.left + 40, Math.max(2, Math.min(r.top + r.height / 2, innerHeight - 2))); return { field: e.tagName, y: [Math.round(r.top), Math.round(r.bottom)], h: innerHeight, on: !!at && (e.contains(at) || at.contains(e)) }; })()`);
    check(f.field === "INPUT" && f.y[0] >= -2 && f.y[1] <= f.h + 2 && f.on, `typing with 110 points left: ${name}`, f);
    await shot(`low - ${name}`);
  }
  check(t.errors.length === 0, "no script errors", t.errors);
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
