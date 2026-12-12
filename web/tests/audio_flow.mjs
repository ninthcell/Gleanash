// Audio in the viewer: an mp3 / wav / ogg file plays with the same app bar, AB loop,
// keys and "＋클립" as a video, in real headless Edge with the app as deployed (the phone's / PWA's path: core.wasm in the page,
// the original streamed through the service worker). Input goes in through CDP, so clicks are real events.
//  1. each of mp3, wav and ogg opens on an audio slide (a note, the name, the length), plays, and its bar is the video's
//     (loop on, handles, no full screen button, the bar stays on screen while it plays)
//  2. the loop: a narrowed range repeats (the position stays inside it, one lap or more), loop off ends at the end;
//     `,` and `.` move by 0.1 s; holding the scrub bar brings the ruler
//  3. "＋클립": one clip record (original id, span in ms, mp3 type, no preview, name, hash), the viewer slides to it, the
//     toast has [원본으로], the clip plays only its span; [원본으로] opens the original with that range
//  4. the grid: an audio card with a note; the clip's card too
//  5. a type the browser has no decoder for, and a file that is not audio at all, say "cannot play" (no bar)
//  6. the original gone: the clip says so, with no bar
//  7. a phone's width
//  Screenshots (the evidence of the task): `--shots=<dir>`.
//
//   node web/tests/audio_flow.mjs [browser.exe] [--shots=dir]
// Needs ffmpeg for the test files (the steps are skipped without it).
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
const PW = "audio flow password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-audio-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }

// 12 s of a tone that rises every second (so a position can be heard / told apart), as mp3, wav and ogg.
let haveAudio = true;
const FILES = { mp3: ["libmp3lame", "-b:a", "128k"], wav: ["pcm_s16le"], ogg: ["libvorbis", "-q:a", "4"] };
try {
  for (const [ext, codec] of Object.entries(FILES)) {
    execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "aevalsrc=0.4*sin(2*PI*(300+80*floor(t))*t):s=44100:d=12", "-c:a", codec[0], ...codec.slice(1), path.join(OUT, "tone." + ext)]);
  }
} catch (_) { haveAudio = false; console.log("  (no ffmpeg or encoder: the audio steps are skipped)"); }

const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base });
try {
  const a = await br.tab();
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "오디오"; document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#pw2").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  check(await a.until(`!!navigator.serviceWorker.controller`, 30000), "the service worker controls the page");

  if (haveAudio) {
    const shot = async (name) => {
      if (!SHOTS) return;
      const r = await a.s("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
    };
    // the files are added as the picker would: a File with no preview (an audio file has no picture)
    const ids = await a.js(`(async () => {
      const out = {};
      for (const [ext, type] of [["mp3", "audio/mpeg"], ["wav", "audio/wav"], ["ogg", "audio/ogg"]]) {
        const bl = await (await fetch("/tone." + ext)).blob();
        const f = new File([bl], "tone_" + ext + "." + ext, { type });
        out[ext] = await addLocalFile(f, {}, await makePreview(f));
      }
      // a type this browser has no decoder for (it is still audio by name and type), and a file named .mp3 that is not audio
      out.wma = await addLocalFile(new File([new Uint8Array(4000)], "old_song.wma", { type: "audio/x-unplayable" }), {}, null);
      out.bad = await addLocalFile(new File([new Uint8Array(6000).fill(7)], "broken.mp3", { type: "audio/mpeg" }), {}, null);
      await refreshLib();
      return out;
    })()`);
    check(ids && ids.mp3 && ids.wav && ids.ogg && ids.wma && ids.bad, "mp3, wav, ogg and two bad files added", ids);
    const items = await a.js(`S.lib.items.map((i) => ({ id: i.id, ext: i.ext, mime: i.mime, has_thumb: i.has_thumb, size: i.size }))`);
    check(items.filter((i) => i.mime.startsWith("audio/")).length === 5 && items.every((i) => !i.has_thumb), "all five are audio items with no preview", items);
    await a.js(`audioMuted = true; localStorage.removeItem("vloop"); true`); // (a later play needs no activation)

    const center = async (sel) => a.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2, w: r.width, h: r.height }; })()`);
    const mouse = (type, x, y) => a.s("Input.dispatchMouseEvent", { type, x, y, button: type === "mouseMoved" ? "none" : "left", clickCount: 1 });
    const clickSel = async (sel) => { const c = await center(sel); await mouse("mouseMoved", c.x, c.y); await mouse("mousePressed", c.x, c.y); await mouse("mouseReleased", c.x, c.y); return c; };
    const V = `document.querySelector(".viewer .slide:nth-child(2) audio[data-orig]")`;
    const BAR = `document.querySelector(".viewer .slide:nth-child(2) .vbar")`;
    const P = `${BAR}.player`;
    const L = () => a.js(`${P}.getLoop()`);
    const near = (x, y, tol) => typeof x === "number" && Math.abs(x - y) <= tol;
    const viewerId = () => a.js(`document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id`);
    const barReady = (id) => a.until(`(() => { const v = ${V}, b = ${BAR}; return document.querySelector(".viewer").dataset.id === ${JSON.stringify(id)} && v && v.readyState >= 2 && b && !b.hidden && !!b.player; })()`, 30000);
    const clips = () => a.js(`S.lib.items.filter((i) => i.clip).map((i) => ({ id: i.id, name: i.name, clip: i.clip, ch: i.ch, has_thumb: i.has_thumb, size: i.size, ext: i.ext, mime: i.mime }))`);
    const openAt = async (id) => { await a.js(`openViewer(S.list.findIndex((x) => x.id === ${JSON.stringify(id)}))`); return barReady(id); };
    const closeViewer = async () => { await a.js(`document.querySelector("#v-back") && document.querySelector("#v-back").click()`); await wait(400); };
    const sample = (ms) => a.js(`new Promise((res) => { const v = ${V}; const out = []; const t0 = performance.now(); const id = setInterval(() => { out.push(v.currentTime); if (performance.now() - t0 > ${ms}) { clearInterval(id); res(out); } }, 15); })`);
    const laps = (xs) => xs.filter((x, i) => i && xs[i - 1] - x > 1).length;
    const listIds = () => a.js(`S.list.map((x) => x.id)`);
    const keyOf = (k) => `${P}.key({ key: ${JSON.stringify(k)}, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, repeat: false })`;

    await mouse("mouseMoved", 3, 3); await mouse("mousePressed", 3, 3); await mouse("mouseReleased", 3, 3); // a real click: the page has had a gesture (the test calls `play()` itself below)

    // ---------------------------------------------------------------- 1. each format opens, plays, has the video's bar
    console.log("1: mp3, wav, ogg");
    for (const ext of ["mp3", "wav", "ogg"]) {
      check(await openAt(ids[ext]), `${ext}: opens on an audio slide with its bar up`);
      const st = await a.js(`(() => { const s = document.querySelector(".viewer .slide:nth-child(2)"), v = ${V}; return { hero: !!s.querySelector(".aud-hero svg"), name: s.querySelector(".aud-name").textContent, len: s.querySelector(".aud-len").textContent, dur: v.duration, src: v.currentSrc.slice(0, 40), controls: v.controls, full: !!s.querySelector(".vb-full"), loopOn: ${P}.getLoop().on, handles: s.querySelectorAll(".vb-h").length }; })()`);
      check(st.hero && st.name === `tone_${ext}` && /^· 0:1[12]$/.test(st.len), `${ext}: a note, the name and the length (${st.len})`, st);
      check(near(st.dur, 12, 0.3), `${ext}: the browser knows the length (12 s)`, st.dur);
      check(st.src.includes("/__orig/") && !st.controls && !st.full && st.loopOn && st.handles === 2, `${ext}: streamed by the service worker, no browser controls, no full screen, loop on, two handles`, st);
      await a.js(`${V}.play(); true`);
      check(await a.until(`${V}.currentTime > 0.6`, 8000), `${ext}: plays`);
      await a.js(`${V}.pause(); true`);
      if (ext === "mp3") {
        // the bar stays on screen while it plays (a video's hides after 3 s)
        await a.js(`${V}.play(); true`);
        await mouse("mouseMoved", 5, 5);
        await wait(3800);
        check(await a.js(`${BAR}.classList.contains("on") && getComputedStyle(${BAR}).opacity === "1" && !${V}.paused`), "mp3: the bar is still there after 3.8 s of playing (no auto-hide on audio)");
        await shot("1-audio-viewer-loop-on");
        await a.js(`${V}.pause(); true`);
      }
      await closeViewer();
    }

    // ---------------------------------------------------------------- 2. the loop and the keys
    console.log("2: the loop");
    check(await openAt(ids.mp3), "the mp3 opens");
    await a.js(`${P}.setLoop(3000, 6000); ${V}.currentTime = 2.5; ${V}.play(); true`);
    check(await a.until(`${V}.currentTime >= 3.0`, 5000), "it plays on (into the range)");
    const xs = await sample(7500);
    check(Math.min(...xs.slice(3)) > 2.9 && Math.max(...xs) < 6.05, "the position stays inside 3.0–6.0 s", { min: Math.min(...xs), max: Math.max(...xs) });
    check(laps(xs) >= 2, "…and starts over at 3.0 s (2 laps or more in 7.5 s)", laps(xs));
    const lp = await L();
    check(lp.on && lp.a === 3000 && lp.b === 6000 && lp.narrow, "the bar's range is 3.0–6.0 s, narrow", lp);
    await a.js(`${V}.pause(); true`);
    // `,` and `.` move by 0.1 s (a frame has no meaning here)
    await a.js(`${P}.setLoopOn(false); ${V}.currentTime = 5.0; true`);
    await a.until(`!${V}.seeking`, 3000);
    check(await a.js(`${keyOf(".")}`) === true, "`.` is the bar's key");
    await a.until(`!${V}.seeking`, 3000);
    check(near(await a.js(`${V}.currentTime`), 5.1, 0.02), "`.` goes 0.1 s on", await a.js(`${V}.currentTime`));
    await a.js(`${keyOf(",")}; ${keyOf(",")}; true`);
    await a.until(`!${V}.seeking`, 3000);
    check(near(await a.js(`${V}.currentTime`), 4.9, 0.02), "`,` twice goes 0.2 s back", await a.js(`${V}.currentTime`));
    // the speed: the same button on audio
    check(await a.js(`(() => { const b = ${BAR}, v = ${V}; b.querySelector(".vb-rate").click(); b.querySelector('.vb-rt[data-r="1.5"]').click(); return v.playbackRate === 1.5 && v.defaultPlaybackRate === 1.5 && b.querySelector(".vb-rate").textContent === "1.5×" && ${P}.setRate(1); })()`), "the speed: 1.5× from the bar's button, and back to 1×");
    // the ruler: the same on audio, where it and the bubble are all there is to see
    const sc = await center(".viewer .slide:nth-child(2) .vb-scrub");
    await mouse("mouseMoved", sc.x, sc.y); await mouse("mousePressed", sc.x, sc.y);
    check(await a.until(`${BAR}.classList.contains("vb-hold") && ${BAR}.querySelectorAll(".vb-ruler span").length >= 3 && getComputedStyle(${BAR}.querySelector(".vb-tip")).display === "block"`, 3000), "holding the scrub bar brings the ruler and the bubble");
    await mouse("mouseReleased", sc.x, sc.y);
    // loop off: it plays to the end of the file and stops
    await a.js(`${P}.resetLoop(); ${V}.currentTime = 10.5; ${V}.play(); true`);
    check(await a.until(`${V}.paused || ${V}.ended`, 6000), "with the loop off it stops at the end");
    check(near(await a.js(`${V}.currentTime`), 12, 0.3), "…at the end of the file", await a.js(`${V}.currentTime`));
    await a.js(`${P}.setLoopOn(true); true`);
    await a.js(`localStorage.setItem("vloop", "1"); true`);

    // ---------------------------------------------------------------- 3. ＋클립
    console.log("3: add a clip");
    check(await a.js(`!!document.querySelector(".viewer .vb-clip .vb-addclip") && !document.querySelector(".viewer .vb-cap").classList.contains("on")`), "the button is in the bar's capsule, hidden while the range is the whole file");
    const scrubBox = () => a.js(`(() => { const r = ${BAR}.querySelector(".vb-scrub").getBoundingClientRect(); return [r.left, r.width]; })()`);
    const whole = await scrubBox();
    await a.js(`${P}.setLoop(3000, 8000); true`);
    check(await a.js(`document.querySelector(".viewer .vb-cap").classList.contains("on")`), "a narrower range shows it");
    check(JSON.stringify(await scrubBox()) === JSON.stringify(whole), "…and the audio's scrub bar keeps its width", { whole, narrow: await scrubBox() });
    await shot("2-audio-range-narrowed-add-clip");
    const before = await listIds();
    await clickSel(".viewer .slide:nth-child(2) .vb-addclip");
    check(await a.until(`S.lib.items.some((i) => i.clip)`, 20000), "one clip record is written");
    const cl = await clips();
    check(cl.length === 1 && cl[0].clip.src === ids.mp3 && cl[0].clip.a === 3000 && cl[0].clip.b === 8000 && cl[0].size === 0 && cl[0].ext === "mp3" && cl[0].mime === "audio/mpeg", "…of this file, 3000–8000 ms, mp3, no original of its own", cl);
    check(cl[0].has_thumb === false && cl[0].name === "tone_mp3 0:03–0:08" && !!cl[0].ch && !!cl[0].clip.sch, "…no preview, the name and the hashes", cl[0]);
    const CID = cl[0].id;
    check(await a.until(`document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${JSON.stringify(CID)}`, 10000), "the viewer slides to the clip");
    const after = await listIds();
    check(after.indexOf(CID) === after.indexOf(ids.mp3) + 1 && after.length === before.length + 1, "the clip is right after the original in the list", { before, after });
    await wait(300);
    check(await a.js(`(() => { const t = document.querySelector("#toast"); return !!t && t.classList.contains("show") && !!t.querySelector(".tact") && /클립을 추가/.test(t.textContent); })()`), "the toast says it and has [원본으로]");
    check(await a.js(`(() => { const p = document.querySelector("#v-orig"); return !p.hidden && /tone_mp3/.test(p.textContent); })()`), "the pill names the original");
    check(await barReady(CID), "the clip's bar is up");
    check(await a.until(`!${V}.paused`, 15000), "the clip plays by itself");
    await shot("3-audio-clip-opened-with-toast"); // (the toast is still up: it stays 6 s)
    const st = await L();
    check(st.dur === 5000 && st.a === 0 && st.b === 5000 && !st.narrow && st.on, "its bar counts the span: 0:00–0:05", st);
    check(await a.js(`${BAR}.querySelector(".vb-dur").textContent === "0:05" && ${P}.origin === 3000 && ${V}.loop === false && /0:05/.test(document.querySelector(".viewer .slide:nth-child(2) .aud-len").textContent)`), "…the length shows 0:05 (on the bar and under the name)");
    const ys = await sample(6500);
    check(Math.min(...ys.slice(2)) > 2.9 && Math.max(...ys) < 8.05 && laps(ys) >= 1, "the clip plays only 3.0–8.0 s of the file and repeats", { min: Math.min(...ys), max: Math.max(...ys), laps: laps(ys) });
    // the same span again is that clip
    await a.js(`${P}.setLoop(1000, 3000); true`);
    await clickSel(".viewer .slide:nth-child(2) .vb-addclip");
    check(await a.until(`S.lib.items.filter((i) => i.clip).length === 2`, 20000), "a clip of the clip is written");
    const cl2 = (await clips()).find((c) => c.id !== CID);
    check(cl2 && cl2.clip.src === ids.mp3 && cl2.clip.a === 4000 && cl2.clip.b === 6000, "…naming the real original (4000–6000 on its timeline)", cl2);
    await barReady(cl2.id);
    await a.js(`document.querySelector("#toast .tact").click(); true`);
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${JSON.stringify(ids.mp3)}`, 10000), "[원본으로] opens the original");
    await barReady(ids.mp3);
    const o1 = await L();
    check(o1.on && o1.a === 4000 && o1.b === 6000 && o1.narrow, "…with the range set to the clip's A and B (4.0–6.0 s)", o1);
    check(await a.js(`${V}.paused`), "(paused, as an original opens)");
    await a.js(`${P}.setLoop(3000, 8000); true`);
    await clickSel(".viewer .slide:nth-child(2) .vb-addclip");
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${JSON.stringify(CID)}`, 15000), "the same span again goes to the clip that is there");
    check((await clips()).length === 2, "…no new record", (await clips()).length);
    await closeViewer();

    // ---------------------------------------------------------------- 4. the grid
    console.log("4: the grid");
    await a.js(`S.view = "all"; S.sort = "added"; refresh(); true`);
    await wait(1200);
    check(await a.js(`document.querySelectorAll("#content .card .ph.aud svg").length >= 5`), "audio items have a card with a note", await a.js(`document.querySelectorAll("#content .card .ph.aud").length`));
    check(await a.js(`[...document.querySelectorAll("#content .card .ph.aud")].some((n) => /MP3/i.test(n.textContent) && /tone_mp3/.test(n.textContent))`), "…the type and the name under it");
    await shot("4-grid-audio-cards");

    // ---------------------------------------------------------------- 5. what the browser cannot play
    console.log("5: cannot play");
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${JSON.stringify(ids.wma)})); true`);
    check(await a.until(`!!document.querySelector(".viewer .vstate[data-state=unsupported]")`, 10000), "a type with no decoder says so");
    check(await a.js(`!document.querySelector(".viewer .vbar") && /재생할 수 없는 형식/.test(document.querySelector(".viewer .vstate").textContent) && /WMA/.test(document.querySelector(".viewer .vstate").textContent)`), "…with no bar, and the type");
    check(await a.js(`!document.querySelector(".viewer .vstate .bar")`), "…and nothing is fetched or waited for");
    await shot("5-audio-cannot-play");
    await closeViewer();
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${JSON.stringify(ids.bad)})); true`);
    check(await a.until(`!!document.querySelector(".viewer .vstate[data-state=unsupported]")`, 15000), "a file that is not audio (named .mp3) says so as well");
    check(await a.js(`!document.querySelector(".viewer .vbar")`), "…with no bar");
    await closeViewer();

    // ---------------------------------------------------------------- 7. a phone's width
    console.log("7: a phone");
    await a.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 780, deviceScaleFactor: 2, mobile: false });
    await wait(300);
    check(await openAt(CID), "the clip opens");
    await a.until(`!${V}.paused`, 10000);
    check(await a.js(`(() => { const b = ${BAR}.getBoundingClientRect(), s = ${BAR}.parentElement.getBoundingClientRect(); return b.left >= s.left && b.right <= s.right && getComputedStyle(document.querySelector(".viewer .vb-addclip .vb-lbl")).display === "none"; })()`), "the bar fits the phone's width, the clip button is the icon only");
    check(await a.js(`(() => { const h = document.querySelector(".viewer .slide:nth-child(2) .aud-hero").getBoundingClientRect(); return h.left >= 0 && h.right <= innerWidth && h.height > 100; })()`), "…and the note, the name and the length are inside the screen");
    await a.js(`${P}.setLoop(1000, 3000); true`);
    await shot("5-phone-audio-clip");
    await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });
    await closeViewer();

    // ---------------------------------------------------------------- 6. the original is gone
    console.log("6: the original is gone");
    await a.js(`DS.deleteForever([${JSON.stringify(ids.mp3)}]).then(() => true)`);
    await wait(500);
    await a.js(`S.view = "all"; refresh(); true`);
    await wait(400);
    await a.js(`openViewer(S.list.findIndex((x) => x.id === ${JSON.stringify(CID)})); true`);
    check(await a.until(`!!document.querySelector(".viewer .vstate[data-state=gone]")`, 10000), "a clip whose original is deleted says so");
    check(await a.js(`!document.querySelector(".viewer .vbar") && /삭제/.test(document.querySelector(".viewer .vstate").textContent) && !!document.querySelector(".viewer .aud-hero svg")`), "…with the note and no player");
    await shot("6-audio-original-gone");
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
console.log(fails ? `${fails} failed` : "audio_flow: all passed");
process.exit(fails ? 1 : 0);
