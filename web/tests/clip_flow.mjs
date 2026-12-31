// "＋클립": making a clip of a video from the AB loop's range, the viewer going to it, and back to the original
// (S5 / S6, C4), in real headless Edge with the app as deployed (the phone's / PWA's
// path: core.wasm in the page). Input goes in through CDP, so clicks are real events.
//  1. the button is in the bar's slot only while the loop is narrower than the whole video, and not on a trashed video
//  2. a press makes one clip record (original id, span in ms, the first frame of the span as its own preview, name, hash),
//     the viewer slides to it (placed right after the original in the viewer's list, which stays so when the list is
//     asked again), the toast has [원본으로]; the clip plays only [a, b] (times from 0, the whole span repeats)
//  3. the same span again: no new record, the viewer goes to the clip that is there, with a toast that says so
//  4. a clip of a clip is a clip of the real original (times on the original's timeline)
//  5. [원본으로] (toast, the pill, the ⋯ menu) opens the original with its range set to the clip's A and B
//  6. the data source answered as the desktop's does (a promise for `originalOf`): the same flow
//  7. a clip whose original is gone says so
//  8. (run before 7) the camera button: the frame on screen becomes a picture of its own (pixels, name, folder, tag), the same
//     frame twice is one picture, [보기] opens it, a frame of a playing clip, and it outlives the video
//  Screenshots (the evidence of the task): `--shots=<dir>`.
//
//   node web/tests/clip_flow.mjs [browser.exe] [--shots=dir]
// Needs ffmpeg for the test video (the steps are skipped without it).
import { spawnSync, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PW = "clip flow password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-clip-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }

let haveVideo = true;
try {
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "12",
    "-c:v", "libx264", "-preset", "veryfast", "-g", "30", "-pix_fmt", "yuv420p", "-b:v", "3M", "-c:a", "aac", "-movflags", "+faststart", path.join(OUT, "clip.mp4")]);
} catch (_) { haveVideo = false; console.log("  (no ffmpeg: the video steps are skipped)"); }

const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base });
try {
  const a = await br.tab();
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "클립"; document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#pw2").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  check(await a.until(`!!navigator.serviceWorker.controller`, 30000), "the service worker controls the page");

  if (haveVideo) {
    const shot = async (name) => {
      if (!SHOTS) return;
      const r = await a.s("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
    };
    const ids = await a.js(`(async () => {
      const vb = await (await fetch("/clip.mp4")).blob();
      const vf = new File([vb], "dance_ref.mp4", { type: "video/mp4" });
      const vid = await addLocalFile(vf, {}, await makePreview(vf));
      const c = document.createElement("canvas"); c.width = 64; c.height = 48; const g = c.getContext("2d"); g.fillStyle = "#c33"; g.fillRect(0, 0, 64, 48);
      const pb = await new Promise((r) => c.toBlob(r, "image/png"));
      const pic = await addLocalFile(new File([pb], "pic.png", { type: "image/png" }), {}, null);
      await refreshLib();
      return { vid, pic };
    })()`);
    check(ids && typeof ids.vid === "string", "a video and a picture added", ids);
    const VID = JSON.stringify(ids.vid);
    await a.js(`localStorage.removeItem("vloop"); true`); // (videos start muted: a play needs no activation)

    const center = async (sel) => a.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2, w: r.width, h: r.height }; })()`);
    const mouse = (type, x, y) => a.s("Input.dispatchMouseEvent", { type, x, y, button: type === "mouseMoved" ? "none" : "left", clickCount: 1 });
    const clickSel = async (sel) => { const c = await center(sel); await mouse("mouseMoved", c.x, c.y); await mouse("mousePressed", c.x, c.y); await mouse("mouseReleased", c.x, c.y); return c; };
    const V = `document.querySelector(".viewer .slide:nth-child(2) video[data-orig]")`;
    const BAR = `document.querySelector(".viewer .slide:nth-child(2) .vbar")`;
    const P = `${BAR}.player`;
    const L = () => a.js(`${P}.getLoop()`);
    const near = (x, y, tol) => typeof x === "number" && Math.abs(x - y) <= tol;
    const viewerId = () => a.js(`document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id`);
    const barReady = (id) => a.until(`(() => { const v = ${V}, b = ${BAR}; return document.querySelector(".viewer").dataset.id === ${JSON.stringify(id)} && v && v.readyState >= 2 && b && !b.hidden && !!b.player; })()`, 30000);
    const clips = () => a.js(`S.lib.items.filter((i) => i.clip).map((i) => ({ id: i.id, name: i.name, clip: i.clip, ch: i.ch, has_thumb: i.has_thumb, size: i.size, ext: i.ext, tags: i.tags }))`);
    const openAt = async (id) => { await a.js(`openViewer(S.list.findIndex((x) => x.id === ${JSON.stringify(id)}))`); return barReady(id); };
    const closeViewer = async () => { await a.js(`document.querySelector("#v-back") && document.querySelector("#v-back").click()`); await wait(400); };
    const sample = (ms) => a.js(`new Promise((res) => { const v = ${V}; const out = []; const t0 = performance.now(); const id = setInterval(() => { out.push(v.currentTime); if (performance.now() - t0 > ${ms}) { clearInterval(id); res(out); } }, 15); })`);
    const laps = (xs) => xs.filter((x, i) => i && xs[i - 1] - x > 1).length;
    const listIds = () => a.js(`S.list.map((x) => x.id)`);
    const pressClip = async () => { await clickSel(".viewer .slide:nth-child(2) .vb-addclip"); };
    const dumpClip = () => a.js(`(() => { const b = document.querySelector(".viewer .vb-addclip"); return b && { on: !!b.closest(".vb-cap.on"), rect: b.getBoundingClientRect().width }; })()`);

    // ---------------------------------------------------------------- 1. the button
    console.log("1: the button");
    check(await openAt(ids.vid), "the video opens in the viewer");
    check(await a.js(`!!document.querySelector(".viewer .vb-clip .vb-addclip") && !document.querySelector(".viewer .vb-cap").classList.contains("on")`), "the button is in the bar's capsule, which is hidden while the range is the whole video");
    await a.js(`${P}.setLoop(3000, 8000); true`);
    check(await a.js(`(() => { const b = document.querySelector(".viewer .vb-clip .vb-addclip"), r = b.getBoundingClientRect(); return !!b.closest(".vb-cap.on") && r.width >= 44 && r.height >= 44; })()`), "a narrower range shows it (44 px at least)", await dumpClip());
    await a.js(`${P}.setLoopOn(false); true`);
    check(await a.js(`!document.querySelector(".viewer .vb-cap").classList.contains("on")`), "…and the loop off hides it");
    await a.js(`${P}.setLoopOn(true); true`);
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    await wait(300);
    await shot("1-add-clip-button-wide");
    await a.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 780, deviceScaleFactor: 2, mobile: false });
    await wait(300);
    check(await a.js(`getComputedStyle(document.querySelector(".viewer .vb-addclip .vb-lbl")).display === "none" && document.querySelector(".viewer .vb-addclip").getBoundingClientRect().width >= 44`), "on a phone's width it is the icon only (and still 44 px)");
    await shot("6-phone-width-add-clip-button");
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    await closeViewer();
    // a trashed video has no button
    await a.js(`DS.edit([${VID}], { trash: true }).then(() => refreshLib()).then(() => true)`);
    await a.js(`S.list = [DS.get(${VID})]; openViewer(0); true`);
    check(await barReady(ids.vid), "a video in the trash opens");
    await a.js(`${P}.setLoop(3000, 8000); true`);
    check(await a.js(`!document.querySelector(".viewer .vb-addclip, .viewer .vb-frame")`), "…it has no add-clip button and no camera button");
    await closeViewer();
    await a.js(`DS.edit([${VID}], { trash: false }).then(() => refreshLib()).then(() => true)`);
    await a.js(`refresh(); true`);
    await wait(300);

    // ---------------------------------------------------------------- 2. make a clip
    console.log("2: make a clip");
    check(await openAt(ids.vid), "the video opens again");
    check(await a.js(`${P}.getLoop().a === 3000`), "(its range is still there: 0:03–0:08)", await L());
    const before = await listIds();
    await pressClip();
    check(await a.until(`S.lib.items.some((i) => i.clip)`, 20000), "one clip record is written");
    const cl = await clips();
    check(cl.length === 1 && cl[0].clip.src === ids.vid && cl[0].clip.a === 3000 && cl[0].clip.b === 8000 && cl[0].size === 0 && cl[0].ext === "mp4", "…of this video, the span 3000–8000 ms, no original of its own", cl);
    check(cl[0].has_thumb === true && cl[0].name === "dance_ref 0:03–0:08" && !!cl[0].ch && !!cl[0].clip.sch, "…with its own preview, the name and the hashes", cl[0]);
    const CID = cl[0].id;
    check(await a.until(`document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${JSON.stringify(CID)}`, 10000), "the viewer slides to the clip");
    const after = await listIds();
    const oi = after.indexOf(ids.vid);
    check(oi >= 0 && after[oi + 1] === CID && after.length === before.length + 1, "the clip is right after the original in the viewer's list", { before, after });
    await wait(300);
    check(await a.js(`(() => { const t = document.querySelector("#toast"); return !!t && t.classList.contains("show") && !!t.querySelector(".tact") && /클립을 추가/.test(t.textContent); })()`), "the toast says it and has [원본으로]");
    check(await a.js(`(() => { const p = document.querySelector("#v-orig"); return !p.hidden && /dance_ref/.test(p.textContent); })()`), "the pill names the original");
    check(await barReady(CID), "the clip's bar is up");
    await shot("2-clip-opened-with-toast");
    // the original still arriving while the clip plays: the progress strip (as earlyPlay leaves it) is under the pill, not on it
    await a.js(`(() => { const x = document.createElement("div"); x.className = "vstate strip"; x.id = "t-strip"; x.dataset.state = "fetching"; x.innerHTML = viewerFetchHtml(DS.get(${VID}), { done: 3e8, total: 7e8 }); document.querySelector(".viewer .slide:nth-child(2)").appendChild(x); return true; })()`);
    for (const [name, w, h, cls] of [["phone", 390, 780, ""], ["installed iOS app", 390, 780, "ios-app"], ["desktop", 1100, 700, "desk"]]) {
      await a.s("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false });
      if (cls) await a.js(`document.documentElement.classList.add("${cls}"); true`);
      await wait(300);
      const g = await a.js(`(() => { const r = (s) => document.querySelector(s).getBoundingClientRect(); return { pill: r("#v-orig").bottom, strip: r("#t-strip").top }; })()`);
      check(g && g.strip >= g.pill + 4, `${name}: the transfer strip is under the clip's pill`, g);
      await shot("8-strip-under-pill-" + (cls || "phone"));
      if (cls) await a.js(`document.documentElement.classList.remove("${cls}"); true`);
    }
    await a.js(`document.querySelector("#t-strip").remove(); true`);
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    await wait(300);
    // its preview is the frame at A (3.0 s): nearer to that frame of the original than to the ones before and after
    const fr = await a.js(`(async () => {
      const cl = S.lib.items.find((i) => i.clip && i.clip.a === 3000 && i.clip.b === 8000);
      const o = await DS.streamOriginal(DS.get(${VID}));
      const v = document.createElement("video"); v.muted = true; v.crossOrigin = "anonymous"; v.src = o.url;
      await mediaOnce(v, ["loadedmetadata"], 20000);
      const px = (src) => { const c = document.createElement("canvas"); c.width = 32; c.height = 18; const g = c.getContext("2d"); g.drawImage(src, 0, 0, 32, 18); return g.getImageData(0, 0, 32, 18).data; };
      const im = new Image(); im.src = await DS.thumb(cl, "t"); await im.decode();
      const pt = px(im), out = {};
      for (const t of [1.2, 2.0, 3.0, 4.0, 8.0]) { const pf = px(await grabFrame(v, t)); let d = 0; for (let i = 0; i < pt.length; i++) d += Math.abs(pt[i] - pf[i]); out[t] = Math.round(d / pt.length * 10) / 10; }
      v.removeAttribute("src"); v.load(); o.done();
      return out;
    })()`);
    const best = Object.entries(fr || {}).sort((x, y) => x[1] - y[1])[0];
    check(best && best[0] === "3" && fr["3"] < fr["2"] && fr["3"] < fr["4"], "the clip's preview is the frame at A (3.0 s), not one of the neighbours", fr);
    // the list asked again keeps the clip next to its original and the viewer where it is
    await a.js(`LM.load(); true`);
    await wait(500);
    const again = await listIds();
    check(again.indexOf(CID) === again.indexOf(ids.vid) + 1 && (await viewerId()) === CID, "the list asked again: the clip is still next to its original", again);

    // ---------------------------------------------------------------- the clip plays only its span
    console.log("   the clip plays its span");
    check(await a.until(`!${V}.paused`, 15000), "the clip plays by itself (the viewer came here playing)", await a.js(`${V}.paused`));
    const st = await L();
    check(st.dur === 5000 && st.a === 0 && st.b === 5000 && !st.narrow && st.on, "its bar counts the span: 0:00–0:05, the whole of it", st);
    check(await a.js(`${BAR}.querySelector(".vb-dur").textContent === "0:05" && ${P}.origin === 3000 && ${V}.loop === false`), "…the length shows 0:05 (the player, not the browser, repeats it)");
    const xs = await sample(6500);
    check(Math.min(...xs.slice(2)) > 2.9 && Math.max(...xs) < 8.05, "the video stays inside 3.0–8.0 s of the file", { min: Math.min(...xs), max: Math.max(...xs) });
    check(laps(xs) >= 1, "…and starts over at the start of the span (a lap in 6.5 s)", laps(xs));
    const cur = await a.js(`${BAR}.querySelector(".vb-cur").textContent`);
    check(/^0:0[0-4]$/.test(cur), "the time on the bar is the clip's (0 to 5 s)", cur);
    await shot("3-clip-playing");
    // a click on the scrub bar stays in the span
    await a.js(`${V}.pause(); true`);
    const tr = await center(".viewer .slide:nth-child(2) .vb-track"), sc = await center(".viewer .slide:nth-child(2) .vb-scrub");
    const tl = await a.js(`(() => { const r = ${BAR}.querySelector(".vb-track").getBoundingClientRect(); return { l: r.left, w: r.width }; })()`);
    await mouse("mouseMoved", tl.l + tl.w * 0.5, sc.y); await mouse("mousePressed", tl.l + tl.w * 0.5, sc.y); await mouse("mouseReleased", tl.l + tl.w * 0.5, sc.y);
    await a.until(`!${V}.seeking`, 5000);
    check(near(await a.js(`${V}.currentTime`), 5.5, 0.3), "a click in the middle of the clip's bar goes to 0:02.5 of it (5.5 s of the file)", await a.js(`${V}.currentTime`));
    // the loop off: it ends at its end
    await a.js(`${P}.setLoopOn(false); ${V}.currentTime = 7.0; ${V}.play(); true`);
    check(await a.until(`${V}.paused`, 5000), "with the loop off the clip stops at its end");
    check(await a.js(`${V}.currentTime < 8.1 && ${V}.currentTime > 7.7`), "…at 8.0 s of the file", await a.js(`${V}.currentTime`));
    await a.js(`${P}.setLoopOn(true); true`);

    // ---------------------------------------------------------------- 4. a clip of a clip
    console.log("4: a clip of a clip");
    const scrubBox = () => a.js(`(() => { const r = ${BAR}.querySelector(".vb-scrub").getBoundingClientRect(); return [r.left, r.width]; })()`);
    const whole = await scrubBox();
    await a.js(`${P}.setLoop(1000, 3000); true`);
    check(await a.js(`document.querySelector(".viewer .vb-cap").classList.contains("on")`), "narrowing the clip's bar shows the button again");
    check(JSON.stringify(await scrubBox()) === JSON.stringify(whole), "…and the clip's scrub bar keeps its width", { whole, narrow: await scrubBox() });
    await pressClip();
    check(await a.until(`S.lib.items.filter((i) => i.clip).length === 2`, 20000), "a second clip record is written");
    const cl2 = (await clips()).find((c) => c.id !== CID);
    check(cl2 && cl2.clip.src === ids.vid && cl2.clip.a === 4000 && cl2.clip.b === 6000 && cl2.clip.sch === cl[0].clip.sch, "…it names the real original, times on the original's timeline (4000–6000)", cl2);
    const CID2 = cl2.id;
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${JSON.stringify(CID2)}`, 10000), "the viewer is on it");
    const l3 = await listIds();
    check(l3.indexOf(CID2) === l3.indexOf(CID) + 1, "…right after the clip it was made in", l3);
    await barReady(CID2);
    check((await L()).dur === 2000 && (await a.js(`${P}.origin`)) === 4000, "its bar is 0:02 long, from 4.0 s of the file");

    // ---------------------------------------------------------------- 3. the same span again
    console.log("3: the same span again");
    await a.js(`${P}.setLoop(0, 1000); true`);
    await pressClip();
    await wait(1500);
    check((await clips()).length === 3, "a third span makes a third record (control)", (await clips()).length);
    const CID3 = (await clips()).find((c) => c.id !== CID && c.id !== CID2).id;
    await barReady(CID3);
    // go to the original through the toast and make clip 1's span again
    await a.js(`document.querySelector("#toast .tact").click(); true`);
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${JSON.stringify(ids.vid)}`, 10000), "[원본으로] opens the original");
    await barReady(ids.vid);
    const o1 = await L();
    check(o1.on && o1.a === 4000 && o1.b === 4000 + 1000 && o1.narrow, "…with its range set to the clip's A and B (4.0–5.0 s)", o1);
    check(await a.until(`!${V}.paused && ${V}.currentTime >= 3.9 && ${V}.currentTime < 5.1`, 10000), "…and it plays by itself, inside that range", await a.js(`[${V}.paused, ${V}.currentTime]`));
    await shot("4-original-with-range");
    await a.js(`${P}.setLoop(3000, 8000); true`);
    await pressClip();
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${JSON.stringify(CID)}`, 15000), "the same span again goes to the clip that is there");
    check((await clips()).length === 3, "…no new record", (await clips()).length);
    await wait(300);
    check(await a.js(`/이미 같은 클립/.test(document.querySelector("#toast").textContent)`), "…and the toast says it was there");
    const l4 = await listIds();
    check(l4.indexOf(CID) === l4.indexOf(ids.vid) + 1 && l4.filter((x) => x === CID).length === 1, "…next to the original, once in the list", l4);

    // ---------------------------------------------------------------- 5. back to the original: the pill, the menu
    console.log("5: back to the original");
    await barReady(CID);
    await clickSel("#v-orig");
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${JSON.stringify(ids.vid)}`, 10000), "the pill opens the original");
    await barReady(ids.vid);
    const o2 = await L();
    check(o2.a === 3000 && o2.b === 8000, "…the range is the clip's (3.0–8.0 s)", o2);
    await a.js(`${P}.resetLoop(); true`);
    // a clip opened from the grid, and the ⋯ menu's "원본 열기"
    await closeViewer();
    check(await openAt(CID2), "a clip opened from the grid");
    check(await a.js(`(() => { const p = document.querySelector("#v-orig"); return !p.hidden && /dance_ref/.test(p.textContent); })()`), "…its pill names the original");
    await clickSel("#v-more");
    await wait(450);
    check(await a.js(`!!document.querySelector("#v-orig2")`), "the ⋯ menu has the original");
    await clickSel("#v-orig2");
    check(await a.until(`document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${JSON.stringify(ids.vid)}`, 10000), "…and it opens the original");
    await barReady(ids.vid);
    const o3 = await L();
    check(o3.a === 4000 && o3.b === 6000, "…with the range of that clip (4.0–6.0 s)", o3);
    const l5 = await listIds();
    check(l5.filter((x) => x === ids.vid).length === 1, "(the original is in the list once)", l5);
    await closeViewer();

    // ---------------------------------------------------------------- the grid
    console.log("   the grid");
    await a.js(`S.view = "all"; S.sort = "added"; refresh(); document.querySelector("#toast") && document.querySelector("#toast").classList.remove("show"); true`);
    await a.js(`refresh(); true`);
    await wait(1200);
    await a.until(`document.querySelectorAll("#content .card, #content .tile, #content [data-id]").length >= 4`, 5000);
    await a.js(`(() => { const e = document.querySelector("#content"); e && e.scrollTo && e.scrollTo(0, 0); return true; })()`);
    await shot("5-library-grid");
    const thumb = await a.js(`(async () => { const c = S.lib.items.find((i) => i.clip); const u = await DS.thumb(c, "t"); if (!u) return null; const im = new Image(); im.src = u; try { await im.decode(); } catch (_) { return { size: 0 }; } return { size: im.naturalWidth * im.naturalHeight, w: im.naturalWidth, h: im.naturalHeight }; })()`);
    check(thumb && thumb.size > 500 && thumb.w <= 640, "a clip card has a preview picture", thumb);

    // ---------------------------------------------------------------- 6. the data source answers as the desktop's does
    console.log("6: a data source that answers later (the desktop's)");
    await a.js(`(() => { const o = DS.originalOf; window.__origOf = o; DS.originalOf = (it) => new Promise((r) => setTimeout(() => r(o(it)), 150)); return true; })()`);
    check(await openAt(CID), "a clip opens");
    check(await a.until(`document.querySelector("#v-orig").textContent.includes("dance_ref")`, 5000), "the pill names the original after the answer comes");
    check(await a.until(`${V}.src && ${V}.src.includes("/__orig/")`, 10000), "the clip plays the original's file once the original is known");
    await a.js(`${P}.setLoop(2000, 4000); true`);
    await pressClip();
    await a.until(`S.lib.items.filter((i) => i.clip).length === 4`, 20000);
    check((await clips()).some((c) => c.clip.a === 5000 && c.clip.b === 7000), "the flow works with it as well (a clip of the clip's 2–4 s: 5000–7000 of the file)", await clips());
    await closeViewer();
    await a.js(`DS.originalOf = window.__origOf; true`);

    // ---------------------------------------------------------------- 8. the frame on screen as a picture of its own
    console.log("8: the camera button");
    const pics = () => a.js(`S.lib.items.filter((i) => i.ext === "png" && i.id !== ${JSON.stringify(ids.pic)}).map((i) => ({ id: i.id, name: i.name, mime: i.mime, w: i.width, h: i.height, thumb: i.has_thumb, clip: !!i.clip, file: !!i.file, tags: i.tags, folders: i.folders, size: i.size }))`);
    const pressFrame = () => clickSel(".viewer .slide:nth-child(2) .vb-frame");
    const FID = await a.js(`(async () => { const f = await DS.createFolder("Dance", null); await DS.edit([${VID}], { add_tags: ["pose"], add_folders: [f.id] }); await refreshLib(); return f.id; })()`);
    check(await openAt(ids.vid), "the video opens");
    await a.js(`${P}.resetLoop(); ${V}.pause(); ${V}.currentTime = 5.0; true`);
    await a.until(`!${V}.seeking && ${V}.currentTime === 5`, 5000);
    check(await a.js(`(() => { const r = ${BAR}.querySelector(".vb-frame").getBoundingClientRect(); return r.width >= 44 && r.height >= 44; })()`), "the button is there with the whole video in range (44 px)");
    await shot("9-frame-button");
    const seenPx = await a.js(`(() => { const v = ${V}, c = document.createElement("canvas"); c.width = v.videoWidth; c.height = v.videoHeight; const g = c.getContext("2d"); g.drawImage(v, 0, 0); window.__seen = g.getImageData(0, 0, c.width, c.height).data; return __seen.length; })()`);
    await pressFrame();
    await a.until(`S.lib.items.some((i) => i.ext === "png" && i.id !== ${JSON.stringify(ids.pic)})`, 20000);
    let fr8 = await pics();
    check(fr8.length === 1 && fr8[0].name === "dance_ref 0:05.0" && fr8[0].mime === "image/png" && fr8[0].w === 640 && fr8[0].h === 360 && fr8[0].thumb && fr8[0].file && !fr8[0].clip && fr8[0].size > 0, "a press makes one ordinary picture at the video's size, with an original of its own", fr8);
    check(fr8[0] && JSON.stringify(fr8[0].tags) === '["pose"]' && JSON.stringify(fr8[0].folders) === JSON.stringify([FID]), "…in the video's folder, with its tag", fr8);
    const PID = JSON.stringify(fr8[0].id);
    const diff = await a.js(`(async () => { const b = await createImageBitmap(await DS.heldPicture(DS.get(${PID}))); const c = document.createElement("canvas"); c.width = b.width; c.height = b.height; const g = c.getContext("2d"); g.drawImage(b, 0, 0); const d = g.getImageData(0, 0, c.width, c.height).data; let n = 0; for (let i = 0; i < d.length; i++) n = Math.max(n, Math.abs(d[i] - __seen[i])); return { n, len: d.length }; })()`);
    check(diff && diff.len === seenPx && diff.n === 0, "…its pixels are the frame that was on screen", diff);
    check((await viewerId()) === ids.vid && await a.js(`/프레임을 이미지로/.test(document.querySelector("#toast").textContent)`), "the viewer stays on the video and the toast says it");
    await shot("10-frame-saved");
    await a.until(`!${BAR}.querySelector(".vb-frame").disabled`, 5000);
    await pressFrame();
    check(await a.until(`/이미 저장한/.test(document.querySelector("#toast").textContent)`, 10000) && (await pics()).length === 1, "the same frame again: no new record, the toast says so");
    await a.js(`document.querySelector("#toast .tact").click(); true`);
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${PID} && !!document.querySelector(".viewer .slide:nth-child(2) img")`, 10000), "[보기] goes to the picture");
    await closeViewer();
    // while it plays, on a clip: the name is the original's, the time the file's
    check(await openAt(CID), "a clip opens");
    await a.until(`!${V}.paused && ${V}.currentTime > 3.2`, 10000);
    await pressFrame();
    await a.until(`S.lib.items.filter((i) => i.ext === "png").length === 3`, 20000);
    fr8 = (await pics()).filter((x) => JSON.stringify(x.id) !== PID);
    check(fr8.length === 1 && /^dance_ref 0:0[3-8]\.\d$/.test(fr8[0].name) && !fr8[0].clip, "a frame of a playing clip is named by the original and the file's time", fr8);
    check(await a.js(`!${V}.paused`), "…and the clip plays on");
    await a.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 780, deviceScaleFactor: 2, mobile: false });
    await wait(1500);
    await shot("11-frame-button-phone");
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    await closeViewer();

    // ---------------------------------------------------------------- 7. the original is gone
    console.log("7: the original is gone");
    await a.js(`DS.deleteForever([${VID}]).then(() => true)`);
    await wait(500);
    await a.js(`S.view = "all"; refresh(); true`);
    await wait(400);
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${JSON.stringify(CID)})); true`);
    check(await a.until(`!!document.querySelector(".viewer .vstate[data-state=gone]")`, 10000), "a clip whose original is deleted says so");
    check(await a.js(`!document.querySelector(".viewer .vbar") && /삭제/.test(document.querySelector(".viewer .vstate").textContent)`), "…with no player");
    check(await a.js(`/원본이 삭제됨/.test(document.querySelector("#v-orig").textContent) && document.querySelector("#v-orig").disabled`), "…and the pill says the original is deleted");
    await shot("7-original-gone");
    check(await a.js(`DS.heldPicture(DS.get(${PID})).then((b) => !!b && b.size > 0)`), "the saved frame is still whole without the video");
    await closeViewer();

    const csp = await a.js("JSON.stringify(window.__csp || [])");
    check(csp === "[]" && !a.errors.length, "no script errors or CSP violations", { csp, errors: a.errors });
  }
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "clip_flow: all passed");
process.exit(fails ? 1 : 0);
