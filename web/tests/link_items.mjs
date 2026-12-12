// Link items on screen. Who gets "원본 링크에서 보기", who gets
// open / save / export, the card's link and ▶ signs, the address field's name and "a new preview is being fetched".
// Gleanash Go with real records in headless Edge; the desktop's page with a fake `window.__TAURI__`.
//
//   node web/tests/link_items.mjs [browser.exe] [--port N] [--dist <built web dir>] [--shots <dir>]
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const SHOTS = arg("shots", "");
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

const YT = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
const PLAIN = "https://blog.example.com/post/42";
const ONLY = "http://pics.example.com/a";
const PAGE_URL = "https://art.example.com/work/7";
const BAD = "file:///C:/x.exe";
const OTHER = "https://youtu.be/aaaaaaaaaaa";
/** What the screens should show for each row of §3.6's table. */
const CASES = [
  { name: "pic-src", url: PAGE_URL, link: false, src: true, play: false },
  { name: "pic-none", url: "", link: false, src: false, play: false },
  { name: "link-yt", url: YT, link: true, src: true, play: true, thumb: true },
  { name: "link-plain", url: PLAIN, link: true, src: true, play: false, thumb: true },
  { name: "addr-only", url: ONLY, link: true, src: true, play: false },
  { name: "pic-bad", url: BAD, link: false, src: false, play: false },
];
/** A drawn preview (the same picture on both sides). */
const DRAW = `async (hue, text) => {
  const c = document.createElement("canvas"); c.width = 480; c.height = 270;
  const x = c.getContext("2d"), g = x.createLinearGradient(0, 0, 200, 270);
  g.addColorStop(0, "hsl(" + hue + ",55%,70%)"); g.addColorStop(1, "hsl(" + hue + ",40%,28%)");
  x.fillStyle = g; x.fillRect(0, 0, 480, 270);
  x.fillStyle = "#fff"; x.font = "bold 40px sans-serif"; x.textAlign = "center"; x.fillText(text, 240, 90);
  return new Promise((res) => c.toBlob(res, "image/png"));
}`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-linkitems-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

const shot = async (t, name) => {
  if (!SHOTS) return;
  await wait(500);
  const r = await t.s("Page.captureScreenshot", { format: "png" });
  fs.mkdirSync(SHOTS, { recursive: true });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  console.log("  " + name + ".png");
};

/** The card's signs. */
const cardOf = (t, id) => t.js(`(() => { const c = document.querySelector('.card[data-id=${J(id)}]'); return c && { link: !!c.querySelector(".c-link"), play: !!c.querySelector(".c-play") }; })()`);
/** The info component in `root`. */
const infoOf = (t, root) => t.js(`(() => { const r = document.querySelector(${J(root)}); if (!r) return null;
  const src = [...r.querySelectorAll("#i-src > *")];
  const stale = r.querySelector("#i-stale");
  return { label: r.querySelector('label[for="i-url"]').textContent, value: r.querySelector("#i-url").value,
    src: src.map((e) => ({ tag: e.tagName, text: e.textContent.trim(), href: e.getAttribute("href"), rel: e.getAttribute("rel"), target: e.getAttribute("target"), url: e.dataset.srcUrl || null })),
    links: [...r.querySelectorAll("a[href]")].length,
    open: !!r.querySelector("#i-open"), save: !!r.querySelector("#i-save"), exp: !!r.querySelector("#i-export"), stale: !!stale && !stale.hidden }; })()`);
/** The viewer: the slide on screen and the button at the bottom. */
const viewerOf = (t) => t.js(`(() => { const v = document.querySelector(".viewer"), s = v && v.querySelector("#v-track > :nth-child(2)"); if (!s) return null;
  const links = (r) => [...r.querySelectorAll(".src-link")].map((e) => e.getAttribute("href") || e.dataset.srcUrl);
  return { lk: !!s.querySelector(".lk"), card: !!s.querySelector(".linkcard"), site: (s.querySelector(".lk-site") || {}).textContent || "",
    slide: links(s), bottom: links(v.querySelector("#v-src")), anchors: s.querySelectorAll("a").length + v.querySelectorAll("#v-src a").length }; })()`);

// ------------------------------------------------------------------ Gleanash Go (phone)
async function phone() {
  console.log("Gleanash Go (phone)");
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Page.bringToFront");
  await t.js(`localStorage.setItem("lang", "ko")`).catch(() => {});
  await t.go("/");
  await t.js(`localStorage.setItem("lang", "ko")`);
  await t.go("/");
  await t.js(`createLibrary("link items", "link items password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");
  await t.js(`(async () => {
    const draw = ${DRAW};
    const picture = async (name, hue, url) => {
      await DS.addFile(new File([await draw(hue, name)], name + ".png", { type: "image/png" }), {});
      await DS.reload();
      const it = S.lib.items.find((x) => x.name === name);
      if (url) await DS.edit([it.id], { url });
    };
    const link = async (name, hue, url) => {
      const id = HCrypto.newId(), fk = HCrypto.newFileKey();
      await L.store.blobs.put(id, "thumb", await HCrypto.sealFile(fk, id, "thumb", new Uint8Array(await (await draw(hue, name)).arrayBuffer())));
      await writeOps(() => HCore.call("merge.set_link", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id, fk, url, title: name, preview: { width: 480, height: 270, palette: [] } }), undefined, [id]);
    };
    await picture("pic-src", 30, ${J(PAGE_URL)});
    await picture("pic-none", 80, "");
    await link("link-yt", 0, ${J(YT)});
    await link("link-plain", 200, ${J(PLAIN)});
    await DS.addAddress(${J(ONLY)}, { name: "addr-only" });
    await picture("pic-bad", 280, ${J(BAD)});
    await DS.reload();
    refresh();
  })()`);
  check(await t.until(`S.list.length === ${CASES.length}`, 20000), "the six items", await t.js(`S.list.map((x) => x.name)`));
  const ids = await t.js(`Object.fromEntries(S.list.map((x) => [x.name, x.id]))`);
  check(await t.until(`document.querySelectorAll(".card img").length >= 5 && [...document.querySelectorAll(".card img")].every((i) => i.naturalWidth > 0)`, 20000), "the previews are drawn");
  await shot(t, "phone-grid");

  for (const c of CASES) {
    const id = ids[c.name];
    const mark = await cardOf(t, id);
    check(mark && mark.link === c.link && mark.play === c.play, `${c.name}: card signs`, mark);

    await t.js(`openInfo(itemById(${J(id)}))`);
    check(await t.until(`!!document.querySelector("#info-sheet #i-url")`, 4000), `${c.name}: info sheet`);
    await wait(150);
    const i = await infoOf(t, "#info-sheet");
    check(i.label === (c.link ? "링크 주소" : "출처 주소") && i.value === c.url, `${c.name}: the address field is "${c.link ? "링크 주소" : "출처 주소"}"`, i);
    const want = c.src ? [{ tag: "A", text: "원본 링크에서 보기", href: c.url, rel: "noopener noreferrer", target: "_blank", url: null }] : [];
    check(J(i.src) === J(want) && i.links === want.length, `${c.name}: ${c.src ? "원본 링크에서 보기 in a new tab" : "no button, the address is text only"}`, i);
    check(i.save === !c.link && !i.stale, `${c.name}: ${c.link ? "no save" : "save"}, nothing being fetched`, i);
    if (SHOTS && (c.name === "link-yt" || c.name === "pic-src")) {
      // Opened to full height and scrolled to the buttons at its end.
      await t.js(`(() => { const b = document.querySelector('[aria-label="정보 시트 펼치기"]'); if (b) b.click(); return true; })()`);
      await wait(400);
      await t.js(`(() => { for (const e of [document.querySelector("#info-sheet"), ...document.querySelectorAll("#info-sheet *")]) if (e.scrollHeight > e.clientHeight + 4) e.scrollTop = e.scrollHeight; return true; })()`);
      await shot(t, `phone-info-${c.name}`);
    }
    await t.js(`closeAll()`);
    await t.until(`!document.querySelector("#info-sheet")`, 4000);

    await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(id)}))`);
    check(await t.until(`!!document.querySelector("#v-track > :nth-child(2) > *")`, 4000), `${c.name}: viewer`);
    if (c.thumb) check(await t.until(`(() => { const i = document.querySelector("#v-track > :nth-child(2) .lk img"); return i && i.naturalWidth > 0; })()`, 8000), `${c.name}: the preview is on the slide`);
    const v = await viewerOf(t);
    if (c.link) check(v.lk === !!c.thumb && v.card === !c.thumb && J(v.slide) === J([c.url]) && v.bottom.length === 0, `${c.name}: ${c.thumb ? "preview with the button under it" : "the link card with the button"}`, v);
    else check(!v.lk && !v.card && J(v.bottom) === J(c.src ? [c.url] : []) && v.anchors === (c.src ? 1 : 0), `${c.name}: ${c.src ? "the button at the bottom" : "no button"}`, v);
    if (c.thumb) check(v.site === new URL(c.url).hostname.replace(/^www\./, ""), `${c.name}: the site's name`, v.site);
    if (["link-yt", "pic-src", "addr-only"].includes(c.name)) await shot(t, `phone-viewer-${c.name}`);

    await t.js(`document.querySelector("#v-more").click()`);
    check(await t.until(`!!document.querySelector("#v-share")`, 4000), `${c.name}: the more sheet`);
    check((await t.js(`!!document.querySelector("#v-save")`)) === !c.link, `${c.name}: ${c.link ? "no save" : "save"} in the more sheet`);
    await t.js(`closeAll()`);
    await t.until(`!document.querySelector(".viewer") && !document.querySelector(".sheet")`, 4000);
    await wait(150);
  }

  console.log("the address of a link item changes");
  const yt = ids["link-yt"];
  await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(yt)}))`);
  await t.until(`!!document.querySelector("#v-track .lk")`, 4000);
  await t.js(`document.querySelector(".viewer").openInfo()`);
  await t.until(`!!document.querySelector("#info-sheet #i-url")`, 4000);
  const type = (url) => t.js(`(() => { const e = document.querySelector("#info-sheet #i-url"); e.value = ${J(url)}; e.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await type(OTHER);
  check(await t.until(`!document.querySelector("#info-sheet #i-stale").hidden`, 8000), "another video: a new preview is being fetched");
  let i = await infoOf(t, "#info-sheet");
  check(i.src.length === 1 && i.src[0].href === OTHER, "the button follows the new address", i);
  await shot(t, "phone-info-fetching");
  await type("https://youtu.be/dQw4w9WgXcQ?t=5");
  check(await t.until(`document.querySelector("#info-sheet #i-stale").hidden`, 8000), "the same video written another way: nothing to fetch");
  await type(PLAIN + "/other");
  await t.until(`(document.querySelector("#info-sheet #i-src > *") || {}).href === ${J(PLAIN + "/other")}`, 4000);
  await t.js(`closeTop()`);
  check(await t.until(`(() => { const a = document.querySelector("#v-track > :nth-child(2) .src-link"); return a && a.getAttribute("href") === ${J(PLAIN + "/other")}; })()`, 4000), "the slide shows the address written");
  await t.js(`closeAll()`);
  // The closed sheet stays in the page while it slides away: gone before the next one, which has the same id.
  await t.until(`!document.querySelector(".viewer") && !document.querySelector("#info-sheet")`, 4000);
  check(await t.until(`(() => { const c = document.querySelector('.card[data-id=${J(yt)}]'); return c && c.querySelector(".c-link") && !c.querySelector(".c-play"); })()`, 4000), "the card loses its ▶");

  // A media item's source is free text: the button goes and comes with what is written.
  await t.js(`openInfo(itemById(${J(ids["pic-src"])}))`);
  await t.until(`!!document.querySelector("#info-sheet #i-src > *")`, 4000);
  await type("file:///C:/x.exe");
  await t.until(`!document.querySelector("#info-sheet #i-src > *")`, 4000);
  i = await infoOf(t, "#info-sheet");
  check(i.src.length === 0 && i.links === 0 && i.value === "file:///C:/x.exe", "no web address: no button", i);
  await type(PAGE_URL);
  check(await t.until(`!!document.querySelector("#info-sheet #i-src > a")`, 4000), "a web address again: the button is back");
  await t.js(`closeAll()`);
  await t.until(`!document.querySelector("#info-sheet")`, 4000);

  // As it comes from the desktop: the record under the same id with a new key first, the preview after it.
  console.log("a preview made anew under the same item");
  const img = `document.querySelector('.card[data-id=${J(yt)}] img')`;
  const before = await t.js(`${img}.src`);
  await t.js(`(async () => {
    const id = ${J(yt)}, fk = window.__fk = HCrypto.newFileKey();
    await writeOps(() => HCore.call("merge.set_link", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id, fk, url: ${J(OTHER)}, title: "link-yt", preview: { width: 480, height: 270, palette: [] } }), undefined, [id]);
    await refreshLib();
  })()`);
  check(await t.until(`itemById(${J(yt)}).fk === window.__fk`, 5000), "the record has the new key");
  await wait(600);
  check(await t.js(`${img}.src === ${J(before)} && ${img}.naturalWidth > 0`), "the old picture stays while the new one is not here");
  await t.js(`(async () => {
    const draw = ${DRAW}, id = ${J(yt)};
    await L.store.blobs.put(id, "thumb", await HCrypto.sealFile(window.__fk, id, "thumb", new Uint8Array(await (await draw(120, "new")).arrayBuffer())));
    syncThumbArrived(id);
  })()`);
  check(await t.until(`${img}.src !== ${J(before)} && ${img}.naturalWidth > 0`, 10000), "the new picture shows without a reload");
}

// ------------------------------------------------------------------ the desktop's page
const chOf = (canonical) => createHash("sha256").update("gleanash:link:" + canonical).digest("base64");
const DESK_ITEMS = [
  ...CASES.map((c, n) => ({
    id: "demo0" + n, name: c.name, ext: c.link ? "url" : "png", mime: c.link ? "" : "image/png", size: c.link ? 0 : 900000, width: 480, height: 270, url: c.url, has_thumb: c.name !== "addr-only", file: !c.link,
    link: !!c.thumb, pending: c.name === "addr-only", ...(c.thumb ? { ch: chOf(c.name === "link-yt" ? "youtube:dQw4w9WgXcQ" : c.url) } : {}),
  })),
  // The address was changed, the preview is still the old one's.
  { id: "demo06", name: "link-stale", ext: "url", mime: "", size: 0, width: 480, height: 270, url: OTHER, has_thumb: true, file: false, link: true, pending: false, ch: chOf("youtube:dQw4w9WgXcQ") },
].map((x) => ({ tags: [], folders: [], annotation: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, members: [], ...x }));

const TRANSPORT = `
(() => {
  const listeners = {};
  const mock = window.__mock = { opened: [], calls: [], refuse: "" };
  const items = ${J(DESK_ITEMS)};
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, payload) => {
        if (cmd === "shell") { if (payload.op === "window") return { maximized: false, on_top: false, focused: true }; return null; }
        const env = JSON.parse(new TextDecoder().decode(payload));
        mock.calls.push(env.cmd);
        const answer = () => {
          switch (env.cmd) {
            case "status": return { state: "open", name: "내 스크랩북", demo: false };
            case "folders": return [];
            case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [["png", 3], ["url", 4]], folders: {} };
            case "info": return { device: "DESKTOP-8F3K", dir: "C:/Users/me/Pictures/내 스크랩북", hidden: 0, broken: 0, needs_key: [] };
            case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
            case "settings": return { lang: "ko", relay: "wss://relay.example.workers.dev", web_origin: "https://gleanash.example", keep_running: true, dpapi: true, remember_key: true, direct: true, autostart: false, update_auto: true };
            case "space": return { full: null, read_only: false, unsaved: false, text: "" };
            case "devices": return [];
            case "members": return [];
            case "member_state": return { me: "m1" };
            case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
            case "list": return { rev: 1, total: items.length, offset: 0, items };
            case "item": return { ...items.find((x) => x.id === env.id), original_here: true };
            case "recently_deleted": case "missing_originals": return [];
            case "update_status": return { state: "off", current: { version: "0.1.0", seq: 0 }, auto: true };
            case "plain_copies": return { now: 0, idle_ms: 900000, n: 0, pending: 0, foreign: 0, copies: [] };
            case "open_url": mock.opened.push(env.url); return null;
            default: return null;
          }
        };
        if (env.cmd === "open_url" && mock.refuse) return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: false, code: "bad_request", error: mock.refuse }));
        return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
      },
    },
    event: { listen: async (name, fn) => { (listeners[name] = listeners[name] || []).push(fn); return () => {}; } },
  };
})();
try { localStorage.setItem("lang", "ko"); } catch (_) {}
`;

async function desktop() {
  console.log("the desktop's page");
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 800, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.s("Page.bringToFront");
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= ${DESK_ITEMS.length}`, 30000))) throw new Error("the desktop layout did not draw: " + J(t.errors.concat(t.logs).slice(-4)));
  await t.js(`(async () => {
    const draw = ${DRAW};
    const urls = {};
    for (let n = 0; n < ${DESK_ITEMS.length}; n++) urls["demo0" + n] = URL.createObjectURL(await draw(n * 47, ${J(DESK_ITEMS.map((x) => x.name))}[n]));
    DS.thumb = (it) => (it.has_thumb ? urls[it.id] : null);
    DS.original = async (it) => ({ url: urls[it.id], done() {} });
    HMUI.refresh();
    for (const x of S.list) reloadThumb(x.id);
  })()`);
  await wait(600);
  await shot(t, "desk-grid");

  const menu = () => t.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((e) => e.textContent)`);
  const pick = (label) => t.js(`(() => { const b = [...document.querySelectorAll(".d-menu .mi")].find((e) => e.querySelector(".lbl").textContent === ${J(label)}); if (!b) return false; b.click(); return true; })()`);
  const opened = () => t.js(`__mock.opened.splice(0)`);
  const rightClick = (id) => t.js(`(() => { closeMenu(); S.sel = new Set(); const c = document.querySelector('.card[data-id=${J(id)}]'); const r = c.getBoundingClientRect(); c.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 20 })); return true; })()`);

  for (const [n, c] of CASES.entries()) {
    const id = "demo0" + n;
    const mark = await cardOf(t, id);
    check(mark && mark.link === c.link && mark.play === c.play, `${c.name}: card signs`, mark);

    await t.js(`(() => { S.sel = new Set([${J(id)}]); S.focus = ${J(id)}; updateSel(); renderInspector(false); return true; })()`);
    await wait(250);
    const i = await infoOf(t, "#d-insp-panel");
    check(i && i.label === (c.link ? "링크 주소" : "출처 주소"), `${c.name}: inspector, the address field's name`, i);
    const want = c.src ? [{ tag: "BUTTON", text: "원본 링크에서 보기", href: null, rel: null, target: null, url: c.url }] : [];
    check(J(i.src) === J(want) && i.links === 0, `${c.name}: inspector, ${c.src ? "원본 링크에서 보기" : "no button"}`, i);
    check(i.open === !c.link && i.exp === !c.link && !i.stale, `${c.name}: inspector, ${c.link ? "no open, no export" : "open and export"}`, i);
    if (c.name === "link-yt" || c.name === "pic-src") await shot(t, `desk-inspector-${c.name}`);
    if (c.src) {
      await t.js(`document.querySelector("#d-insp-panel .src-link").click()`);
      await wait(100);
      const o = await opened();
      check(J(o) === J([c.url]), `${c.name}: the button asks the shell to open it`, o);
    }

    await rightClick(id);
    const m = await menu();
    check(m.includes("원본 링크에서 보기") === c.src && m.includes("기본 앱으로 열기") === !c.link && m.includes("내보내기…") === !c.link && m.includes("복사"), `${c.name}: right-click menu`, m);
    if (c.name === "link-yt") await shot(t, "desk-menu-link");
    if (c.src) { await pick("원본 링크에서 보기"); await wait(100); const o = await opened(); check(J(o) === J([c.url]), `${c.name}: the menu opens it`, o); }
    await t.js(`closeMenu()`);

    await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(id)}))`);
    await t.until(`!!document.querySelector("#v-track > :nth-child(2) > *")`, 4000);
    await wait(200);
    const v = await viewerOf(t);
    if (c.link) check(v.lk === !!c.thumb && v.card === !c.thumb && J(v.slide) === J([c.url]) && v.bottom.length === 0 && v.anchors === 0, `${c.name}: viewer slide`, v);
    else check(J(v.bottom) === J(c.src ? [c.url] : []) && v.anchors === 0, `${c.name}: viewer, ${c.src ? "the button at the bottom" : "no button"}`, v);
    if (c.name === "link-yt" || c.name === "pic-src") await shot(t, `desk-viewer-${c.name}`);
    await t.js(`document.querySelector("#v-more").click()`);
    await t.until(`!!document.querySelector(".d-menu")`, 4000);
    const vm = await menu();
    check(vm.includes("기본 앱으로 열기") === !c.link && vm.includes("내보내기…") === !c.link, `${c.name}: viewer menu`, vm);
    await t.js(`closeMenu(); closeAll()`);
    await t.until(`!document.querySelector(".viewer")`, 4000);
    await wait(150);
  }

  await t.js(`(() => { S.sel = new Set(["demo06"]); updateSel(); renderInspector(false); return true; })()`);
  check(await t.until(`document.querySelector("#d-insp-panel #i-stale") && !document.querySelector("#d-insp-panel #i-stale").hidden`, 5000), "the hash is another address': a new preview is being fetched");
  await shot(t, "desk-inspector-fetching");

  await t.js(`(() => { S.sel = new Set(["demo02", "demo03"]); updateSel(); renderInspector(false); return true; })()`);
  check(!(await t.js(`!!document.querySelector("#m-export")`)), "two link items: no export");
  await t.js(`openItemMenu(200, 200)`);
  let m = await menu();
  check(!m.includes("내보내기…") && !m.includes("원본 링크에서 보기"), "…nor in their menu (and no single address to open)", m);
  await t.js(`(() => { closeMenu(); S.sel = new Set(["demo00", "demo02"]); updateSel(); renderInspector(false); openItemMenu(200, 200); return true; })()`);
  m = await menu();
  check((await t.js(`!!document.querySelector("#m-export")`)) && m.includes("내보내기…"), "a picture among them: export", m);

  await t.js(`(() => { closeMenu(); __mock.refuse = "웹 주소가 아닙니다"; S.sel = new Set(["demo00"]); updateSel(); renderInspector(false); document.querySelector("#d-insp-panel .src-link").click(); return true; })()`);
  check(await t.until(`(document.querySelector("#toast.show") || {}).textContent === "웹 주소가 아닙니다"`, 4000), "what the shell refuses is said");
}

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  await phone();
  await desktop();
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all passed");
process.exit(fails ? 1 : 0);
