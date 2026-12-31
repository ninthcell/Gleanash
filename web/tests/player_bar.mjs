// The viewer's video player bar (web/js/4c-player.js), in real headless Edge
// with the app as deployed. Input goes in through CDP (Input.dispatch*), so clicks, drags and taps are real events:
//  1. a video in the viewer has the app's bar and no browser controls; every target is 44 px or more
//  2. play / pause (button, a mouse click on the video), the time and the length, a click on the scrub bar moves, a
//     drag scrubs (the video pauses while dragging and goes on after, when it was playing), mute
//  3. the bar hides after 3 s of a playing video and a mouse move brings it back; a touch tap on the video shows / hides it
//     3b. a phone: play / pause in the middle of the video and full screen above the bar's right end, one row of
//     buttons with a narrowed range, nothing drawn under the handles, a tap beside the picture shows / hides the overlay
//  4. a video that is still arriving (the file written piece by piece, `DS.fetchOriginal` stood in for) has a working bar
//     too, and goes on working with the same URL once the file is stored; the loaded part is drawn on the scrub bar
//  5. the desktop's Space (the viewer made a "desktop" one for this): plays / pauses a video, closes a picture; no full screen button
//     5b. the desktop viewer's controls (top row, bar; video, audio, picture) hide with the pointer away from the
//     window's edges, also when paused, and come back at them; a key shows the bar alone for a moment
//  6. the AB loop (C2): the loop toggle (on by default, kept on the device), the A / B
//     handles dragged by mouse and by touch (the video shows the handle's frame, the 0.1 s bubble, A < B and 0.5 s at least,
//     a second tap puts a handle back), the video going back to A after B (and from outside the range at Play), the reset button
//     and the empty slot for C4's clip button, the range kept per item for this run, the desktop keys I / O / L / Backspace /
//     , / . / Shift+arrows
//     6b. the speed: the button, the strip of six, Esc / a press outside / a hidden bar close it, the keys < >
//     and their bubble, the speed kept per item for this run, the loop at 2× and 0.5×; on a phone (3b) the strip is as wide
//     as the bar and the buttons stay one row
//     6c. the ruler: its steps (the table of §14.2), a press on a handle or the bar brings it with the exact
//     time after 150 ms or a 4 px move, a short click and a double tap on a handle do not, no callout, a clip's own times
//     …and the zoom: a rest of 500 ms zooms to 0.1 s a px around what is held, which does not move; the ends
//     of the zoomed bar flow; what is out of view hides; letting go goes back; a finger, a short video, reduced motion
//  7. how long the jump from B back to A takes on a short- and a long-keyframe-interval clip (printed, not asserted: §8)
//  8. the scrub bar's box does not depend on the range or the loop, a handle dragged across the end of the bar does
//     not flip the state back and forth, and the capsule with ↺ and add clip: beside the bar, or above its right end;
//     the capsule, the full screen button and the source link are never drawn together with the ruler
//  Screenshots (B held and zoomed on a 10 minute video, a wide window and a phone): `--shots=<dir>`.
//
//   node web/tests/player_bar.mjs [browser.exe] [--shots=dir]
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
const PW = "player bar password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-pbar-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }

const SECS = 12;
let haveVideo = true;
try {
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", String(SECS),
    "-c:v", "libx264", "-preset", "veryfast", "-g", "30", "-pix_fmt", "yuv420p", "-b:v", "3M", "-c:a", "aac", "-movflags", "+faststart", path.join(OUT, "clip.mp4")]);
  // the same length with one keyframe only (a screen recording's kind): a jump back into the middle decodes from the start
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30", "-t", String(SECS),
    "-c:v", "libx264", "-preset", "veryfast", "-g", "360", "-keyint_min", "360", "-sc_threshold", "0", "-pix_fmt", "yuv420p", "-b:v", "3M", "-an", "-movflags", "+faststart", path.join(OUT, "long.mp4")]);
  // ten minutes, small (the ruler's labels are minutes)
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=5", "-t", "600",
    "-c:v", "libx264", "-preset", "ultrafast", "-g", "50", "-pix_fmt", "yuv420p", "-an", "-movflags", "+faststart", path.join(OUT, "ten.mp4")]);
} catch (_) { haveVideo = false; console.log("  (no ffmpeg: the video steps are skipped)"); }

const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base });
try {
  const a = await br.tab();
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "플레이어"; document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#pw2").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  // (step 4 streams through it; when it does not come, what became of its registration is printed)
  check(await a.until(`!!navigator.serviceWorker.controller`, 30000), "the service worker controls the page",
    await a.js(`navigator.serviceWorker.getRegistration().then((r) => (r ? { installing: r.installing && r.installing.state, waiting: r.waiting && r.waiting.state, active: r.active && r.active.state } : "no registration"))`));

  if (haveVideo) {
    const ids = await a.js(`(async () => {
      const vb = await (await fetch("/clip.mp4")).blob();
      const vid = await addLocalFile(new File([vb], "clip.mp4", { type: "video/mp4" }), {}, null);
      const lb = await (await fetch("/long.mp4")).blob();
      const lng = await addLocalFile(new File([lb], "long.mp4", { type: "video/mp4" }), {}, null);
      const c = document.createElement("canvas"); c.width = 64; c.height = 48; const g = c.getContext("2d"); g.fillStyle = "#c33"; g.fillRect(0, 0, 64, 48);
      const pb = await new Promise((r) => c.toBlob(r, "image/png"));
      const pic = await addLocalFile(new File([pb], "pic.png", { type: "image/png" }), {}, null);
      await refreshLib();
      return { vid, pic, lng };
    })()`);
    check(ids && typeof ids.vid === "string" && typeof ids.pic === "string" && typeof ids.lng === "string", "videos and a picture added", ids);
    const VID = JSON.stringify(ids.vid), PIC = JSON.stringify(ids.pic), LNG = JSON.stringify(ids.lng);

    // ---- input through CDP
    const center = async (sel) => a.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2, l: r.left, t: r.top, w: r.width, h: r.height }; })()`);
    const mouse = (type, x, y, extra = {}) => a.s("Input.dispatchMouseEvent", { type, x, y, button: type === "mouseMoved" ? "none" : "left", clickCount: 1, ...extra });
    const click = async (x, y) => { await mouse("mouseMoved", x, y); await mouse("mousePressed", x, y); await mouse("mouseReleased", x, y); };
    const clickSel = async (sel) => { const c = await center(sel); await click(c.x, c.y); return c; };
    /** The place on the scrub bar at fraction f (0..1): where the track is drawn. */
    const at = async (f) => { const t = await center(".viewer .vb-track"); const s = await center(".viewer .vb-scrub"); return { x: t.l + t.w * f, y: s.y }; };
    const V = `document.querySelector(".viewer .slide:nth-child(2) video[data-orig]")`;
    const BAR = `document.querySelector(".viewer .slide:nth-child(2) .vbar")`;
    const state = () => a.js(`(() => { const v = ${V}, b = ${BAR}; return v && b && { paused: v.paused, t: v.currentTime, d: v.duration, muted: v.muted, on: b.classList.contains("on"), hidden: b.hidden, op: getComputedStyle(b).opacity, cur: b.querySelector(".vb-cur").textContent, dur: b.querySelector(".vb-dur").textContent, knob: parseFloat(b.querySelector(".vb-knob").style.left), seeking: v.seeking, err: v.error && v.error.code }; })()`);
    // A video plays by itself when it is shown. The steps below start from a video paused at 0, with the sound on.
    const openVideo = async (id = VID) => {
      await a.js(`openViewer(S.list.findIndex((x) => x.id === ${id}))`);
      if (!(await a.until(`(() => { const v = ${V}; return v && v.readyState >= 2 && !${BAR}.hidden && !v.paused; })()`, 30000))) return false;
      await a.js(`(() => { const v = ${V}; v.pause(); v.currentTime = 0; v.muted = false; return true; })()`);
      return a.until(`!${V}.seeking && ${BAR}.querySelector(".vb-cur").textContent === "0:00"`, 5000);
    };
    const closeViewer = async () => { await a.js(`document.querySelector("#v-back") && document.querySelector("#v-back").click()`); await wait(400); };

    // ---------------------------------------------------------------- 1. the bar replaces the browser's controls
    console.log("1: the bar");
    // Videos start muted until the sound is turned on, and that choice is kept on the device. (No tap has reached the page yet.)
    const shownPlaying = async () => {
      await a.js(`openViewer(S.list.findIndex((x) => x.id === ${VID}))`);
      return a.until(`(() => { const v = ${V}; return v && !v.paused && v.currentTime > 0.3; })()`, 30000);
    };
    const sound = () => a.js(`(() => ({ muted: ${V}.muted, kept: localStorage.getItem("vmuted"), active: navigator.userActivation.hasBeenActive }))()`);
    check(await shownPlaying(), "the video plays by itself when it is opened", await state());
    let snd = await sound();
    check(snd && snd.muted === true && snd.kept === null, "…muted by default", snd);
    await closeViewer();
    // the sound turned on before, but no tap yet in this page: the browser refuses sound, as a phone may
    await a.js(`localStorage.setItem("vmuted", "0"); true`);
    check(await shownPlaying(), "with the sound on and no tap yet it still plays", await state());
    snd = await sound();
    check(snd && snd.kept === "0" && (snd.active || snd.muted === true), "…muted if the browser refuses sound, and the choice is not changed", snd);
    await closeViewer();
    await a.js(`localStorage.removeItem("vmuted"); true`);
    await click(5, 5); // (a tap: the page's own corner)
    check(await shownPlaying() && (await sound()).muted === true, "after a tap the default is still muted", await sound());
    await clickSel(".viewer .vb-mute");
    check(await a.until(`!${V}.muted && localStorage.getItem("vmuted") === "0"`, 3000), "the mute button turns the sound on, and that is kept", await sound());
    await closeViewer();
    check(await shownPlaying() && (await sound()).muted === false, "the next time it plays with sound", await sound());
    await clickSel(".viewer .vb-mute");
    check(await a.until(`${V}.muted && localStorage.getItem("vmuted") === "1"`, 3000), "muting is kept the same way", await sound());
    await closeViewer();
    check(await shownPlaying() && (await sound()).muted === true, "…and the next one is muted", await sound());
    await closeViewer();
    check(await openVideo(), "the viewer opens the video and the bar is there");
    const s0 = await state();
    check(s0 && s0.on && s0.op === "1" && !s0.hidden, "the bar is visible when the video is opened", s0);
    check(await a.js(`${V}.controls === false && !${V}.hasAttribute("controls") && !document.querySelector(".viewer video[controls]")`), "the video has no browser controls");
    check(s0 && s0.paused && s0.cur === "0:00" && s0.dur === "0:12", "at 0:00, the length is 0:12", s0);
    const sizes = await a.js(`[...document.querySelectorAll(".viewer .vb-btn, .viewer .vbar .vb-scrub")].filter((e) => !e.hidden && !e.closest("[hidden]")).map((e) => { const r = e.getBoundingClientRect(); return { c: e.className, w: Math.round(r.width), h: Math.round(r.height) }; })`);
    check(sizes && sizes.length >= 5 && sizes.every((x) => x.w >= 44 && x.h >= 44), "every touch target is at least 44 × 44 px (play, scrub, loop, mute, full screen)", sizes);
    check(await a.js(`!!document.querySelector(".viewer .vbar .vb-full")`), "the web app has a full screen button");
    check(await a.js(`(() => { const o = document.querySelector(".viewer .vb-over"), x = document.querySelector(".viewer .vb-extra"), p = document.querySelector(".viewer .vbar > .vb-cap"), c = p && p.querySelector(".vb-clip"); return !!o && !!x && o.parentElement.classList.contains("vb-track") && !!x.querySelector(".vb-loop") && !!p.querySelector(".vb-reset") && !!c && c.children.length === 1 && c.firstElementChild.classList.contains("vb-addclip"); })()`), "the loop's pieces (`.vb-over` on the track, `.vb-extra` with the toggle, the `.vb-cap` capsule with the reset button and the `.vb-clip` slot with C4's add-clip button) are there");

    // ---------------------------------------------------------------- 2. play, scrub, mute
    console.log("2: play, scrub, mute");
    await clickSel(".viewer .vb-play");
    check(await a.until(`(() => { const v = ${V}; return !v.paused && v.currentTime > 0.3; })()`, 10000), "the play button plays");
    check(await a.until(`(() => { const b = ${BAR}; return b.querySelector(".vb-cur").textContent !== "0:00" && parseFloat(b.querySelector(".vb-knob").style.left) > 5; })()`, 8000), "the time and the knob follow", await state());
    await clickSel(".viewer .vb-play");
    check(await a.until(`${V}.paused`, 5000), "the same button pauses");
    // a click on the video itself (a mouse) plays and pauses
    const vc = await center(".viewer .slide:nth-child(2) video");
    await click(vc.x, vc.y - vc.h / 4);
    check(await a.until(`!${V}.paused`, 5000), "a mouse click on the video plays");
    await click(vc.x, vc.y - vc.h / 4);
    check(await a.until(`${V}.paused`, 5000), "and pauses");
    // a click on the scrub bar moves the position
    let p = await at(0.5);
    await click(p.x, p.y);
    check(await a.until(`!${V}.seeking && Math.abs(${V}.currentTime - ${V}.duration * 0.5) < 0.4`, 10000), "a click on the scrub bar moves to that place (50%)", await state());
    const s2 = await state();
    check(s2 && Math.abs(s2.knob - 50) < 4 && s2.cur === "0:06" && s2.paused, "the knob and the time show it, and the video stays paused", s2);
    // a drag: the video pauses while it is dragged and goes on afterwards when it was playing
    await clickSel(".viewer .vb-play");
    await a.until(`!${V}.paused`, 5000);
    p = await at(0.2);
    await mouse("mouseMoved", p.x, p.y); await mouse("mousePressed", p.x, p.y);
    for (const f of [0.3, 0.45, 0.6, 0.7]) { const q = await at(f); await mouse("mouseMoved", q.x, q.y, { button: "left", buttons: 1 }); await wait(60); }
    const dragging = await state();
    check(dragging && dragging.paused, "the video is paused while the scrub bar is dragged", dragging);
    const e = await at(0.7);
    await mouse("mouseReleased", e.x, e.y);
    check(await a.until(`!${V}.paused && ${V}.currentTime > ${V}.duration * 0.68`, 10000), "after the drag it plays on from where it was dropped (70%)", await state());
    await clickSel(".viewer .vb-play");
    await a.until(`${V}.paused`, 5000);
    // mute
    await clickSel(".viewer .vb-mute");
    check(await a.until(`${V}.muted === true`, 3000) && (await a.js(`document.querySelector(".viewer .vb-mute").getAttribute("aria-label")`)) === "음소거 해제", "the mute button mutes (and its label says what it does next)");
    await clickSel(".viewer .vb-mute");
    check(await a.until(`${V}.muted === false`, 3000), "and unmutes");
    await clickSel(".viewer .vb-mute"); // muted again: later plays need no activation

    // ---------------------------------------------------------------- 3. hide and show
    console.log("3: hiding");
    await clickSel(".viewer .vb-play");
    await a.until(`!${V}.paused`, 5000);
    const t0 = Date.now();
    await mouse("mouseMoved", vc.x, vc.y - vc.h / 3); // over the picture, off the bar
    check(await a.until(`!${BAR}.classList.contains("on")`, 8000), "a playing video hides the bar when nothing moves");
    const took = Date.now() - t0;
    check(took > 2200 && took < 6500, `…after about 3 s (${took} ms)`, took);
    check(await a.until(`getComputedStyle(${BAR}).opacity === "0" && getComputedStyle(${BAR}).pointerEvents === "none"`, 3000), "hidden: transparent and not clickable");
    await mouse("mouseMoved", vc.x + 20, vc.y - vc.h / 3 + 10);
    check(await a.until(`${BAR}.classList.contains("on")`, 3000), "a mouse move shows it again");
    await click(vc.x, vc.y - vc.h / 4); // pause with a click on the video
    check(await a.until(`${V}.paused`, 5000), "(paused again)");
    await wait(3600);
    check(await a.js(`${BAR}.classList.contains("on")`), "a paused video keeps the bar");
    // a touch tap shows / hides it
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    const tap = async (x, y) => { await a.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] }); await a.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] }); };
    await tap(vc.x, vc.y - vc.h / 4);
    check(await a.until(`!${BAR}.classList.contains("on")`, 3000) && (await state()).paused, "a tap on the video hides the bar (and does not pause it)");
    await tap(vc.x, vc.y - vc.h / 4);
    check(await a.until(`${BAR}.classList.contains("on")`, 3000), "a second tap shows it");
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
    check(await a.js(`!document.querySelector(".viewer").classList.contains("with-info") && !!document.querySelector(".viewer")`), "the viewer is still open");
    await closeViewer();
    check(await a.js(`!document.querySelector(".viewer")`), "closed");

    // ---------------------------------------------------------------- 3b. a phone
    console.log("3b: a phone: the overlay and one row of buttons");
    await a.s("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 3, mobile: false });
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await a.s("Emulation.setEmulatedMedia", { features: [{ name: "pointer", value: "coarse" }, { name: "hover", value: "none" }] });
    check(await openVideo(), "the video opens on a phone");
    await a.js(`${BAR}.player.setLoopOn(true); ${BAR}.player.setLoop(0, 10500); true`);
    const lay = () => a.js(`(() => {
      const s = document.querySelector(".viewer .slide:nth-child(2)"), bar = s.querySelector(".vbar"), play = s.querySelector(".vb-play"), full = s.querySelector(".vb-full"), v = s.querySelector("video");
      const r = (e) => { const x = e.getBoundingClientRect(); return { l: x.left, t: x.top, r: x.right, b: x.bottom, w: x.width, h: x.height, cx: x.left + x.width / 2, cy: x.top + x.height / 2 }; };
      const row = [...bar.querySelectorAll(".vb-btn")].filter((e) => e !== full && getComputedStyle(e).display !== "none" && !e.closest("[hidden], .vb-cap")).map((e) => r(e).t);
      const op = (e) => getComputedStyle(e).opacity;
      return { out: play.parentNode === s, play: r(play), full: r(full), bar: r(bar), video: r(v), row, time: r(bar.querySelector(".vb-time")), scrub: r(bar.querySelector(".vb-scrub")),
        playSeen: op(play) === "1" && getComputedStyle(play).pointerEvents === "auto", barSeen: op(bar) === "1", chrome: !document.querySelector(".viewer").classList.contains("chrome-off"),
        tab: [...bar.querySelectorAll(".vb-h")].map((e) => getComputedStyle(e, "::after").content), hh: [...bar.querySelectorAll(".vb-h")].map((e) => r(e).h) };
    })()`);
    await wait(400);
    let y = await lay();
    check(y.out && Math.abs(y.play.cx - y.video.cx) < 2 && Math.abs(y.play.cy - y.video.cy) < 2 && y.play.w >= 44, "play / pause is in the middle of the video, out of the bar", y);
    check(y.full.b <= y.bar.t && Math.abs(y.full.r - y.bar.r) < 3 && y.full.w >= 44 && y.full.h >= 44, "full screen is at the bottom right, above the bar", y);
    check(y.row.length === 4 && y.row.every((t) => Math.abs(t - y.row[0]) < 1) && y.time.cy > y.scrub.b && y.time.cy > y.row[0] && y.time.cy < y.row[0] + 44, "with a narrowed range the time and the buttons (speed, loop, save frame, mute) are one row", y);
    check(y.bar.h < 100, "the bar is two rows high: the scrub bar and the buttons", y.bar);
    check(y.tab.every((c) => c === "none") && y.hh.every((h) => h === 44), "nothing is drawn under the loop's handles", { tab: y.tab, hh: y.hh });
    // the speed strip on a phone: as wide as the bar, over where the range was written and the full screen button was
    const rb = await center(".viewer .vb-rate");
    await tap(rb.x, rb.y);
    await wait(300);
    const strip = await a.js(`(() => { const bar = ${BAR}, s = bar.querySelector(".vb-rates"), r = (e) => e.getBoundingClientRect(), x = r(s), b = r(bar);
      return { open: !s.hidden, l: x.left - b.left, r: b.right - x.right, over: b.top - x.bottom, cells: [...s.children].map((c) => ({ w: r(c).width, h: r(c).height, t: r(c).top, in: r(c).right <= x.right + 0.5 })),
        range: getComputedStyle(bar.querySelector(".vb-range")).display, full: getComputedStyle(bar.querySelector(".vb-full")).visibility }; })()`);
    check(strip.open && Math.abs(strip.l) <= 1.5 && Math.abs(strip.r) <= 1.5 && strip.over >= 0, "a tap on 1× opens the speeds above the bar, as wide as the bar", strip);
    check(strip.cells.length === 6 && strip.cells.every((c) => c.w >= 48 && c.h >= 44 && c.in && Math.abs(c.t - strip.cells[0].t) < 1), "…six in one row, each 48 × 44 px or more", strip.cells);
    check(strip.range === "none" && strip.full === "hidden", "…the range text and the full screen button are out of the way", strip);
    // (Esc from a keyboard, on the web app too: the strip first, the viewer stays)
    await a.js(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))`);
    await wait(300);
    check(await a.js(`!!document.querySelector(".viewer") && ${BAR}.querySelector(".vb-rates").hidden`), "Esc closes the speeds and not the viewer");
    const mid2 = { x: y.video.cx, y: y.video.cy }, side = { x: y.video.cx / 3, y: y.video.cy }, black = { x: y.video.cx, y: y.video.t - 80 };
    await tap(side.x, side.y);
    await wait(400);
    y = await lay();
    check(!y.playSeen && !y.barSeen && !y.chrome, "a tap on the video hides the overlay, and the top bar with it", y);
    await tap(mid2.x, mid2.y);
    await wait(400);
    y = await lay();
    check(y.playSeen && y.barSeen && y.chrome && (await state()).paused, "a tap in the middle of a hidden overlay only shows it, the top bar too", y);
    await tap(mid2.x, mid2.y);
    check(await a.until(`!${V}.paused`, 5000), "the centre button plays");
    check(await a.until(`!${BAR}.classList.contains("on") && getComputedStyle(document.querySelector(".viewer .vb-play")).opacity === "0"`, 8000), "…and the overlay hides after a while");
    check(await a.until(`getComputedStyle(document.querySelector(".viewer .vtop")).opacity === "0"`, 1000), "…the top bar with it", await lay());
    await tap(side.x, side.y);
    await wait(400);
    await tap(mid2.x, mid2.y);
    check(await a.until(`${V}.paused`, 5000), "the centre button pauses");
    await wait(400);
    await tap(black.x, black.y);
    await wait(600);
    y = await lay();
    check(!y.playSeen && !y.barSeen && !y.chrome, "a tap beside the picture hides the overlay and the top bar", y);
    await tap(black.x, black.y);
    await wait(600);
    y = await lay();
    check(y.playSeen && y.barSeen && y.chrome, "…and the next one shows both", y);
    await a.s("Emulation.setDeviceMetricsOverride", { width: 780, height: 360, deviceScaleFactor: 3, mobile: false });
    await wait(500);
    y = await lay();
    check(y.out && Math.abs(y.play.cx - y.video.cx) < 2 && y.full.b <= y.bar.t && y.play.b < y.bar.t, "the phone on its side: the same overlay, the centre button clear of the bar", y);
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
    await a.s("Emulation.setEmulatedMedia", { features: [] });
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    check(await a.until(`document.querySelector(".viewer .vb-play").parentNode.classList.contains("vbar") && !document.querySelector(".viewer .vbar.ov")`, 3000), "with a mouse and a wide window the buttons are in the bar again");
    await a.js(`${BAR}.player.resetLoop(); true`);
    await closeViewer();
    await a.s("Emulation.setDeviceMetricsOverride", { width: 420, height: 860, deviceScaleFactor: 1, mobile: false }); // (cdp.mjs tab() 's own window)

    // ---------------------------------------------------------------- 4. a video that is still arriving
    console.log("4: a video that is still arriving");
    await a.js(`window.__part = { take: async (id) => { const B = L.store.blobs, m = await B.meta(id, "original"); const b = await B.readRange(id, "original", 0, m.size); await B.remove(id, "original"); return b; } }; true`);
    const arr = await a.js(`(async () => {
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const waitFor = async (fn, ms = 30000) => { const t = performance.now(); for (;;) { const x = fn(); if (x) return x; if (performance.now() - t > ms) return null; await sleep(50); } };
      const B = L.store.blobs, id = ${VID};
      const sealed = await __part.take(id), total = sealed.length, STEP = 131072;
      let have = 0;
      const put = async (upto) => { while (have < upto && have < total) { const e = Math.min(total, have + STEP); await B.appendPart(id, "original", have, sealed.slice(have, e), total); have = e; } };
      await put(524288);
      window.__arr = { total, put, B, id, get have() { return have; }, sleep };
      let fin = () => {}, on = () => {};
      window.__arr.on = (s, i) => on(s, i); window.__arr.fin = (x) => fin(x);
      DS.fetchOriginal = (it, cb) => { on = cb; const p = new Promise((r) => { fin = r; }); p.cancel = () => {}; cb("fetching", { done: have, total }); return p; };
      openViewer(S.list.findIndex((x) => x.id === id));
      const video = await waitFor(() => document.querySelector(".viewer video[data-orig]"));
      return { total, ok: !!video }; })()`);
    check(arr && arr.ok, "the viewer opens a video that is not complete", arr);
    // The rest arrives slowly while the test works the bar.
    await a.js(`(() => { const A = window.__arr; A.t0 = performance.now(); A.delay = 15; A.allow = Math.floor(A.total * 0.7); A.writer = (async () => { while (A.have < A.total) { if (A.have < A.allow) { await A.put(A.have + 131072); A.on("fetching", { done: A.have, total: A.total }); } await A.sleep(A.delay); } A.doneAt = performance.now() - A.t0; })(); return true; })()`);
    check(await a.until(`(() => { const v = ${V}; return v && v.src.includes("/__orig/") && v.readyState >= 1 && !${BAR}.hidden; })()`, 30000), "the bar comes up over the video that plays from the front received", await a.js(`(() => { const v = ${V}; return v && { src: v.src, rs: v.readyState }; })()`));
    check(await a.js(`!!document.querySelector(".vstate.strip") && ${V}.controls === false`), "…under the thin strip, with no browser controls");
    const src0 = await a.js(`${V}.src`);
    check(await a.until(`(() => { const v = ${V}; return !v.paused && v.currentTime > 0.3; })()`, 15000), "it plays by itself while the file is still arriving", await a.js(`(() => { const v = ${V}; return { rs: v.readyState, ns: v.networkState, t: v.currentTime, paused: v.paused, buf: [...Array(v.buffered.length).keys()].map((i) => [v.buffered.start(i), v.buffered.end(i)]), have: window.__arr.have, total: window.__arr.total }; })()`));
    check(await a.js(`window.__arr.have < window.__arr.total`), "(the file was not complete then)", await a.js(`[window.__arr.have, window.__arr.total, window.__arr.doneAt, performance.now() - window.__arr.t0]`));
    await clickSel(".viewer .vb-play");
    await a.until(`${V}.paused`, 5000);
    p = await at(0.1);
    await click(p.x, p.y);
    check(await a.until(`!${V}.seeking && Math.abs(${V}.currentTime - ${V}.duration * 0.1) < 0.4`, 15000), "a click on the scrub bar moves inside the part received (10%)", await state());
    check(await a.js(`(() => { const i = [...document.querySelectorAll(".viewer .vb-bufs i")]; return i.length >= 1 && i.every((x) => parseFloat(x.style.width) > 0 && parseFloat(x.style.left) + parseFloat(x.style.width) < 90); })()`), "the loaded part (not all of it yet) is drawn on the scrub bar", await a.js(`document.querySelector(".viewer .vb-bufs").innerHTML`));
    await a.js(`window.__arr.allow = Infinity; window.__arr.writer`);
    const verdict = await a.js(`(async () => { const A = window.__arr; const v = await A.B.finishPart(A.id, "original", A.total, null); A.fin(true); return v; })()`);
    check(verdict === "unknown", "the file is stored", verdict);
    await wait(700);
    check((await a.js(`${V}.src`)) === src0 && !(await state()).err, "the video goes on with the same URL once the file is stored");
    await clickSel(".viewer .vb-play");
    check(await a.until(`(() => { const v = ${V}; return !v.paused; })()`, 10000), "the bar still plays after that", await state());
    const c1 = (await state()).t;
    await wait(1200);
    check((await state()).t - c1 > 0.5, "and the position moves");
    await clickSel(".viewer .vb-play");
    await closeViewer();

    // ---------------------------------------------------------------- 5. the desktop's Space
    console.log("5: Space on the desktop");
    await a.js(`(() => { window.__capsDesc = Object.getOwnPropertyDescriptor(DS, "caps"); const orig = DS.caps; Object.defineProperty(DS, "caps", { configurable: true, get: () => ({ ...orig, desktop: true }) }); return true; })()`);
    const key = (k) => a.js(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(k)}, bubbles: true, cancelable: true }))`);
    check(await openVideo(), "a video opens in the desktop viewer");
    check(await a.js(`!document.querySelector(".viewer .vb-full")`), "the desktop viewer has no full screen button (it is the whole window)");
    check((await state()).paused, "paused");
    await key(" ");
    check(await a.until(`!${V}.paused`, 10000), "Space plays the video", await state());
    check(await a.js(`!!document.querySelector(".viewer")`), "…and the viewer stays open");
    await key(" ");
    check(await a.until(`${V}.paused`, 5000), "Space pauses it");
    check(await a.js(`!!document.querySelector(".viewer")`), "…the viewer stays open");
    await closeViewer();
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${PIC}))`);
    check(await a.until(`!!document.querySelector(".viewer")`), "a picture opens");
    await key(" ");
    check(await a.until(`!document.querySelector(".viewer")`, 3000), "Space still closes a picture");
    // (the desktop mode stays on for the next steps)

    // ---------------------------------------------------------------- 5b. the desktop viewer's controls hide
    console.log("5b: the desktop viewer's controls hide");
    const size = await a.js(`({ w: innerWidth, h: innerHeight })`);
    const off = `document.querySelector(".viewer").classList.contains("chrome-off")`;
    const UI = () => a.js(`(() => { const v = document.querySelector(".viewer"), b = v.querySelector(".slide:nth-child(2) .vbar"); return { off: v.classList.contains("chrome-off"), top: getComputedStyle(v.querySelector(".vtop")).opacity, bar: b ? b.classList.contains("on") : null }; })()`);
    const middle = (d = 0) => mouse("mouseMoved", size.w / 2 + d, size.h / 2);
    check(await openVideo(), "a paused video in the desktop viewer");
    await middle();
    check(await a.until(`${off} && !${BAR}.classList.contains("on") && getComputedStyle(document.querySelector(".viewer .vtop")).opacity === "0"`, 8000), "the pointer in the middle: the top row and the bar go, paused or not", await UI());
    await middle(30);
    await wait(300);
    let u = await UI();
    check(u.off && !u.bar, "…and a move in the middle does not bring them back", u);
    await mouse("mouseMoved", size.w / 2, size.h - 40);
    check(await a.until(`!${off} && ${BAR}.classList.contains("on")`, 2000), "the pointer at the bottom brings them", await UI());
    await wait(3000);
    u = await UI();
    check(!u.off && u.bar, "…and they stay while it is there", u);
    await middle();
    const t5 = Date.now();
    check(await a.until(`${off} && !${BAR}.classList.contains("on")`, 8000) && Date.now() - t5 > 1500, "they go about 2 s after it leaves", Date.now() - t5);
    for (const [where, x, y] of [["top", size.w / 2, 20], ["left edge", 20, size.h / 2], ["right edge", size.w - 20, size.h / 2]]) {
      await mouse("mouseMoved", x, y);
      check(await a.until(`!${off} && ${BAR}.classList.contains("on")`, 2000), `the pointer at the ${where} brings them`, await UI());
      await middle();
      await a.until(`${off} && !${BAR}.classList.contains("on")`, 8000);
    }
    await key("l");
    u = await UI();
    check(u.off && u.bar, "a key of the bar shows the bar alone", u);
    check(await a.until(`!${BAR}.classList.contains("on")`, 8000), "…for a moment");
    await key("l"); // (the loop as it was)
    await key(" ");
    check(await a.until(`!${V}.paused && !${BAR}.classList.contains("on") && document.querySelector(".viewer .slide.vp-idle") !== null`, 8000), "playing and at rest: no bar, no mouse pointer", await UI());
    await middle(10);
    check(await a.js(`!document.querySelector(".viewer .slide.vp-idle")`), "a mouse move brings the pointer back");
    await closeViewer();
    const aud = await a.js(`(async () => {
      const rate = 8000, n = rate * 20, d = new DataView(new ArrayBuffer(44 + n));
      const put = (o, s) => [...s].forEach((c, i) => d.setUint8(o + i, c.charCodeAt(0)));
      put(0, "RIFF"); d.setUint32(4, 36 + n, true); put(8, "WAVEfmt "); d.setUint32(16, 16, true); d.setUint16(20, 1, true); d.setUint16(22, 1, true);
      d.setUint32(24, rate, true); d.setUint32(28, rate, true); d.setUint16(32, 1, true); d.setUint16(34, 8, true); put(36, "data"); d.setUint32(40, n, true);
      new Uint8Array(d.buffer, 44).fill(128);
      const id = await addLocalFile(new File([d.buffer], "quiet.wav", { type: "audio/wav" }), {}, null);
      await refreshLib();
      return id;
    })()`);
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${JSON.stringify(aud)}))`);
    check(await a.until(`(() => { const b = ${BAR}; return b && !b.hidden && b.classList.contains("on"); })()`, 15000), "an audio file opens with its bar");
    await middle();
    check(await a.until(`${off} && !${BAR}.classList.contains("on")`, 8000), "…which hides too on the desktop", await UI());
    await closeViewer();
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${PIC}))`);
    await middle(20);
    check(await a.until(off, 8000), "a picture's controls go as well", await UI());
    await mouse("mouseMoved", size.w - 20, size.h / 2);
    check(await a.until(`!${off}`, 2000), "…and come back at the edge");
    await closeViewer();

    // ---------------------------------------------------------------- 6. the AB loop
    console.log("6: the AB loop");
    const P = `${BAR}.player`;
    const L = () => a.js(`${P}.getLoop()`);
    const near = (x, y, tol) => typeof x === "number" && Math.abs(x - y) <= tol;
    const sample = (ms) => a.js(`new Promise((res) => { const v = ${V}; const out = []; const t0 = performance.now(); const id = setInterval(() => { out.push(v.currentTime); if (performance.now() - t0 > ${ms}) { clearInterval(id); res(out); } }, 15); })`);
    const laps = (xs) => xs.filter((x, i) => i && xs[i - 1] - x > 1).length;
    const keyS = (k, extra = {}) => a.js(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(k)}, bubbles: true, cancelable: true, ...${JSON.stringify(extra)} }))`);
    const handle = (h) => center(`.viewer .vb-h.${h} .vb-hb`);
    /** Press on handle h, move to the fraction f of the track in steps; the release is separate (`up`). */
    const dragHandle = async (h, f, up = true) => {
      const c = await handle(h), to = await at(f);
      await mouse("mouseMoved", c.x, c.y); await mouse("mousePressed", c.x, c.y);
      const n = 6;
      for (let i = 1; i <= n; i++) { await mouse("mouseMoved", c.x + (to.x - c.x) * i / n, c.y, { button: "left", buttons: 1 }); await wait(40); }
      if (up) await mouse("mouseReleased", to.x, c.y);
      return to;
    };
    await a.js(`localStorage.removeItem("vloop"); true`);
    check(await openVideo(), "the video opens in the desktop viewer");
    let st = await L();
    check(st && st.on && st.a === 0 && near(st.b, 12000, 60) && !st.narrow, "the loop is on by default and the range is the whole video", st);
    check(await a.js(`${V}.loop === true`), "…the whole video loops in the browser (gapless)");
    check(await a.js(`(() => { const h = [...document.querySelectorAll(".viewer .vb-h")]; return h.length === 2 && h.every((e) => getComputedStyle(e).display !== "none"); })()`), "the A and B handles show");
    check(await a.js(`(() => { const p = document.querySelector(".viewer .vb-cap"); return !p.classList.contains("on") && getComputedStyle(p).visibility === "hidden"; })()`), "no capsule (reset, add clip) while the range is the whole video");
    check(await a.js(`document.querySelector(".viewer .vb-loop").getAttribute("aria-pressed") === "true"`), "the toggle says it is on");
    const ph = await handle("a"), pb = await handle("b");
    check(ph && pb && ph.w >= 2 && pb.w >= 2 && ph.h >= 20, "the handles are drawn as brackets at the two ends", [ph, pb]);
    const edge = await a.js(`(() => { const r = (s) => document.querySelector(s).getBoundingClientRect(), t = r(".viewer .vb-track"), x = r(".viewer .vb-h.a .vb-hb"), y = r(".viewer .vb-h.b .vb-hb"), k = r(".viewer .vb-knob"); return { a: x.left - t.left, b: t.right - y.right, kw: k.width, kh: k.height, bh: x.height }; })()`);
    check(edge && Math.abs(edge.a) <= 0.6 && Math.abs(edge.b) <= 0.6, "A's line starts exactly at A and B's line ends exactly at B", edge);
    check(edge && edge.kw <= 3 && edge.kh > edge.bh, "the playing position is a thin line, taller than the brackets", edge);
    const g = await a.js(`(() => { const r = (s) => document.querySelector(s).getBoundingClientRect(); const h = r(".viewer .vb-h.a"), k = r(".viewer .vb-h.b"); return { aw: h.width, bw: k.width, ah: h.height }; })()`);
    check(g && g.aw >= 24 && g.bw >= 24, "a handle's grab area is at least 24 px wide for a mouse", g);

    // -- drag A
    const sP = await dragHandle("a", 0.25, false);
    let mid = await a.js(`(() => { const v = ${V}, tip = document.querySelector(".viewer .vb-tip"); return { paused: v.paused, t: v.currentTime, tip: tip.textContent, tipOn: getComputedStyle(tip).display !== "none", range: getComputedStyle(document.querySelector(".viewer .vb-range")).display }; })()`);
    await a.until(`!${V}.seeking`, 5000);
    mid = { ...mid, t2: await a.js(`${V}.currentTime`) };
    check(mid.paused && near(mid.t2, 3, 0.35), "while A is dragged the video shows the frame at A (about 0:03) and is paused", mid);
    check(mid.tipOn && /^0:0[2-3]\.\d$/.test(mid.tip), "…with a bubble that reads the place to a tenth of a second", mid);
    await mouse("mouseReleased", sP.x, sP.y);
    st = await L();
    check(st.on && near(st.a, 3000, 250) && near(st.b, 12000, 60) && st.narrow, "dropped: A is about 0:03, B is still the end, the range is narrow", st);
    check(await a.js(`(() => { const p = document.querySelector(".viewer .vb-cap"); return p.classList.contains("on") && getComputedStyle(p).visibility === "visible"; })()`), "the capsule with the reset button and the add-clip button shows");
    check(await a.js(`${V}.loop === false`), "…a narrower range is looped by the player, not the browser");
    const rt = await a.js(`document.querySelector(".viewer .vb-range").textContent`);
    check(/0:0[2-3]\.\d–0:12\.0/.test(rt), "the range is written above the bar", rt);
    check(await a.js(`getComputedStyle(document.querySelector(".viewer .vb-sh.l")).display === "block" && parseFloat(document.querySelector(".viewer .vb-sh.l").style.width) > 15`), "the part outside the range is dimmed");

    // -- drag B; the two keep 0.5 s between them and do not push each other
    await dragHandle("b", 0.6);
    st = await L();
    check(near(st.b, 7200, 250) && near(st.a, 3000, 250), "B dragged to 60%: about 0:07.2, A did not move", st);
    const a1 = st.a;
    await dragHandle("b", 0.05);
    st = await L();
    check(st.b - st.a >= 499 && st.b - st.a <= 520 && st.a === a1, "B dragged past A stops 0.5 s after A (and A stays)", st);
    await dragHandle("a", 0.9);
    st = await L();
    check(st.b - st.a >= 499 && st.b - st.a <= 520 && st.b === (await L()).b, "A dragged past B stops 0.5 s before B", st);
    await clickSel(".viewer .vb-reset");
    st = await L();
    check(st.a === 0 && near(st.b, 12000, 60) && !st.narrow, "the reset button puts the range back to the whole video", st);
    check(await a.js(`!document.querySelector(".viewer .vb-cap").classList.contains("on") && ${V}.loop === true`), "…and the capsule goes away again");

    // -- a second tap puts a handle back
    await dragHandle("a", 0.2);
    await dragHandle("b", 0.7);
    st = await L();
    check(st.narrow && near(st.a, 2400, 250) && near(st.b, 8400, 250), "A at 20%, B at 70%", st);
    let hc = await handle("b");
    await click(hc.x, hc.y); await click(hc.x, hc.y);
    st = await L();
    check(near(st.b, 12000, 60) && near(st.a, 2400, 250), "two quick taps on B put B back to the end (A stays)", st);

    // -- the loop: past B the video goes back to A
    await a.js(`${P}.setLoop(2000, 4000); true`);
    st = await L();
    check(st.a === 2000 && st.b === 4000 && st.narrow, "setLoop(2000, 4000) sets the range (ms)", st);
    await a.js(`${V}.currentTime = 2.5; true`);
    await a.until(`!${V}.seeking`, 5000);
    await clickSel(".viewer .vb-play");
    check(await a.until(`!${V}.paused`, 5000), "playing inside the range");
    const xs = await sample(5200);
    const mx = Math.max(...xs), mn = Math.min(...xs.slice(3));
    check(laps(xs) >= 2, "it goes back to A over and over (2 s range, 5 s: at least 2 laps)", { laps: laps(xs), max: mx });
    check(mx < 4.0 + 0.05 && mn > 1.95, "the position stays inside [A, B] (never shown at or after B)", { max: mx, min: mn });
    await clickSel(".viewer .vb-play");
    await a.until(`${V}.paused`, 3000);
    // from outside the range, Play starts at A
    await a.js(`${V}.currentTime = 9; true`);
    await a.until(`!${V}.seeking`, 5000);
    await clickSel(".viewer .vb-play");
    await wait(250);
    const out = await a.js(`${V}.currentTime`);
    check(near(out, 2.2, 0.35) || (out >= 1.95 && out < 4), "Play from a place outside the range starts at A", out);
    await clickSel(".viewer .vb-play");
    await a.until(`${V}.paused`, 3000);
    // a click outside the range on the bar shows that frame and stays paused (even when it played)
    await clickSel(".viewer .vb-play");
    await a.until(`!${V}.paused`, 5000);
    p = await at(0.8);
    await click(p.x, p.y);
    await wait(500);
    const outc = await state();
    check(outc.paused && near(outc.t, 9.6, 0.5), "a click outside the range shows that frame and the video stays paused", outc);

    // -- the toggle: off hides the handles and the video plays to the end
    await clickSel(".viewer .vb-loop");
    st = await L();
    check(!st.on && (await a.js(`document.querySelector(".viewer .vb-loop").getAttribute("aria-pressed")`)) === "false", "the toggle turns the loop off", st);
    check(await a.js(`[...document.querySelectorAll(".viewer .vb-h, .viewer .vb-sh")].every((e) => getComputedStyle(e).display === "none") && !document.querySelector(".viewer .vb-cap").classList.contains("on") && getComputedStyle(document.querySelector(".viewer .vb-range")).display === "none"`), "…the handles, the dimmed parts, the capsule and the range text are gone");
    check(await a.js(`localStorage.getItem("vloop") === "0"`), "…and it is kept on this device");
    check(st.a === 2000 && st.b === 4000, "…the range is not forgotten", st);
    await a.js(`${V}.currentTime = 3.5; true`);
    await a.until(`!${V}.seeking`, 5000);
    await clickSel(".viewer .vb-play");
    await wait(1600);
    const pass = await a.js(`${V}.currentTime`);
    check(pass > 4.5, "with the loop off the video plays on past B", pass);
    await a.js(`${V}.currentTime = 11.3; true`);
    check(await a.until(`${V}.ended || ${V}.paused`, 6000), "…and stops at the end", await state());
    await a.js(`${V}.pause(); true`);
    await clickSel(".viewer .vb-loop");
    check((await L()).on && (await a.js(`localStorage.getItem("vloop") === "1"`)) && (await L()).a === 2000, "switched on again: the range is back", await L());
    // a range that ends at the end of the video: back to A when it ends
    await a.js(`${P}.setLoop(8000, null); true`);
    await a.js(`${V}.currentTime = 10.5; true`);
    await a.until(`!${V}.seeking`, 5000);
    await clickSel(".viewer .vb-play");
    const xe = await sample(3600);
    check(laps(xe) >= 1 && Math.min(...xe.slice(3)) > 7.9, "a range that goes to the end loops from the end back to A", { laps: laps(xe), min: Math.min(...xe.slice(3)) });
    await clickSel(".viewer .vb-play");
    await a.until(`${V}.paused`, 3000);

    // -- the range is the item's own for this run
    await a.js(`${P}.setLoop(3000, 7000); true`);
    await closeViewer();
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${PIC}))`);
    await a.until(`!!document.querySelector(".viewer")`);
    await closeViewer();
    check(await openVideo(), "the video opens again");
    st = await L();
    check(st.a === 3000 && st.b === 7000, "the range of the item is still there", st);
    check(await a.js(`!Object.keys(localStorage).some((k) => /range|clip|^vl/i.test(k) && k !== "vloop")`), "…and it is kept in memory only (nothing of it in the device's storage)");
    await closeViewer();
    await openVideo(LNG);
    check((await L()).a === 0 && !(await L()).narrow, "another video has its own range (the whole video)", await L());
    await closeViewer();
    await openVideo();
    check((await L()).a === 3000, "…and the first one still has its range", await L());

    // -- the keys
    await a.js(`${P}.resetLoop(); true`);
    await a.js(`${V}.pause(); ${V}.currentTime = 5; true`);
    await a.until(`!${V}.seeking`, 5000);
    await keyS("i");
    st = await L();
    check(near(st.a, 5000, 60) && near(st.b, 12000, 60), "I puts A at the position (0:05)", st);
    await a.js(`${V}.currentTime = 8; true`);
    await a.until(`!${V}.seeking`, 5000);
    await keyS("o");
    st = await L();
    check(near(st.a, 5000, 60) && near(st.b, 8000, 60), "O puts B at the position (0:08)", st);
    await a.js(`${V}.currentTime = 5.1; true`);
    await a.until(`!${V}.seeking`, 5000);
    await keyS("o");
    st = await L();
    check(near(st.b, 5500, 60), "O close to A stops 0.5 s after A", st);
    await keyS("Backspace");
    st = await L();
    check(st.a === 0 && near(st.b, 12000, 60) && !st.narrow, "Backspace resets the range", st);
    await keyS("l");
    check(!(await L()).on, "L turns the loop off");
    await keyS("l");
    check((await L()).on, "…and on");
    await keyS("i");
    await a.js(`${V}.currentTime = 6; true`);
    await a.until(`!${V}.seeking`, 5000);
    await keyS("l");
    await keyS("o");
    st = await L();
    check(st.on && near(st.b, 6000, 60), "O while the loop is off turns it on and puts B", st);
    await keyS("Backspace");
    // one frame
    await a.js(`${V}.currentTime = 3; true`);
    await a.until(`!${V}.seeking`, 5000);
    await keyS(".");
    await a.until(`!${V}.seeking`, 5000);
    let ft = await a.js(`${V}.currentTime`);
    check(near(ft, 3 + 1 / 30, 0.012), "the . key goes one frame on (1/30 s)", ft);
    await keyS(",");
    await keyS(",");
    await a.until(`!${V}.seeking`, 5000);
    ft = await a.js(`${V}.currentTime`);
    check(near(ft, 3 - 1 / 30, 0.012), "the , key twice goes two frames back", ft);
    check(await a.js(`${V}.paused`), "(paused)");
    await clickSel(".viewer .vb-play");
    await a.until(`!${V}.paused`, 5000);
    await keyS(".");
    check(await a.js(`${V}.paused`), "a frame step pauses a playing video");
    // one second
    await a.js(`${V}.currentTime = 4; true`);
    await a.until(`!${V}.seeking`, 5000);
    await keyS("ArrowRight", { shiftKey: true });
    await a.until(`!${V}.seeking`, 5000);
    check(near(await a.js(`${V}.currentTime`), 5, 0.1) && (await a.js(`document.querySelector(".viewer").dataset.id`)) === ids.vid, "Shift+→ goes one second on and does not leave the video", await state());
    await keyS("ArrowLeft", { shiftKey: true });
    await a.until(`!${V}.seeking`, 5000);
    check(near(await a.js(`${V}.currentTime`), 4, 0.1), "Shift+← one second back");
    // ←/→ alone: the neighbours, as before
    const first = await a.js(`document.querySelector(".viewer").dataset.id`);
    const moved = `document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id !== ${JSON.stringify(first)}`;
    await keyS("ArrowRight");
    let went = await a.until(moved, 1200);
    if (!went) { await keyS("ArrowLeft"); went = await a.until(moved, 1200); } // (the video is the last of the list)
    check(went, "← / → alone still go to the neighbour item");
    await closeViewer();

    // -- touch: the 44 px grab area and a drag by finger
    await openVideo();
    await a.js(`${P}.resetLoop(); true`);
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    let coarse = true;
    try { await a.s("Emulation.setEmulatedMedia", { features: [{ name: "pointer", value: "coarse" }, { name: "hover", value: "none" }] }); } catch (_) { coarse = false; }
    coarse = coarse && (await a.js(`matchMedia("(pointer: coarse)").matches`));
    if (coarse) {
      const hs = await a.js(`[...document.querySelectorAll(".viewer .vb-h")].map((e) => { const r = e.getBoundingClientRect(); return { w: Math.round(r.width), h: Math.round(r.height) }; })`);
      check(hs.length === 2 && hs.every((x) => x.w >= 44 && x.h >= 44), "on a touch screen the grab area of a handle is at least 44 × 44 px", hs);
    } else console.log("  (the browser does not emulate a coarse pointer: the 44 px check is skipped)");
    const touch = async (type, x, y) => a.s("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y }] });
    const hb = await handle("b"), ta = await at(0.6);
    await touch("touchStart", hb.x, hb.y);
    for (let i = 1; i <= 5; i++) { await touch("touchMove", hb.x + (ta.x - hb.x) * i / 5, hb.y); await wait(40); }
    await touch("touchEnd", ta.x, hb.y);
    st = await L();
    check(near(st.b, 7200, 400) && st.a === 0, "a finger drags B (to 60%)", st);
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
    if (coarse) await a.s("Emulation.setEmulatedMedia", { features: [] });
    await closeViewer();

    // ---------------------------------------------------------------- 6b. the speed
    console.log("6b: the speed");
    const R = () => a.js(`(() => { const v = ${V}, b = ${BAR}, btn = b.querySelector(".vb-rate"), s = b.querySelector(".vb-rates"), say = b.querySelector(".vb-say");
      return { rate: v.playbackRate, def: v.defaultPlaybackRate, ctl: b.player.getRate(), text: btn.textContent, on: btn.classList.contains("on"), color: getComputedStyle(btn).color, open: !s.hidden && getComputedStyle(s).display !== "none",
        checked: [...s.children].filter((c) => c.getAttribute("aria-checked") === "true").map((c) => c.textContent), say: getComputedStyle(say).display !== "none" ? say.textContent : null, paused: v.paused, shown: b.classList.contains("on") }; })()`);
    const pick = async (r) => { await clickSel(".viewer .vb-rate"); await clickSel(`.viewer .vb-rt[data-r="${r}"]`); };
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false }); // a desktop's window
    await openVideo();
    await a.js(`${P}.resetLoop(); true`);
    let r = await R();
    check(r.rate === 1 && r.text === "1×" && !r.on && !r.open, "a video opens at 1×", r);
    check(await a.js(`(() => { const x = document.querySelector(".viewer .vb-extra"); return x.firstElementChild.classList.contains("vb-rate") && x.firstElementChild.nextElementSibling.classList.contains("vb-loop") && x.firstElementChild.getAttribute("aria-label") === "재생 속도"; })()`), "the speed button is left of the loop button");
    await a.js(`${P}.setLoop(2000, 4000); true`);
    await clickSel(".viewer .vb-rate");
    r = await R();
    check(r.open && JSON.stringify(r.checked) === '["1"]' && (await a.js(`[...document.querySelectorAll(".viewer .vb-rates [role=radio]")].map((c) => c.textContent).join(" ")`)) === "0.25 0.5 1 1.5 2 4", "it opens the six speeds, 1 marked", r);
    const geo = await a.js(`(() => { const q = (s) => document.querySelector(s).getBoundingClientRect(), s = q(".viewer .vb-rates"), btn = q(".viewer .vb-rate"), bar = q(".viewer .vbar"); return { bottom: s.bottom, top: bar.top, l: s.left, r: s.right, bl: bar.left, br: bar.right, bx: btn.left + btn.width / 2, w: s.width, range: getComputedStyle(document.querySelector(".viewer .vb-range")).display }; })()`);
    check(geo.bottom <= geo.top && geo.l <= geo.bx && geo.r >= geo.bx && geo.l >= geo.bl && geo.r <= geo.br && geo.w < 320 && geo.range === "none", "…above the button, inside the bar's width, the range text hidden meanwhile", geo);
    await clickSel(`.viewer .vb-rt[data-r="2"]`);
    r = await R();
    check(r.rate === 2 && r.def === 2 && r.ctl === 2 && r.text === "2×" && r.on && r.color === "rgb(255, 196, 64)" && !r.open, "2 is taken: the video and the default speed are 2, the button reads 2× in yellow, the strip closes", r);
    check(await a.js(`getComputedStyle(document.querySelector(".viewer .vb-range")).display !== "none"`), "…and the range text is back");
    await clickSel(".viewer .vb-rate");
    await clickSel(".viewer .vb-rate");
    check(!(await R()).open, "the button closes the strip again");
    await clickSel(".viewer .vb-rate");
    const vc2 = await center(".viewer .slide:nth-child(2) video");
    await click(vc2.x, vc2.y - vc2.h / 4);
    await wait(300);
    r = await R();
    check(!r.open && r.paused && r.rate === 2, "a click on the video closes the strip and does not play", r);
    await clickSel(".viewer .vb-rate");
    await keyS("Escape");
    await wait(300);
    check(!(await R()).open && (await a.js(`!!document.querySelector(".viewer")`)), "Esc closes the strip, the viewer stays", await R());
    // the bar stays while the strip is open; a bar that hides takes the strip along
    await clickSel(".viewer .vb-play");
    await a.until(`!${V}.paused`, 5000);
    await clickSel(".viewer .vb-rate");
    await mouse("mouseMoved", vc2.x, vc2.y - vc2.h / 3); // off the bar and the strip
    await wait(3800);
    r = await R();
    check(r.open && r.shown && !r.paused, "a playing video keeps the bar while the strip is open", r);
    await a.js(`${P}.hide(); true`);
    r = await R();
    check(!r.open && !r.shown, "a hidden bar closes the strip", r);
    await a.js(`${P}.show(); ${V}.pause(); true`);

    // the keys
    await keyS(">", { shiftKey: true });
    r = await R();
    check(r.rate === 4 && r.text === "4×" && r.say === "4×" && r.shown, "> is one step faster (2× → 4×), with a bubble over the button", r);
    check(await a.until(`getComputedStyle(document.querySelector(".viewer .vb-say")).display === "none"`, 3000), "…which goes away by itself");
    await keyS(">", { shiftKey: true });
    r = await R();
    check(r.rate === 4 && r.say === null, "> at 4× stays", r);
    for (const want of [2, 1.5, 1, 0.5, 0.25, 0.25]) {
      await keyS("<", { shiftKey: true });
      r = await R();
      if (r.rate !== want || r.def !== want || r.text !== want + "×") break;
    }
    check(r.rate === 0.25 && r.on, "< steps down one at a time and stays at 0.25×", r);
    // a frame step is still a frame, also after playing fast
    await a.js(`${P}.setRate(4); ${P}.setLoopOn(false); ${V}.currentTime = 1; ${V}.play(); true`);
    await wait(900);
    await a.js(`${V}.pause(); ${V}.currentTime = 3; true`);
    await a.until(`!${V}.seeking`, 5000);
    await keyS(".");
    await a.until(`!${V}.seeking`, 5000);
    const ft4 = await a.js(`${V}.currentTime`);
    check(near(ft4, 3 + 1 / 30, 0.012) && (await R()).rate === 4, "after playing at 4× the . key is still one frame and keeps the speed", ft4);
    check((await a.js(`${P}.setRate(3)`)) === false && (await R()).rate === 4, "setRate takes the six speeds only");
    // a load() (the source taken anew) keeps the speed
    await a.js(`${V}.load(); true`);
    check(await a.until(`${V}.readyState >= 2`, 10000) && (await R()).rate === 4, "the speed is still there after the source is loaded again", await R());
    await a.js(`${V}.pause(); ${P}.setLoopOn(true); true`);

    // the loop at 2× and 0.5×
    for (const [rate, ra, rb, ms, atLeast] of [[2, 2000, 4000, 4000, 3], [0.5, 2000, 3500, 7000, 2]]) {
      await pick(rate);
      await a.js(`${P}.setLoop(${ra}, ${rb}); ${V}.currentTime = ${ra / 1000 + 0.1}; true`);
      await a.until(`!${V}.seeking`, 5000);
      await clickSel(".viewer .vb-play");
      await a.until(`!${V}.paused`, 5000);
      const ss = await sample(ms);
      const hi = Math.max(...ss), lo = Math.min(...ss.slice(3));
      check(laps(ss) >= atLeast && lo > ra / 1000 - 0.05 && hi < rb / 1000 + 0.1, `at ${rate}× the range ${ra / 1000}–${rb / 1000} s goes back to A (${ms / 1000} s: at least ${atLeast} laps)`, { laps: laps(ss), min: lo, max: hi });
      await clickSel(".viewer .vb-play");
      await a.until(`${V}.paused`, 3000);
    }

    // the speed is the item's own for this run
    await closeViewer();
    await openVideo(LNG);
    r = await R();
    check(r.rate === 1 && r.def === 1 && r.text === "1×" && !r.on, "another video opens at 1×", r);
    await closeViewer();
    await openVideo();
    r = await R();
    check(r.rate === 0.5 && r.def === 0.5 && r.text === "0.5×" && r.on, "the first one still plays at 0.5×", r);
    check(await a.js(`!Object.keys(localStorage).some((k) => /rate|speed/i.test(k))`), "…kept in memory only");
    await a.js(`${P}.resetLoop(); true`);
    await closeViewer();
    await openVideo();
    check((await R()).rate === 0.5, "resetting the range keeps the speed", await R());
    await pick(1);
    r = await R();
    check(r.rate === 1 && !r.on && r.text === "1×", "back at 1×", r);
    // a browser that will not take a speed (the setter made to ignore 4): that cell is dimmed, the strip stays, the speed too
    await a.js(`(() => { const v = ${V}, d = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "playbackRate"); Object.defineProperty(v, "playbackRate", { configurable: true, get: () => d.get.call(v), set: (x) => { if (x !== 4) d.set.call(v, x); } }); return true; })()`);
    await pick(4);
    r = await R();
    check(r.open && r.rate === 1 && r.text === "1×" && JSON.stringify(r.checked) === '["1"]' && (await a.js(`(() => { const c = document.querySelector('.viewer .vb-rt[data-r="4"]'); return c.getAttribute("aria-disabled") === "true" && Number(getComputedStyle(c).opacity) < 0.5; })()`)), "a refused speed is dimmed and the one before stays", r);
    await keyS("Escape");
    await closeViewer();
    await a.s("Emulation.setDeviceMetricsOverride", { width: 420, height: 860, deviceScaleFactor: 1, mobile: false });

    // ---------------------------------------------------------------- 6c. the ruler while something is held
    console.log("6c: the ruler");
    // [length, track px, labelled step, small step] of §14.2: the whole video, then zoomed to 0.1 s a px
    const steps = [[10, 600, 1, 0.2], [10, 310, 2, 0.5], [60, 600, 5, 1], [60, 310, 10, 2], [600, 600, 60, 10], [600, 310, 120, 30], [7200, 600, 900, 300], [7200, 310, 1800, 300]];
    const zoomed = [[60, 310, 5, 1], [600, 600, 5, 1], [600, 310, 5, 1], [7200, 600, 10, 2], [7200, 310, 10, 2]];
    const got = await a.js(`[...${JSON.stringify(steps)}.map(([len, px]) => { const r = rulerTicks(0, len, px, len); return [len, px, r.major, r.minor]; }), ...${JSON.stringify(zoomed)}.map(([len, px]) => { const r = rulerTicks(len / 2, px * 0.1, px, len); return [len, px, r.major, r.minor]; })]`);
    check(JSON.stringify(got) === JSON.stringify([...steps, ...zoomed]), "the steps for 10 s, 1 min, 10 min and 2 h on 600 and 310 px, whole and zoomed, are the table's", got);
    const rk = await a.js(`(() => { const r = rulerTicks(0, 600, 600, 600); return { n: r.ticks.length, labels: r.ticks.filter((t) => t.label).map((t) => t.label), x: r.ticks[6] }; })()`);
    check(rk.n === 61 && rk.labels.join(" ") === "1:00 2:00 3:00 4:00 5:00 6:00 7:00 8:00 9:00" && rk.x.t === 60 && rk.x.x === 60 && rk.x.M, "…ticks from 0, labels that would cross an end left out", rk);
    const ten = await a.js(`(async () => { const bl = await (await fetch("/ten.mp4")).blob(); const id = await addLocalFile(new File([bl], "ten.mp4", { type: "video/mp4" }), {}, null); await refreshLib(); return id; })()`);
    const TEN = JSON.stringify(ten);
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    check(await openVideo(TEN), "a 10 minute video opens");
    await a.js(`${P}.setLoopOn(true); ${P}.setLoop(120000, 360000); true`);
    /** The ruler and what goes with it, as drawn now. */
    const lookJs = () => `(() => { const b = ${BAR}, q = (s) => b.querySelector(s), r = (e) => e.getBoundingClientRect(), ru = q(".vb-ruler"), tip = q(".vb-tip"), at = ru.querySelector(".at");
      const x = r(ru), t = r(q(".vb-track")), o = r(b), p = r(tip);
      return { hold: b.classList.contains("vb-hold"), l: x.left, w: x.width, t: x.top, b: x.bottom, h: x.height, track: { l: t.left, w: t.width }, bar: { l: o.left, r: o.right, t: o.top },
        labels: [...ru.querySelectorAll("span")].map((e) => e.textContent), want: rulerTicks(0, b.player.dur(), t.width, b.player.dur()).ticks.filter((c) => c.label).map((c) => c.label),
        at: at && { x: r(at).left + r(at).width / 2, p: at.classList.contains("p") }, tip: { on: getComputedStyle(tip).display !== "none", text: tip.textContent, l: p.left, r: p.right, b: p.bottom, cx: p.left + p.width / 2 },
        range: getComputedStyle(q(".vb-range")).display, bx: r(q(".vb-h.b .vb-hb")).right }; })()`;
    const look = () => a.js(lookJs());
    /** Before a press: look 300 ms after it, from the page itself (a rest of 500 ms zooms). `looked()` gets that look. */
    const lookSoon = () => a.js(`(() => { window.__k = null; ${BAR}.querySelector(".vb-scrub").addEventListener("pointerdown", () => setTimeout(() => { window.__k = ${lookJs()}; }, 300), { once: true }); return true; })()`);
    const looked = async () => { await a.until(`!!window.__k`, 3000); return a.js(`window.__k`); };
    const press = async (x, y) => { await mouse("mouseMoved", x, y); await mouse("mousePressed", x, y); };
    const move = (x, y) => mouse("mouseMoved", x, y, { button: "left", buttons: 1 });
    const holding = () => a.until(`${BAR}.classList.contains("vb-hold") && getComputedStyle(${BAR}.querySelector(".vb-ruler")).opacity === "1"`, 3000);
    const released = () => a.until(`!${BAR}.classList.contains("vb-hold") && getComputedStyle(${BAR}.querySelector(".vb-ruler")).opacity === "0" && getComputedStyle(${BAR}.querySelector(".vb-tip")).display === "none"`, 3000);
    // (timers of the page itself, set at the press: 100 ms comes before the player's 150 ms and 200 ms after it, however busy the machine)
    await a.js(`(() => { const b = ${BAR}; window.__h = {}; b.querySelector(".vb-scrub").addEventListener("pointerdown", () => { for (const ms of [100, 200]) setTimeout(() => { window.__h[ms] = { hold: b.classList.contains("vb-hold"), n: b.querySelector(".vb-ruler").childElementCount, tip: getComputedStyle(b.querySelector(".vb-tip")).display }; }, ms); }, { once: true }); return true; })()`);
    let h6 = await handle("b");
    await lookSoon();
    await press(h6.x, h6.y);
    await a.until(`!!window.__h[200]`, 3000);
    const hh = await a.js(`window.__h`);
    check(!hh[100].hold && hh[100].n === 0 && hh[100].tip === "none", "B pressed for 100 ms: no ruler, no bubble", hh);
    check(hh[200].hold && hh[200].n > 0 && hh[200].tip === "block", "…at 200 ms: both are there", hh);
    let k6 = await looked();
    check(k6.labels.length >= 3 && k6.labels.join() === k6.want.join() && k6.labels.every((s) => /^\d:00$/.test(s)), "the ruler of 10 minutes is labelled in minutes, the step the track's width asks for", k6);
    check(Math.abs(k6.l - k6.track.l) < 0.6 && Math.abs(k6.w - k6.track.w) < 0.6 && k6.h === 24 && k6.b <= k6.bar.t && k6.bar.t - k6.b < 6, "…24 px high just above the bar, as wide as the track", k6);
    check(k6.tip.on && k6.tip.text === "6:00.0" && k6.tip.b <= k6.t && Math.abs(k6.tip.cx - k6.bx) < 2.5, "the bubble over the ruler reads B's time", k6);
    check(k6.at && !k6.at.p && Math.abs(k6.at.x - k6.bx) < 1.5 && k6.range === "none", "a line marks B on the ruler; the range's text is away", k6);
    await mouse("mouseReleased", h6.x, h6.y);
    check(await released(), "released: the ruler and the bubble go");
    check((await L()).b === 360000 && (await look()).range === "block", "…B has not moved and the range's text is back", await L());
    await wait(450); // (not a second tap)
    // the playing position, and the ends of the bar
    let q6 = await at(0.8);
    await lookSoon();
    await press(q6.x, q6.y);
    k6 = await looked();
    check(k6.hold, "holding the bar itself (the playing position) brings the ruler too");
    check(k6.tip.on && /^(7:5\d|8:0\d)\.\d$/.test(k6.tip.text) && k6.at.p && Math.abs(k6.at.x - q6.x) < 1.5, "…with its time and a white line", k6);
    const ends = [];
    for (const f of [0, 1]) { const e6 = await at(f); await move(e6.x, e6.y); await wait(60); ends.push(await look()); }
    check(ends[0].tip.l >= ends[0].bar.l && ends[1].tip.r <= ends[1].bar.r && ends[0].tip.text === "0:00.0" && ends[1].tip.text === "10:00.0", "at the ends of the track the bubble stays inside the bar", ends.map((e) => [e.tip, e.bar]));
    await mouse("mouseReleased", (await at(1)).x, q6.y);
    // a move of more than 4 px is a hold at once
    await a.js(`(() => { const b = ${BAR}, s = b.querySelector(".vb-scrub"), ac = new AbortController(); window.__m = []; window.__ac = ac; let d = null;
      s.addEventListener("pointerdown", (e) => { d = { x: e.clientX, t: performance.now() }; }, { signal: ac.signal });
      s.addEventListener("pointermove", (e) => { if (d && e.buttons) window.__m.push({ dx: Math.round(e.clientX - d.x), since: performance.now() - d.t, hold: b.classList.contains("vb-hold") }); }, { signal: ac.signal }); return true; })()`);
    q6 = await at(0.4);
    await press(q6.x, q6.y);
    await Promise.all([move(q6.x + 3, q6.y), move(q6.x + 10, q6.y)]);
    await a.until(`window.__m.some((m) => m.dx > 4)`, 3000);
    const mv = await a.js(`window.__ac.abort(), window.__m`);
    check(mv.some((m) => m.dx > 4 && m.hold) && mv.every((m) => m.dx > 4 || m.since >= 140 || !m.hold), "a move of 3 px is not a hold yet, one of 10 px is", mv);
    await mouse("mouseReleased", q6.x + 10, q6.y);
    // a short click and a double tap: as before, the ruler never comes
    await a.js(`(() => { const b = ${BAR}; window.__held = false; window.__mo = new MutationObserver(() => { if (b.classList.contains("vb-hold")) window.__held = true; }); window.__mo.observe(b, { attributes: true, attributeFilter: ["class"] }); return true; })()`);
    await wait(450);
    q6 = await at(0.5);
    await click(q6.x, q6.y);
    check(await a.until(`!${V}.seeking && Math.abs(${V}.currentTime - 300) < 3`, 5000), "a short click on the bar moves there", await state());
    h6 = await handle("b");
    await click(h6.x, h6.y);
    check((await L()).b === 360000, "a short click on a handle does nothing", await L());
    await click(h6.x, h6.y);
    check((await L()).b >= 599900, "…the second one in a row puts it back to the end", await L());
    await wait(250);
    check((await a.js(`window.__mo.disconnect(), window.__held`)) === false, "…and the ruler never came for any of them");
    await keyS("ArrowRight", { shiftKey: true });
    await keyS("i");
    check(!(await look()).hold, "the keys bring no ruler");
    await keyS("Backspace");
    const calm = await a.js(`(() => { const e = new MouseEvent("contextmenu", { bubbles: true, cancelable: true }); ${BAR}.querySelector(".vb-scrub").dispatchEvent(e); return { menu: !e.defaultPrevented, select: getComputedStyle(${BAR}).userSelect }; })()`);
    check(!calm.menu && calm.select === "none", "a long press brings no menu and selects nothing", calm);
    await a.s("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    check(parseFloat(await a.js(`getComputedStyle(${BAR}.querySelector(".vb-ruler")).transitionDuration`)) === 0, "with prefers-reduced-motion the ruler comes and goes at once");
    await a.s("Emulation.setEmulatedMedia", { features: [] });
    // ---- the zoom: numbers 4-9 of the 6c list in §14.5
    console.log("6c: the zoom");
    const LEN = 600000;
    /** The zoomed bar as drawn now. */
    const zoom = () => a.js(`(() => { const b = ${BAR}, q = (s) => b.querySelector(s), r = (s) => q(s).getBoundingClientRect(), t = r(".vb-track"), k = r(".vb-knob");
      const shown = (s) => getComputedStyle(q(s)).display !== "none";
      return { view: b.player.view(), loop: b.player.getLoop(), tl: t.left, tw: t.width, ax: r(".vb-h.a .vb-hb").left, bx: r(".vb-h.b .vb-hb").right, kx: k.left + k.width / 2,
        a: shown(".vb-h.a"), b: shown(".vb-h.b"), knob: shown(".vb-knob"), offL: shown(".vb-off.l"), offR: shown(".vb-off.r"), zl: b.classList.contains("zl"), zr: b.classList.contains("zr"),
        mask: getComputedStyle(q(".vb-rail")).maskImage, tip: q(".vb-tip").textContent, hold: b.classList.contains("vb-hold"), labels: [...q(".vb-ruler").querySelectorAll("span")].map((e) => e.textContent),
        dim: [r(".vb-sh.l").width, r(".vb-sh.r").width], band: [r(".vb-band").left - t.left, r(".vb-band").width] }; })()`);
    /** Zoomed all the way: the range in view is 0.1 s for each px of the track (1%). */
    const zoomedIn = () => a.until(`(() => { const v = ${P}.view(), w = ${BAR}.querySelector(".vb-track").getBoundingClientRect().width; return !!v && Math.abs(v.w - w * 100) <= w; })()`, 5000);
    const whole = () => a.until(`${P}.view() === null`, 5000);
    /** Record every frame from the next press on: the range in view, where B's bracket and the playing position are drawn. */
    const record = () => a.js(`(() => { const b = ${BAR}, s = []; window.__z = s; let t0 = null;
      b.querySelector(".vb-scrub").addEventListener("pointerdown", () => { t0 = performance.now(); }, { once: true });
      const f = () => { if (window.__z !== s) return; if (t0 != null) { const v = b.player.view(), k = b.querySelector(".vb-knob").getBoundingClientRect(); s.push({ t: performance.now() - t0, w: v && v.w, x: b.querySelector(".vb-h.b .vb-hb").getBoundingClientRect().right, k: k.left + k.width / 2 }); } requestAnimationFrame(f); };
      requestAnimationFrame(f); return true; })()`);
    const recorded = () => a.js(`(() => { const s = window.__z; window.__z = null; return s; })()`);
    /** What the bar is right after the next event `type` has been through the player's own listener. */
    const after = (type) => a.js(`(() => { window.__after = null; const b = ${BAR}; b.querySelector(".vb-scrub").addEventListener("${type}", () => { window.__after = { view: b.player.view(), knob: getComputedStyle(b.querySelector(".vb-knob")).display !== "none", a: getComputedStyle(b.querySelector(".vb-h.a")).display !== "none" }; }, { once: true }); return true; })()`);
    const settled = () => a.until(`!${V}.seeking`, 5000);
    const range = async (ra, rb, t) => { await a.js(`${P}.setLoopOn(true); ${P}.setLoop(${ra}, ${rb}); ${V}.pause(); ${V}.currentTime = ${t}; true`); await settled(); await wait(450); };
    await a.js(`window.__vib = []; Object.defineProperty(navigator, "vibrate", { configurable: true, value: (x) => { window.__vib.push(x); return true; } }); true`);

    // 4: B, with a mouse
    await range(130000, 384000, 200);
    let g0 = await zoom();
    h6 = await handle("b");
    await record();
    await press(h6.x, h6.y);
    check(await zoomedIn(), "B held still zooms", await zoom());
    await wait(150);
    let z = await zoom(), rec = await recorded();
    const firstW = rec.find((x) => x.w != null), between = rec.filter((x) => x.w != null && x.w > z.view.w * 1.05 && x.w < LEN * 0.95);
    check(firstW && firstW.t >= 480 && between.length >= 2, "…after 500 ms of rest, by a tween", { firstW, between: between.length, n: rec.length });
    check(Math.abs(z.view.w - z.tw * 100) <= z.tw, "…until one px of the track is 0.1 s", z);
    check(Math.abs(z.bx - g0.bx) <= 1 && rec.every((x) => Math.abs(x.x - g0.bx) <= 1) && z.loop.b === 384000, "…B stays where it was on the screen, in every frame, and keeps its time", { was: g0.bx, now: z.bx, xs: [...new Set(rec.map((x) => Math.round(x.x * 10) / 10))] });
    check(z.tip === "6:24.0×" + Math.round(LEN / z.view.w) && z.labels.length >= 3 && z.labels.every((s) => /^[5-7]:\d[05]$/.test(s)), "the bubble says how many times, the ruler is labelled every 5 s", z);
    // 5: what is out of view
    check(!z.a && z.offL && !z.offR && z.b && z.zl && z.zr && z.mask !== "none", "A is out of view: hidden, an arrow at the left end; both ends of the rail fade", z);
    check(z.dim[0] < 0.5 && Math.abs(z.band[0]) < 1 && Math.abs(z.band[0] + z.band[1] - (z.bx - z.tl)) < 1.5, "the band and the dimming follow the range in view", z);
    await move(h6.x + 30, h6.y);
    await wait(150);
    let z2 = await zoom();
    check(near(z2.loop.b, 387000, 100) && z2.view.v0 === z.view.v0 && z2.view.w === z.view.w, "30 px to the right is 3 s", z2);
    await wait(700);
    check((await zoom()).view.w === z2.view.w, "…and resting again does not zoom further");
    await move(z.tl + z.tw + 20, h6.y);
    await wait(500);
    z2 = await zoom();
    check(z2.view.v0 > z.view.v0 + 15000 && z2.loop.b > 402000 && near(z2.loop.b, z2.view.v0 + z2.view.w, 1500) && z2.b, "past the right end of the track the bar flows, B with it", z2);
    await move(z.tl + z.tw / 2, h6.y);
    await wait(100);
    const rest = await zoom();
    await wait(300);
    check((await zoom()).view.v0 === rest.view.v0, "back in the middle it stops", rest);
    await settled();
    check(near(await a.js(`${V}.currentTime * 1000`), rest.loop.b, 400), "the video shows B's frame", rest);
    // letting go
    await a.js(`(() => { const b = ${BAR}; window.__out = null; b.querySelector(".vb-scrub").addEventListener("pointerup", () => { const t0 = performance.now(), ws = []; const f = () => { const v = b.player.view(); if (v) { ws.push(v.w); requestAnimationFrame(f); } else window.__out = { ms: performance.now() - t0, ws }; }; f(); }, { once: true }); return true; })()`);
    await mouse("mouseReleased", z.tl + z.tw / 2, h6.y);
    await a.until(`!!window.__out`, 3000);
    const outw = await a.js(`window.__out`);
    check(outw.ms >= 150 && outw.ms < 800 && outw.ws.length >= 2 && outw.ws.every((w, i) => !i || w >= outw.ws[i - 1]), "released: back to the whole video by a tween of about 200 ms", outw);
    await wait(300);
    z2 = await zoom();
    check(z2.view === null && Math.abs(z2.bx - (z2.tl + z2.tw * z2.loop.b / LEN)) < 1 && z2.a && z2.b && !z2.offL && !z2.offR && !z2.zl && !z2.zr && !z2.hold, "…B at its place on the whole bar, everything back", z2);
    check((await a.js(`window.__vib.length`)) === 0, "a mouse does not vibrate");

    // a press on the way back starts from the whole bar at once
    await range(130000, 384000, 200);
    h6 = await handle("b");
    await press(h6.x, h6.y);
    await zoomedIn();
    await after("pointerdown");
    q6 = await at(0.3);
    await Promise.all([mouse("mouseReleased", h6.x, h6.y), press(q6.x, q6.y)]);
    await a.until(`!!window.__after`, 3000);
    check((await a.js(`window.__after.view`)) === null, "a press while it goes back finds the whole bar", await a.js(`window.__after`));
    await mouse("mouseReleased", q6.x, q6.y);

    // a pointer that is already at an end when the bar zooms rests there: it flows only when pushed further
    await range(130000, 590000, 200);
    h6 = await handle("b");
    await press(h6.x, h6.y);
    await zoomedIn();
    await wait(100);
    z = await zoom();
    await wait(600);
    z2 = await zoom();
    check(h6.x > z.tl + z.tw - 24 && z2.view.v0 === z.view.v0 && z2.loop.b === 590000, "B near the end, held still in the end's zone: nothing moves", { x: h6.x, z, z2 });
    await move(h6.x + 12, h6.y);
    check(await a.until(`${P}.view().v0 + ${P}.view().w >= ${LEN} - 1 && ${P}.getLoop().b >= 599900`, 5000), "…pushed further it flows, and stops at the video's end", await zoom());
    await mouse("mouseReleased", h6.x + 12, h6.y);
    await whole();

    // a handle pushed past the other one: the flow stops with it, and it stays in view 0.5 s (5 px) away
    await range(370000, 384000, 380);
    h6 = await handle("b");
    await press(h6.x, h6.y);
    await zoomedIn();
    await move((await at(0)).x - 30, h6.y);
    await wait(900);
    z = await zoom();
    await wait(300);
    z2 = await zoom();
    check(z2.loop.b === 370500 && z2.b && z2.a && near(z2.bx - z2.ax, 5, 0.6) && z2.view.v0 === z.view.v0, "B pushed past A stops 0.5 s after it, 5 px apart, and the bar does not flow on without it", { z, z2 });
    await mouse("mouseReleased", (await at(0)).x - 30, h6.y);
    await whole();

    // 6: the playing position, while it plays
    await range(130000, 384000, 200);
    await clickSel(".viewer .vb-play");
    await a.until(`!${V}.paused`, 5000);
    q6 = await at(0.5);
    await record();
    await press(q6.x, q6.y);
    check(await zoomedIn(), "the bar itself held still (the playing position) zooms too", await zoom());
    await wait(150);
    z = await zoom();
    rec = await recorded();
    check(Math.abs(z.kx - q6.x) <= 1.5 && rec.slice(2).every((x) => Math.abs(x.k - q6.x) <= 1.5) && /×\d+$/.test(z.tip), "…around it", { x: q6.x, z });
    check(!z.a && !z.b && z.offL && z.offR && z.knob, "…both handles are out of view, an arrow at each end", z);
    await mouse("mouseReleased", q6.x, q6.y);
    check(await a.until(`!${V}.paused && Math.abs(${V}.currentTime - 300) < 5`, 5000), "released: it plays on from there", await state());
    // …and B, while it plays: back to A, which is not in view yet
    await whole();
    h6 = await handle("b");
    await press(h6.x, h6.y);
    await zoomedIn();
    await after("pointerup");
    await mouse("mouseReleased", h6.x, h6.y);
    await a.until(`!!window.__after`, 3000);
    const aw = await a.js(`window.__after`);
    check(aw.view && !aw.knob && !aw.a, "a playing position out of view is hidden (B let go: it plays from A, left of the view)", aw);
    await whole();
    check((await zoom()).knob && await a.until(`!${V}.paused && ${V}.currentTime < 150`, 5000), "…and shows again on the whole bar", await state());
    await a.js(`${V}.pause(); true`);

    // 7: a short video does not zoom
    await closeViewer();
    await openVideo();
    await range(2000, 8000, 3);
    h6 = await handle("b");
    await press(h6.x, h6.y);
    await wait(900);
    z = await zoom();
    check(z.view === null && z.hold && z.labels.length >= 3 && z.a && !z.tip.includes("×"), "12 s held still: the ruler only, no zoom", z);
    await mouse("mouseReleased", h6.x, h6.y);
    await a.js(`${P}.resetLoop(); true`);
    await closeViewer();
    await openVideo(TEN);

    // 9: prefers-reduced-motion: no tween either way; and a press that zoomed is not a tap
    await a.s("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    await range(130000, 384000, 200);
    h6 = await handle("b");
    await record();
    await press(h6.x, h6.y);
    await zoomedIn();
    await wait(100);
    z = await zoom();
    rec = await recorded();
    check(rec.some((x) => x.w != null) && rec.every((x) => x.w == null || x.w === z.view.w), "with prefers-reduced-motion the zoom is there in one frame", rec.map((x) => x.w));
    await a.js(`(() => { window.__up = null; window.__down = null; const s = ${BAR}.querySelector(".vb-scrub"); s.addEventListener("pointerup", () => { window.__up = { t: performance.now(), view: ${P}.view() }; }, { once: true }); s.addEventListener("pointerdown", () => { window.__down = performance.now(); }, { once: true }); return true; })()`);
    await mouse("mouseReleased", h6.x, h6.y);
    await click(h6.x, h6.y);
    const tp = await a.js(`({ view: window.__up && window.__up.view, gap: window.__down - window.__up.t })`);
    check(tp.view === null, "…and gone at once when let go", tp);
    check(tp.gap < 400 && (await L()).b === 384000, "a tap right after a press that zoomed does not send the handle to the end", { tp, loop: await L() });
    await a.s("Emulation.setEmulatedMedia", { features: [] });

    // 8: a finger on a phone
    await closeViewer();
    await a.s("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 2, mobile: false });
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await a.s("Emulation.setEmulatedMedia", { features: [{ name: "pointer", value: "coarse" }, { name: "hover", value: "none" }] });
    await openVideo(TEN);
    await range(130000, 384000, 200);
    const finger = (type, x, y) => a.s("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" || type === "touchCancel" ? [] : [{ x, y }] });
    g0 = await zoom();
    h6 = await handle("b");
    await finger("touchStart", h6.x, h6.y);
    check(await zoomedIn(), "a finger resting on B zooms", await zoom());
    await wait(150);
    z = await zoom();
    check(Math.abs(z.view.w - z.tw * 100) <= z.tw && Math.abs(z.bx - g0.bx) <= 1 && z.loop.b === 384000 && !z.a && z.offL, "…0.1 s a px, B where it was", z);
    check(JSON.stringify(await a.js(`window.__vib`)) === "[10]", "…with a short vibration (where there is one)", await a.js(`window.__vib`));
    const menu = await a.js(`(() => { const e = new MouseEvent("contextmenu", { bubbles: true, cancelable: true }); ${BAR}.querySelector(".vb-h.b").dispatchEvent(e); return e.defaultPrevented; })()`);
    check(menu === true, "…and no context menu from the long press");
    await finger("touchMove", h6.x + 30, h6.y);
    await wait(150);
    check(near((await L()).b, 387000, 100), "a finger: 30 px is 3 s", await L());
    await finger("touchMove", z.tl + z.tw - 28, h6.y);
    await wait(100);
    z2 = await zoom();
    await wait(700);
    check((await zoom()).view.v0 > z2.view.v0, "a finger 28 px inside the end flows already (its zone is 32 px)", { z2, now: await zoom() });
    await finger("touchMove", z.tl + z.tw + 14, h6.y + 90); // past the end and off the bar: only x counts
    await wait(500);
    z2 = await zoom();
    check(z2.view.v0 > z.view.v0 + 8000 && z2.loop.b > 395000, "…and past the end, also off the bar", z2);
    await finger("touchEnd");
    check(await whole(), "lifted: the whole video again");
    check(await a.js(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${TEN}`), "…and the viewer has not gone anywhere");
    await range(130000, 384000, 200);
    h6 = await handle("b");
    await finger("touchStart", h6.x, h6.y);
    await zoomedIn();
    await finger("touchCancel");
    check(await whole() && !(await zoom()).hold, "a cancelled touch (a call comes in) lets go the same way", await zoom());
    await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
    await a.s("Emulation.setEmulatedMedia", { features: [] });
    // a mouse 28 px inside the end does not flow (its zone is 24 px)
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    await wait(300);
    await range(130000, 384000, 200);
    h6 = await handle("b");
    await press(h6.x, h6.y);
    await zoomedIn();
    z = await zoom();
    await move(z.tl + z.tw - 28, h6.y);
    await wait(100);
    z2 = await zoom();
    await wait(500);
    check((await zoom()).view.v0 === z2.view.v0, "a mouse 28 px inside the end does not flow", { z2, now: await zoom() });
    await mouse("mouseReleased", z.tl + z.tw - 28, h6.y);
    await whole();
    await a.js(`delete navigator.vibrate; true`);

    // a clip (the bar of a window): the ruler counts from the clip's start
    await a.js(`${P}.setLoop(300000, 360000); true`);
    await clickSel(".viewer .slide:nth-child(2) .vb-addclip");
    check(await a.until(`S.lib.items.some((i) => i.clip) && document.querySelector(".viewer").dataset.id === S.lib.items.find((i) => i.clip).id && ${BAR} && !${BAR}.hidden && ${BAR}.player.windowed`, 20000), "a one minute clip of it (5:00–6:00) opens");
    q6 = await at(0.5);
    await lookSoon();
    await press(q6.x, q6.y);
    k6 = await looked();
    check(/^0:(05|10)$/.test(k6.labels[0]) && k6.labels.every((s) => /^0:\d\d$/.test(s)) && /^0:(29|30)\.\d$/.test(k6.tip.text), "its ruler and bubble count from the clip's start", k6);
    await mouse("mouseReleased", q6.x, q6.y);
    await a.s("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 1, mobile: false });
    await wait(400);
    q6 = await at(0.5);
    await press(q6.x, q6.y);
    check(await zoomedIn(), "the clip's minute zooms on a phone's track", await zoom());
    await wait(100);
    z = await zoom();
    check(z.view.v0 >= 0 && z.view.v0 + z.view.w <= 60000 && z.labels.every((s) => /^0:\d\d$/.test(s)) && /^0:(29|30)\.\d×2$/.test(z.tip), "…inside the clip, in its own times", z);
    await mouse("mouseReleased", q6.x, q6.y);
    await closeViewer();
    await a.s("Emulation.setDeviceMetricsOverride", { width: 420, height: 860, deviceScaleFactor: 1, mobile: false });

    // ---------------------------------------------------------------- 7. the jump from B back to A, measured
    console.log("7: the jump from B back to A");
    const hitch = (ms) => a.js(`new Promise((res) => { const v = ${V}; const rec = []; const t0 = performance.now(); const cb = (now, m) => { rec.push([now, m.mediaTime]); if (now - t0 > ${ms}) res(rec); else v.requestVideoFrameCallback(cb); }; v.requestVideoFrameCallback(cb); })`);
    const gaps = (rec) => {
      const dts = rec.slice(1).map((r, i) => r[0] - rec[i][0]).sort((x, y) => x - y), norm = dts[Math.floor(dts.length / 2)];
      const jumps = [];
      for (let i = 1; i < rec.length; i++) if (rec[i][1] < rec[i - 1][1] - 0.5) jumps.push(rec[i][0] - rec[i - 1][0]);
      return { frame: +norm.toFixed(1), jumps: jumps.map((x) => Math.round(x)), worst: jumps.length ? Math.round(Math.max(...jumps)) : null };
    };
    const hasVFC = await a.js(`typeof HTMLVideoElement.prototype.requestVideoFrameCallback === "function"`);
    for (const [id, name, ra, rb] of [[VID, "keyframe every second, A on a keyframe (2.0–4.0)", 2000, 4000], [VID, "keyframe every second, A between keyframes (2.5–4.5)", 2500, 4500], [LNG, "one keyframe only, 720p, A in the middle (6.5–8.5)", 6500, 8500]]) {
      await openVideo(id);
      await a.js(`${P}.setLoop(${ra}, ${rb}); ${V}.currentTime = ${ra / 1000 + 0.2}; true`);
      await a.until(`!${V}.seeking`, 8000);
      await clickSel(".viewer .vb-play");
      await a.until(`!${V}.paused`, 5000);
      await wait(300);
      if (hasVFC) {
        const g2 = gaps(await hitch(7000));
        console.log(`  info  loop jump, ${name}: normal frame gap ${g2.frame} ms, jumps (last frame before B → first frame at A) ${JSON.stringify(g2.jumps)} ms, worst ${g2.worst} ms`);
        check(g2.jumps.length >= 2 && g2.worst < 1500, "the loop keeps going and the longest jump stays under 1.5 s", g2);
      } else check(true, "(no requestVideoFrameCallback here: the jump is not measured)");
      await closeViewer();
    }
    await a.js(`Object.defineProperty(DS, "caps", window.__capsDesc); true`);

    // ---------------------------------------------------------------- 8. the range's buttons are not in the bar's row
    console.log("8: the scrub bar keeps its width; the range's buttons float beside the bar");
    const screen = async (width, height, deviceScaleFactor = 1) => { await a.s("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor, mobile: false }); await wait(300); };
    /** The scrub bar's box and the capsule's, as drawn now. */
    const geom = () => a.js(`(() => { const b = ${BAR}, q = (s) => { const e = b.querySelector(s); if (!e) return null; const x = e.getBoundingClientRect(); return { l: x.left, r: x.right, t: x.top, b: x.bottom, w: x.width, h: x.height }; };
      const c = b.querySelector(".vb-cap"), o = b.getBoundingClientRect(), s = c && getComputedStyle(c);
      return { scrub: q(".vb-scrub"), cap: q(".vb-cap"), full: q(".vb-full"), range: q(".vb-range"), bar: { l: o.left, r: o.right, t: o.top, b: o.bottom }, seen: !!s && s.visibility === "visible" && s.display !== "none", op: s && s.opacity, dur: s && s.transitionDuration, W: innerWidth }; })()`);
    const states = [["the whole video", `${P}.setLoopOn(true); ${P}.resetLoop()`], ["a narrow range", `${P}.setLoop(3000, 7000)`], ["the loop off", `${P}.setLoopOn(false)`], ["the loop on again", `${P}.setLoopOn(true)`], ["reset", `${P}.resetLoop()`]];
    for (const [name, w, h] of [["a wide window", 1100, 700], ["a window the bar fills", 800, 700], ["a phone", 360, 780]]) {
      await screen(w, h);
      await openVideo();
      const got = [];
      for (const [what, js] of states) { await a.js(`${js}; true`); await wait(260); got.push({ what, ...(await geom()).scrub }); }
      check(got.every((x) => x.w === got[0].w && x.l === got[0].l && x.t === got[0].t), `${name}: the scrub bar's box is the same with the whole video, a narrow range and the loop off`, got);
      await closeViewer();
    }

    // -- dragging B across the end of the bar: the state changes once, at one place, and stays while the pointer is held
    await screen(1100, 700);
    await openVideo();
    await a.js(`${P}.setLoopOn(true); ${P}.resetLoop(); true`);
    const hb8 = await handle("b");
    const seen = [];
    const dragTo = async (dx, dy = 0) => { await mouse("mouseMoved", hb8.x + dx, hb8.y + dy, { button: "left", buttons: 1 }); await wait(30); seen.push(await a.js(`(() => { const l = ${P}.getLoop(); return { dx: ${dx}, narrow: l.narrow, b: l.b, w: ${BAR}.querySelector(".vb-scrub").getBoundingClientRect().width }; })()`)); };
    await mouse("mouseMoved", hb8.x, hb8.y); await mouse("mousePressed", hb8.x, hb8.y);
    for (let dx = -1; dx >= -14; dx--) await dragTo(dx);
    const flips = (xs) => xs.filter((x, i) => i && x.narrow !== xs[i - 1].narrow).length;
    check(!seen[0].narrow && seen[seen.length - 1].narrow && flips(seen) === 1 && seen.every((x, i) => !i || x.b <= seen[i - 1].b), "B dragged inwards pixel by pixel: the range turns narrow once and does not go back", seen);
    check(seen.every((x) => x.w === seen[0].w), "…the scrub bar's width does not change on the way", seen);
    const edgeAt = seen.find((x) => x.narrow).dx;
    seen.length = 0;
    for (let i = 0; i < 8; i++) await dragTo(edgeAt, i % 2);
    check(seen.every((x) => x.narrow && x.b === seen[0].b), "held just past the edge: the state stays narrow", seen);
    seen.length = 0;
    for (let i = 0; i < 8; i++) await dragTo(0, i % 2);
    check(seen.every((x) => !x.narrow), "back at the end: it stays the whole video", seen);
    await mouse("mouseReleased", hb8.x, hb8.y);

    // -- where the capsule is
    await a.js(`${P}.setLoop(3000, 7000); true`);
    await wait(300);
    let gm = await geom();
    check(gm.seen && gm.op === "1" && gm.cap.l >= gm.bar.r && gm.cap.r <= gm.W && Math.abs((gm.cap.t + gm.cap.b) / 2 - (gm.bar.t + gm.bar.b) / 2) < 1.5, "a wide window: the capsule is to the right of the bar, level with it", gm);
    check(await a.js(`(() => { const c = ${BAR}.querySelector(".vb-cap"); return !!c.querySelector(".vb-reset") && !!c.querySelector(".vb-clip .vb-addclip") && [...c.querySelectorAll(".vb-btn")].every((e) => { const r = e.getBoundingClientRect(); return r.width >= 44 && r.height >= 44; }); })()`), "…with the reset button and the add-clip button, 44 px each");
    check(/0\.18s/.test(gm.dur), "it slides and fades in and out", gm.dur);
    await a.s("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    check((await geom()).dur.split(",").every((d) => parseFloat(d) === 0), "…at once with prefers-reduced-motion", (await geom()).dur);
    await a.s("Emulation.setEmulatedMedia", { features: [] });
    await a.js(`${P}.resetLoop(); true`);
    check(await a.until(`getComputedStyle(${BAR}.querySelector(".vb-cap")).visibility === "hidden"`, 2000), "the whole video: no capsule");
    await a.js(`${P}.setLoop(3000, 7000); true`);

    await screen(800, 700);
    gm = await geom();
    check(gm.seen && gm.cap.b <= gm.bar.t && Math.abs(gm.cap.r - gm.bar.r) < 1.5 && gm.cap.r <= gm.W, "a window the bar fills: the capsule is above the bar's right end", gm);
    await clickSel(".viewer .vb-rate");
    check(await a.until(`getComputedStyle(${BAR}.querySelector(".vb-cap")).visibility === "hidden"`, 2000), "…out of the way of the speeds");
    await clickSel(".viewer .vb-rate");
    check(await a.until(`getComputedStyle(${BAR}.querySelector(".vb-cap")).visibility === "visible"`, 2000), "…and back");
    const ha8 = await handle("a");
    await mouse("mouseMoved", ha8.x, ha8.y); await mouse("mousePressed", ha8.x, ha8.y);
    await mouse("mouseMoved", ha8.x + 8, ha8.y, { button: "left", buttons: 1 });
    check(await a.until(`getComputedStyle(${BAR}.querySelector(".vb-cap")).visibility === "hidden"`, 2000), "…and out of the way of a dragged handle's bubble");
    await mouse("mouseReleased", ha8.x + 8, ha8.y);
    check(await a.until(`getComputedStyle(${BAR}.querySelector(".vb-cap")).visibility === "visible"`, 2000), "…and back after the drag");

    await screen(360, 780, 3);
    await wait(300);
    gm = await geom();
    check(gm.seen && gm.full && gm.cap.b <= gm.bar.t && gm.cap.r <= gm.full.l && gm.cap.l >= 0 && Math.abs((gm.cap.t + gm.cap.b) / 2 - (gm.full.t + gm.full.b) / 2) < 1.5, "a phone: the capsule is above the bar, left of the full screen button", gm);
    check(gm.range && gm.range.w > 0 && gm.range.r <= gm.cap.l, "…and clear of the range's text", gm);
    // (an item from a web page has "원본 링크에서 보기" above the bar: it goes above the capsule, and stays there while a handle is held)
    await a.js(`document.querySelector("#v-src").innerHTML = sourceLink("https://example.com/post", "pill photo st"); true`);
    const link = () => a.js(`(() => { const r = document.querySelector("#v-src .src-link").getBoundingClientRect(); return { t: r.top, b: r.bottom }; })()`);
    let ln = await link();
    check(ln.b <= gm.cap.t, "…and the source link is above it", { ln, cap: gm.cap });
    const hs8 = await handle("a");
    await mouse("mouseMoved", hs8.x, hs8.y); await mouse("mousePressed", hs8.x, hs8.y);
    await mouse("mouseMoved", hs8.x + 8, hs8.y, { button: "left", buttons: 1 });
    check((await link()).t === ln.t, "…which does not jump while a handle is dragged", await link());
    await mouse("mouseReleased", hs8.x + 8, hs8.y);
    await screen(320, 640);
    gm = await geom();
    check(gm.range && gm.range.r <= gm.cap.l && gm.cap.r <= gm.full.l && gm.cap.l >= 0, "320 px wide: still nothing over anything (the range's text takes two lines)", gm);

    // -- the ruler takes the strip above the bar: what floats there makes way while it shows
    /** The ruler's box and the capsule's, and whether each thing that can be in the same place is drawn. */
    const above = () => a.js(`(() => { const b = ${BAR}, seen = (e) => !!e && getComputedStyle(e).visibility === "visible" && getComputedStyle(e).display !== "none", box = (e) => { const x = e.getBoundingClientRect(); return { l: x.left, r: x.right, t: x.top, b: x.bottom }; };
      const ru = b.querySelector(".vb-ruler"), cap = b.querySelector(".vb-cap"), full = b.querySelector(".vb-full"), tip = b.querySelector(".vb-tip"), link = document.querySelector("#v-src .src-link");
      const x = box(ru), c = box(cap);
      return { hold: b.classList.contains("vb-hold"), up: b.classList.contains("cap-up"), ru: x, cap: c, tip: box(tip), cross: x.l < c.r && c.l < x.r && x.t < c.b && c.t < x.b, capSeen: seen(cap), fullSeen: seen(full), linkSeen: seen(link), W: innerWidth }; })()`);
    const touchAt = (type, x, y) => a.s("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y }] });
    for (const [name, w, h, finger] of [["a wide window", 1100, 700, false], ["a window the bar fills", 800, 700, false], ["a phone", 360, 780, true], ["320 px wide", 320, 640, true]]) {
      await screen(w, h, finger ? 2 : 1);
      if (finger) await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
      for (const what of ["the bar", "handle A"]) {
        await wait(450); // (not a second tap on the handle)
        const c = what === "the bar" ? await at(0.5) : await handle("a");
        if (finger) await touchAt("touchStart", c.x, c.y); else { await mouse("mouseMoved", c.x, c.y); await mouse("mousePressed", c.x, c.y); }
        await a.until(`${BAR}.classList.contains("vb-hold") && getComputedStyle(${BAR}.querySelector(".vb-ruler")).opacity === "1"`, 3000);
        const v = await above();
        // (above the bar it makes way, as for the speeds; on a phone, where the track is as wide as the bar, it would cover the ruler)
        check(v.hold && (v.up ? !v.capSeen && (!finger || v.cross) : !v.cross && v.capSeen),`${name}, ${what} held: the capsule is not drawn over the ruler (${v.up ? "above the bar: it makes way" : "beside the bar: it stays"})`, v);
        check(!(finger && v.fullSeen) && !v.linkSeen && v.tip.l >= 0 && v.tip.r <= v.W && v.tip.b <= v.ru.t, "…nor the full screen button or the source link; the bubble is above the ruler, on the screen", v);
        if (finger) await touchAt("touchEnd"); else await mouse("mouseReleased", c.x, c.y);
        check(await a.until(`!${BAR}.classList.contains("vb-hold") && getComputedStyle(${BAR}.querySelector(".vb-cap")).visibility === "visible"`, 3000), "…and the capsule is back after the release");
      }
      if (finger) await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
    }
    await a.js(`${P}.resetLoop(); true`);
    await closeViewer();

    // -- B held and zoomed on a 10 minute video, a wide window (a mouse) and a phone (a finger)
    for (const [name, w, h, dpr, finger] of [["desktop", 1100, 700, 1, false], ["phone", 390, 780, 2, true]]) {
      await screen(w, h, dpr);
      if (finger) {
        await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
        await a.s("Emulation.setEmulatedMedia", { features: [{ name: "pointer", value: "coarse" }, { name: "hover", value: "none" }] });
      }
      await openVideo(TEN);
      await a.js(`${P}.setLoopOn(true); ${P}.setLoop(130000, 384000); ${V}.currentTime = 200; true`);
      await a.until(`!${V}.seeking`, 5000);
      await wait(500);
      const c = await handle("b");
      if (finger) await touchAt("touchStart", c.x, c.y); else { await mouse("mouseMoved", c.x, c.y); await mouse("mousePressed", c.x, c.y); }
      await zoomedIn();
      await a.until(`!${V}.seeking`, 5000);
      await wait(300);
      const held = await zoom();
      check(/^6:24\.0×\d+$/.test(held.tip) && held.labels.length >= 3, `${name}: B held on the 10 minute video, ${held.tip}, ${(held.view.w / 1000).toFixed(1)} s in view (${held.labels.join(" ")})`, held);
      if (SHOTS) fs.writeFileSync(path.join(SHOTS, `zoom-${name}.png`), Buffer.from((await a.s("Page.captureScreenshot", { format: "png" })).result.data, "base64"));
      if (finger) {
        await touchAt("touchEnd");
        await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
        await a.s("Emulation.setEmulatedMedia", { features: [] });
      } else await mouse("mouseReleased", c.x, c.y);
      await a.js(`${P}.resetLoop(); true`);
      await closeViewer();
    }
    await screen(420, 860);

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
console.log(fails ? `${fails} failed` : "player_bar: all passed");
process.exit(fails ? 1 : 0);
