// The layer stack's behaviour (headless Edge, desktop mode and phone mode):
//   - every layer has a depth: its scrim is at z 60 + 2(d-1), its sheet one above, `data-depth` says it;
//   - a layer under the top is `inert`, so is the app screen (but not the caption buttons or the drag strip);
//   - the outside of the top (its scrim) takes a click: only the top closes, nothing below is pressed;
//   - Tab stays inside the top layer; Esc closes one layer at a time; a `swallow` layer closes by none of these;
//   - `closeLayer(sheet)` closes a layer in the middle and the top stays (on the phone the history entry is
//     skipped by the next back);
//   - the fifth layer is past the limit of 4 (a console warning in this test build; the flows must not reach it).
// The look of the layers: the dim of each scrim by depth (desktop 22/16/16%, phone 32/22/22%), the
// desktop widths 560 → 512 → 440 → 380 (each at least 48px narrower than the one below), the lighter shadow of a layer
// with another above, and on the phone the full height, the 14px steps and the .94 scale of the layers below.
//
//   node web/tests/modal_stack.mjs [browser.exe] [--port 8860] [--shots DIR]   (--shots saves the stack screenshots of both modes)
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 0;
const SHOTS = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1]) : null;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

// ---------------------------------------------------------------- the desktop's data source (a small made-up library)
const TRANSPORT = `
window.__shellOps = [];
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") { window.__shellOps.push(payload && payload.op); return { maximized: false, on_top: false, focused: true, demo: false }; }
      const env = JSON.parse(new TextDecoder().decode(payload));
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [];
          case "counts": return { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [];
          case "members": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "list": return { rev: 1, total: 0, offset: 0, items: [] };
          case "recently_deleted": return [];
          case "export_probe": return { items: 3, bytes: 1000, folders: 0, locked_closed: 0, missing: 0, multi_folder: 0, unlocked: [] };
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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-modal-stack-"));
const DIST = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;

// ---------------------------------------------------------------- helpers over one tab
const present = (t, sel) => t.js(`!!document.querySelector(${J(sel)})`);
const centre = (t, sel) => t.js(`(() => { const r = document.querySelector(${J(sel)}).getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
/** A real mouse click (it goes to whatever is at the point, like a person's). */
const click = async (t, x, y, at) => {
  // `at` (seconds since the epoch): the time the browser stamps on the press (event.timeStamp). A test that is about the
  // time between two presses names it, so a slow machine (each call here takes longer) cannot change what it measures.
  const ts = (d) => (at === undefined ? {} : { timestamp: at + d });
  await t.s("Input.dispatchMouseEvent", { type: "mouseMoved", x, y, ...ts(0) });
  await t.s("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1, ...ts(0.001) });
  await t.s("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1, ...ts(0.002) });
};
const key = async (t, name, code, vk) => {
  await t.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: name, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk });
  await t.s("Input.dispatchKeyEvent", { type: "keyUp", key: name, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk });
};
const esc = (t) => key(t, "Escape", "Escape", 27);
const tab = (t) => key(t, "Tab", "Tab", 9);
/** The stack as the page sees it, bottom first. */
const stack = (t) => t.js(`layers.map((l) => ({ depth: l.depth, el: l.el && (l.el.id || l.el.className), inert: !!(l.el && l.el.inert), z: l.el && +l.el.style.zIndex, scrimZ: l.scrim && +l.scrim.style.zIndex, dd: l.el && l.el.dataset.depth }))`);
const sheets = (t) => t.js(`[...document.querySelectorAll(".sheet")].filter((s) => !s.inert || s.classList.contains("open")).map((s) => s.id || s.className)`);
const live = (t) => t.js(`layers.length`);
const settle = () => wait(450);

/** A screenshot of the page, when --shots asked for them. */
async function shot(t, name, w, h) {
  if (!SHOTS) return;
  await wait(300);
  const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: w, height: h, scale: 1 } });
  fs.mkdirSync(SHOTS, { recursive: true });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
}
/** The scrim's alpha and the geometry of every layer, bottom first. */
const look = (t) => t.js(`layers.map((l) => {
  const sc = getComputedStyle(l.scrim), sh = getComputedStyle(l.el), r = l.el.getBoundingClientRect();
  const a = sc.backgroundColor.match(/[\\d.]+/g);
  return { depth: l.depth, alpha: a.length > 3 ? +a[3] : 1, w: l.el.offsetWidth, h: l.el.offsetHeight, top: Math.round(r.top), scale: sh.scale === "none" ? 1 : +sh.scale.split(" ")[0], shadow: sh.boxShadow, under: l.el.classList.contains("under") };
})`);
const near = (a, b, e = 0.6) => Math.abs(a - b) <= e;

/** The checks that are the same in both modes. `open` opens the hub (settings / more), `sub` the id of the button that
 *  opens a rename over it, `below` the id of a button of the hub that lies under the rename's scrim. */
async function stackChecks(t, mode, { openHub, hub, rename, below, dlg }) {
  console.log(`${mode}: the layers of the stack`);
  await openHub(t);
  await settle();
  let st = await stack(t);
  check(st.length === 1 && st[0].depth === 1 && st[0].z === 61 && st[0].scrimZ === 60 && st[0].dd === "1" && !st[0].inert, "the first layer is depth 1: scrim 60, sheet 61, not inert", st);
  check(await t.js(`!!document.querySelector(${J("#app > *:not(.d-caption):not(.d-startbar):not(.toast)")}) && [...document.querySelectorAll(${J("#app > *:not(.d-caption):not(.d-startbar):not(.toast)")})].every((e) => e.inert)`), "the app screen is inert under it");
  check(await t.js(`[...document.querySelectorAll("#app > .d-caption, #app > .toast")].every((e) => !e.inert)`), "but not the caption buttons or the status line");

  // The second layer: the rename dialog over the hub.
  await t.js(`document.querySelector(${J(rename)}).focus(); document.querySelector(${J(rename)}).click()`);
  check(await t.until(`!!document.querySelector("#text-dialog")`, 4000), "the rename dialog opens over the hub");
  await settle();
  st = await stack(t);
  check(st.length === 2 && st[1].depth === 2 && st[1].scrimZ === 62 && st[1].z === 63 && st[1].dd === "2", "the second layer is depth 2: scrim 62, sheet 63", st);
  check(st[0].inert === true && st[1].inert === false, "the hub is inert, the dialog is not", st);
  check(await t.js(`document.querySelector("#text-dialog").style.getPropertyValue("--depth") === "2"`), "the dialog carries --depth");
  check(await t.js(`document.activeElement && !!document.activeElement.closest("#text-dialog")`), "the focus is in the dialog", await t.js(`document.activeElement && document.activeElement.outerHTML.slice(0, 80)`));

  // Outside: the point of the hub's button is the top scrim.
  // A button of the hub the dialog does not cover (the dialog is narrower than the desktop hub; on the phone it sits at the bottom).
  const pick = await t.js(`(() => {
    const d = document.querySelector("#text-dialog").getBoundingClientRect();
    for (const b of document.querySelectorAll(${J("#" + hub + " button.nav")})) {
      const r = b.getBoundingClientRect(), x = r.left + 6, y = r.top + r.height / 2;
      if (y < 0 || y > innerHeight) continue;
      if (x < d.left || x > d.right || y < d.top || y > d.bottom) return { id: b.id, x, y };
    }
    return null;
  })()`);
  check(!!pick, "a button of the hub lies outside the dialog", pick);
  const p = pick || { x: 4, y: 4 };
  below = pick ? "#" + pick.id : below;
  const hit = await t.js(`(() => { const e = document.elementFromPoint(${p.x}, ${p.y}); return { cls: e.className, z: +e.style.zIndex, top: e === layers[layers.length - 1].scrim }; })()`);
  check(hit.top && /scrim/.test(hit.cls) && hit.z === 62, "at the hub button's point the top scrim is hit", hit);

  // Tab stays inside the top layer.
  // (the browser's own chrome and the caption buttons, which stay usable, may have it too; the hub and the app may not)
  let stray = [], inDialog = 0;
  for (let i = 0; i < 12; i++) {
    await tab(t);
    const where = await t.js(`(() => { const a = document.activeElement; if (!a || a === document.body) return "body"; if (a.closest("#text-dialog")) return "dialog"; if (a.closest(".d-caption")) return "caption"; return a.id || a.className || a.tagName; })()`);
    if (where === "dialog") inDialog++; else if (where !== "body" && where !== "caption") stray.push(where);
  }
  check(stray.length === 0 && inDialog >= 3, "Tab twelve times: the focus visits the dialog and never the hub or the app", { stray, inDialog });

  // A click there closes the dialog only; the hub stays and nothing below was pressed.
  await click(t, p.x, p.y);
  await settle();
  st = await stack(t);
  check(st.length === 1 && st[0].el === hub && !st[0].inert, "a click on the scrim closes only the top; the hub is alive again", st);
  check(!(await present(t, "#text-dialog")) && !(await present(t, dlg)) && (await live(t)) === 1 && (await t.js(`layers[0].el.id`)) === hub, "the button under the click was not pressed (no other dialog, the hub is the same layer)", below);
  check(await t.js(`document.activeElement && document.activeElement.id === ${J(rename.slice(1))}`), "the focus went back to the button that opened the dialog", await t.js(`document.activeElement && document.activeElement.id`));

  // Esc: one layer at a time.
  await t.js(`document.querySelector(${J(rename)}).focus(); document.querySelector(${J(rename)}).click()`);
  await t.until(`!!document.querySelector("#text-dialog")`, 4000);
  await settle();
  await esc(t);
  await settle();
  check((await live(t)) === 1 && (await present(t, "#" + hub)), "Esc closes the dialog, the hub stays", await stack(t));
  await esc(t);
  await settle();
  check((await live(t)) === 0, "a second Esc closes the hub");
  check(await t.js(`[...document.querySelectorAll("#app > *")].every((e) => !e.inert)`), "the app screen is alive again");

  // closeLayer: a layer in the middle goes, the top stays.
  console.log(`${mode}: closeLayer`);
  await t.js(`window.__a = openSheet("<h3>a</h3><button id='a-b'>a</button>"); window.__b = openSheet("<h3>b</h3><button id='b-b'>b</button>"); window.__c = openSheet("<h3>c</h3><button id='c-b'>c</button>"); 0`);
  await settle();
  st = await stack(t);
  check(st.map((x) => x.depth).join() === "1,2,3" && st.map((x) => x.inert).join() === "true,true,false", "three layers: depths 1,2,3 and only the top alive", st);
  await t.js(`closeLayer(window.__b)`);
  await settle();
  st = await stack(t);
  check(st.length === 2 && st[1].depth === 2 && st[1].scrimZ === 62 && !st[1].inert && st[0].inert, "closeLayer on the middle one: the top stays (renumbered to depth 2)", st);
  check(await t.js(`document.querySelector("#c-b") && !document.querySelector("#c-b").closest(".sheet").inert && !document.querySelector("#b-b")`), "the top's content is there and the middle one is gone");
  await t.js(`closeLayer(window.__b)`); // already closed: nothing happens
  check((await live(t)) === 2, "closeLayer on a closed layer does nothing");
  if (mode === "phone") {
    await t.js("history.back()");
    await settle(); await wait(300);
    check((await live(t)) === 1 && (await t.js(`history.state && history.state.n`)) === 1, "phone: one back closes the top and skips the middle layer's empty step (the first is the top, at entry 1)", [await live(t), await t.js(`history.state && history.state.n`)]);
    await t.js("history.back()");
    await settle();
    check((await live(t)) === 0 && (await t.js(`history.state && history.state.n`)) === 0, "phone: the next back is at the base");
  } else {
    await t.js(`closeTop()`);
    await settle();
    check((await live(t)) === 1 && (await t.js(`!layers[0].el.inert`)), "closing the top makes the one below alive");
    await t.js(`closeAll()`);
    await settle();
  }

  // swallow: nothing user-made closes it.
  console.log(`${mode}: a swallow layer`);
  await t.js(`window.__busy = true; window.__s = openSheet("<h3>busy</h3>", null, { swallow: () => window.__busy }); 0`);
  await settle();
  const sp = await t.js(`(() => { const r = document.querySelector(".sheet").getBoundingClientRect(); return { x: 4, y: 4 }; })()`);
  await click(t, sp.x, sp.y);
  await settle();
  check((await live(t)) === 1, "an outside click does not close it");
  await esc(t);
  await settle();
  check((await live(t)) === 1, "Esc does not close it");
  await t.js(`window.__busy = false`);
  await click(t, sp.x, sp.y);
  await settle();
  check((await live(t)) === 0, "once it does not swallow any more, the outside click closes it");

  // The limit.
  console.log(`${mode}: the depth limit`);
  const before = t.logs.filter((l) => /layer depth/.test(l)).length;
  check(before === 0, "no flow above went past the limit (no console warning)", t.logs.filter((l) => /layer depth/.test(l)));
  await t.js(`for (let i = 1; i <= 5; i++) openSheet("<h3>l" + i + "</h3>"); 0`);
  await settle();
  st = await stack(t);
  check(st.length === 5 && st.slice(0, 4).map((x) => x.scrimZ).join() === "60,62,64,66", "five layers: the first four at 60,62,64,66", st);
  check(st[4].scrimZ === 68 && st[4].z === 69, "the fifth stays under the caption buttons (68/69)", st[4]);
  check(t.logs.filter((l) => /layer depth 5/.test(l)).length === 1, "and warns once that it is past the limit", t.logs.filter((l) => /layer depth/.test(l)));
  await t.js(`closeAll()`);
  await settle();
  check((await live(t)) === 0, "closeAll closes the five");
  await wait(300);
  check((await t.js(`document.querySelectorAll(".sheet, .scrim").length`)) === 0, "and removes their elements");
  t.logs.length = 0;
}

/** The desktop settings is a hub: what it opens lies over it, and it is the top again when that closes. */
async function hubChecks(t) {
  console.log("desktop: the settings as a hub");
  await t.js(`window.__libName = DS.name(); DS.name = () => window.__libName; DS.renameLibrary = async (n) => { window.__libName = n; }; 0`);
  const openSettings = async () => { await t.js(`openDeskSettings(); 0`); await t.until(`!!document.querySelector("#settings")`, 4000); await settle(); };
  const ids = () => t.js(`layers.map((l) => l.el && l.el.id)`);
  await openSettings();

  // Rename: saved, the dialog closes, the settings stays and shows the new name.
  await t.js(`document.querySelector("#s-rename").click()`);
  await t.until(`!!document.querySelector("#text-dialog #dlg-in")`, 4000);
  await settle();
  await t.js(`const i = document.querySelector("#dlg-in"); i.value = "새 이름"; document.querySelector("#dlg-form").requestSubmit(); 0`);
  check(await t.until(`layers.length === 1 && layers[0].el.id === "settings"`, 4000), "rename saved: only the dialog closed");
  await settle();
  check((await ids()).join() === "settings" && (await t.js(`!layers[0].el.inert`)), "…the settings is the top, alive", await ids());
  check(await t.js(`document.querySelector("#s-libname").textContent`) === "새 이름", "…and shows the new name", await t.js(`document.querySelector("#s-libname").textContent`));

  // The other entries: one layer over the settings, Esc goes back to it.
  const entries = [["#s-pass", "change-password"], ["#s-devices", "devices"], ["#s-backup", "backup"], ["#s-recent", "recently-deleted"], ["#s-import", "import-sheet"], ["#s-export", "export-sheet"]];
  for (const [btn, id] of entries) {
    await t.js(`document.querySelector(${J(btn)}).click()`);
    const opened = await t.until(`layers.length === 2 && layers[1].el.id === ${J(id)}`, 5000);
    check(opened, `${btn}: opens ${id} over the settings`, await ids());
    if (!opened) { await t.js(`closeAll()`); await settle(); await openSettings(); continue; }
    await settle();
    await esc(t);
    await settle();
    check((await ids()).join() === "settings" && (await t.js(`!layers[0].el.inert`)), `${btn}: Esc goes back to the settings`, await ids());
  }

  // Change the password: a click outside while it works does not close it; when done only it closes.
  await t.js(`window.__pwDone = null; DS.changePassword = () => new Promise((r) => (window.__pwDone = r)); document.querySelector("#s-pass").click()`);
  await t.until(`!!document.querySelector("#change-password #cp-old")`, 4000);
  await settle();
  await t.js(`document.querySelector("#cp-old").value = "old password"; document.querySelector("#cp-new").value = "new password 1"; document.querySelector("#cp-new2").value = "new password 1"; document.querySelector("#cp-ok").click(); 0`);
  await t.until(`!!window.__pwDone`, 4000);
  await click(t, 4, 400);
  await esc(t);
  await settle();
  check((await ids()).join() === "settings,change-password", "while the password is being changed, an outside click and Esc do not close it", await ids());
  await t.js(`window.__pwDone(null)`);
  check(await t.until(`layers.length === 1 && layers[0].el.id === "settings"`, 4000), "changed: only the dialog closes, back at the settings", await ids());
  await settle();

  // A window drag from a drag area under the scrim (a dialog is open): the move loop starts; a control does not.
  await t.js(`document.querySelector("#s-rename").click()`);
  await t.until(`!!document.querySelector("#text-dialog")`, 4000);
  await settle();
  const ops = () => t.js(`window.__shellOps.filter((o) => o === "drag").length`);
  const side = await t.js(`(() => { const r = document.querySelector("#d-side").getBoundingClientRect(); const b = document.querySelector("#d-settings").getBoundingClientRect(); return { x: r.left + 6, gx: b.left + b.width / 2, gy: b.top + b.height / 2 }; })()`);
  let n0 = await ops();
  await click(t, side.x, 6);
  check((await ops()) === n0 + 1, "a press on the sidebar's top strip under the scrim asks for the window move", await ops());
  await settle();
  check((await live(t)) === 1, "(the click part still closes the top layer only)", await ids());
  // Two presses close together: the double-click that maximizes.
  // The page (dragThrough) calls two presses a double-click when they are under 500 ms apart by their timeStamp. The first of
  // these is stamped 0.6 s ahead (clear of the press above: a single one), the second 0.1 s after it, whatever the load.
  // Each press closes the top layer, and a press with no layer open is no press under a scrim: so two layers (settings + dialog).
  await t.js(`document.querySelector("#s-rename").click()`);
  await t.until(`!!document.querySelector("#text-dialog")`, 4000);
  await settle();
  const max0 = await t.js(`window.__shellOps.filter((o) => o === "toggle_maximize").length`);
  const t1 = Date.now() / 1000 + 0.6;
  await click(t, side.x, 6, t1);
  check((await t.js(`window.__shellOps.filter((o) => o === "toggle_maximize").length`)) === max0, "the first press of the pair alone does not maximize");
  await click(t, side.x, 6, t1 + 0.1);
  check((await t.js(`window.__shellOps.filter((o) => o === "toggle_maximize").length`)) === max0 + 1, "a second press close to the first on the strip asks to maximize");
  await settle();
  await openSettings();
  await t.js(`document.querySelector("#s-rename").click()`);
  await t.until(`!!document.querySelector("#text-dialog")`, 4000);
  await settle();
  n0 = await ops();
  await click(t, side.gx, side.gy);
  check((await ops()) === n0, "a press on the settings button under the scrim does not (it is a control)", await ops());
  await settle();
  await t.js(`closeAll()`);
  await settle();

  // Starting an import or an export closes every layer; the progress dialog is the only one, at depth 1.
  await openSettings();
  await t.js(`document.querySelector("#s-import").click()`);
  await t.until(`layers.length === 2`, 4000);
  await t.js(`xfStart("export", "test"); 0`);
  check(await t.until(`layers.length === 1 && layers[0].el.id === "transfer-progress" && layers[0].depth === 1`, 4000), "starting an export: no settings, only the progress dialog at depth 1", await ids());
  await t.js(`XF.running = ""; xfEnd(); 0`);
  await settle();
  check((await live(t)) === 0, "the progress ends: no layer left");
}

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });

  // ---------------------------------------------------------------- desktop
  {
    const t = await br.tab();
    await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
    await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
    await t.s("Page.bringToFront");
    await t.go("/");
    check(await t.until(`!!document.querySelector("#d-side") && document.querySelector("#d-side .d-row")`, 30000), "the desktop layout is up");
    await wait(500);
    await stackChecks(t, "desktop", {
      openHub: (tt) => tt.js(`openDeskSettings(); 0`),
      hub: "settings", rename: "#s-rename", below: "#s-pass", dlg: "#change-password",
    });
    // The look: settings (L 560) → devices (560 → 512) → add device (M 440) → a confirmation (S 380).
    console.log("desktop: widths, dim and shadows by depth");
    await t.js(`DS.pairOffer = async ({ onCode }) => { onCode({ code: "ABCD-EFGH-JKLM", link: "https://example.com/#j=ABCDEFGHJKLM" }); return { cancel() {} }; }; openDeskSettings(); 0`);
    await t.until(`!!document.querySelector("#settings")`, 4000);
    await settle();
    await shot(t, "stack-d1", 1200, 760);
    let lk = await look(t);
    check(lk.length === 1 && lk[0].w === 560 && near(lk[0].alpha, 0.22, 0.005), "depth 1: settings 560 wide, scrim 22%", lk);
    await t.js(`openDevices(); 0`);
    await t.until(`!!document.querySelector("#devices")`, 4000);
    await settle();
    await shot(t, "stack-d2", 1200, 760);
    lk = await look(t);
    check(lk.length === 2 && lk[1].w === 512 && near(lk[1].alpha, 0.16, 0.005), "depth 2: devices 512 wide (560 − 48), scrim 16%", lk);
    await t.js(`openAddDevice(); 0`);
    await t.until(`!!document.querySelector("#add-device")`, 4000);
    await settle();
    await shot(t, "stack-d3", 1200, 760);
    lk = await look(t);
    check(lk.length === 3 && lk[2].w === 440 && near(lk[2].alpha, 0.16, 0.005), "depth 3: add device 440 wide (the M tier), scrim 16%", lk);
    await t.js(`window.__ask = askConfirm({ title: "Remove this?", body: "A confirmation is the S tier." }); 0`);
    await t.until(`!!document.querySelector("#confirm-dialog")`, 4000);
    await settle();
    lk = await look(t);
    check(lk.length === 4 && lk[3].w === 380 && near(lk[3].alpha, 0.16, 0.005), "depth 4: a confirmation 380 wide (the S tier), scrim 16%", lk);
    check(lk.every((x, i) => i === 0 || lk[i - 1].w - x.w >= 48), "each layer is at least 48px narrower than the one below", lk.map((x) => x.w));
    check(lk.slice(0, 3).every((x) => x.under && /rgba\(10, 12, 16, 0\.16\)/.test(x.shadow) && /12px 32px/.test(x.shadow)) && !lk[3].under && /24px 60px/.test(lk[3].shadow), "the layers below have the light shadow, the top the full one", lk.map((x) => x.shadow));
    check(lk.every((x) => x.scale === 1 && x.top >= 0), "none of them is scaled (the desktop only steps in width)", lk);
    check(await t.js(`layers.every((l) => { const r = l.el.getBoundingClientRect(); return Math.abs(r.left + r.width / 2 - innerWidth / 2) < 1 && Math.abs(r.top + r.height / 2 - innerHeight / 2) < 1; })`), "all four are centred on the screen (no offset)");
    // Closing a middle layer: the top is measured against the new one below it.
    await t.js(`closeLayer(layers[2].el); 0`);
    await settle();
    lk = await look(t);
    check(lk.length === 3 && lk[2].w === 380 && lk[1].w === 512, "closing add device: the confirmation over devices stays 380", lk.map((x) => x.w));
    await t.js(`closeAll(); 0`);
    await settle();
    // A narrow window: the window minus 24px on each side, then 48px narrower per layer.
    await t.s("Emulation.setDeviceMetricsOverride", { width: 500, height: 760, deviceScaleFactor: 1, mobile: false });
    await t.js(`openDeskSettings(); openDevices(); 0`);
    await t.until(`!!document.querySelector("#devices")`, 4000);
    await settle();
    lk = await look(t);
    check(lk.length === 2 && lk[0].w === 452 && lk[1].w === 404, "in a 500px window: 452 (100vw − 48), then 48 narrower: 404", lk.map((x) => x.w));
    await t.js(`closeAll(); 0`);
    await settle();
    await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });

    // The window's buttons stay usable under a dialog.
    await t.js(`openDeskSettings(); 0`);
    await t.until(`!!document.querySelector("#settings")`, 4000);
    await settle();
    await t.js(`document.querySelector("#s-rename").click()`);
    await t.until(`!!document.querySelector("#text-dialog")`, 4000);
    await settle();
    const cap = await centre(t, "#w-min");
    const hit = await t.js(`(() => { const e = document.elementFromPoint(${cap.x}, ${cap.y}); return e && e.closest("#w-min") ? "caption" : e && e.className; })()`);
    check(hit === "caption", "desktop: under two layers the window's buttons are still the ones hit", hit);
    check(await t.js(`!document.querySelector("#d-caption").inert`), "desktop: and they are not inert");
    await t.js(`closeAll()`);
    await settle();
    await hubChecks(t);
    check(t.errors.length === 0, "desktop: no script errors", t.errors);
    await t.close();
  }

  // ---------------------------------------------------------------- phone
  {
    const t = await br.tab();
    await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await t.s("Page.bringToFront");
    await t.go("/");
    await t.js(`createLibrary("stack test", "stack password 1")`);
    check(await t.until(`!!L.store && !!S.lib`, 40000), "phone: the library is made");
    await t.js("enterLibrary()");
    check(await t.until(`!!document.querySelector("#b-more")`, 20000), "phone: the shell is up");
    await stackChecks(t, "phone", {
      openHub: (tt) => tt.js(`document.querySelector("#b-more").click()`),
      hub: "more-sheet", rename: "#d-rename", below: "#d-pass", dlg: "#change-password",
    });
    // The look: 더 보기 → 기기 → 기기 추가.
    console.log("phone: dim, height, scale by depth");
    await t.js(`DS.pairOffer = async ({ onCode }) => { onCode({ code: "ABCD-EFGH-JKLM", link: "https://example.com/#j=ABCDEFGHJKLM" }); return { cancel() {} }; }; document.querySelector("#b-more").click()`);
    await t.until(`!!document.querySelector("#more-sheet")`, 4000);
    await settle();
    await shot(t, "stack-phone-d1", 390, 844);
    let lk = await look(t);
    check(lk.length === 1 && near(lk[0].alpha, 0.32, 0.005) && lk[0].scale === 1 && !lk[0].under, "depth 1: scrim 32%, not scaled", lk);
    await t.js(`openDevices(); 0`);
    await t.until(`!!document.querySelector("#devices")`, 4000);
    await settle();
    await shot(t, "stack-phone-d2", 390, 844);
    lk = await look(t);
    check(lk.length === 2 && near(lk[1].alpha, 0.22, 0.005), "depth 2: scrim 22%", lk);
    check(lk[0].under && near(lk[0].scale, 0.94, 0.001) && near(lk[0].h, 844 - 10, 1) && lk[0].top === 10, "the sheet under it stands full height (844 − 10), top edge at 10, scale .94", lk[0]);
    await t.js(`openAddDevice(); 0`);
    await t.until(`!!document.querySelector("#add-device")`, 4000);
    await settle();
    await shot(t, "stack-phone-d3", 390, 844);
    lk = await look(t);
    check(lk.length === 3 && near(lk[2].alpha, 0.22, 0.005) && lk[2].scale === 1 && !lk[2].under, "depth 3: scrim 22%, the top is not scaled", lk[2]);
    check(near(lk[0].scale, 0.8836, 0.001) && near(lk[1].scale, 0.94, 0.001), "two layers above the first: .94 × .94 = .8836; one above the second: .94", lk.map((x) => x.scale));
    check(near(lk[1].h, 844 - 24, 1) && lk[1].top === 24 && lk[0].top === 10, "the second sheet is 14px shorter (844 − 24), its top edge at 24; the first stays at 10", lk.map((x) => [x.h, x.top]));
    check(lk[2].h <= 844 - 38 + 1, "the third has room only below 38", lk[2]);
    check(await t.js(`layers.every((l) => l.el.style.transform === "")`), "no sheet has an inline transform (the scale is its own property, so a drag still works)");
    await t.js(`closeTop(); 0`);
    await settle();
    lk = await look(t);
    check(lk.length === 2 && lk[1].scale === 1 && near(lk[0].scale, 0.94, 0.001), "closing the top: the one below is the top again (scale 1), the first is .94", lk.map((x) => x.scale));
    await t.js(`closeAll(); 0`);
    await settle();
    // The info sheet is neither stretched nor scaled when a layer opens over it.
    await t.js(`window.__i = openSheet("<h3>info</h3>", null, { cls: "info half" }); openSheet("<h3>over</h3>"); 0`);
    await settle();
    lk = await look(t);
    check(lk.length === 2 && lk[0].scale === 1 && await t.js(`getComputedStyle(window.__i).minHeight === "0px"`), "the info sheet under a layer keeps its own size (no scale, no min-height)", lk[0]);
    await t.js(`closeAll(); 0`);
    await settle();
    check(t.errors.length === 0, "phone: no script errors", t.errors);
    await t.close();
  }
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
