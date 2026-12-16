// Clips and audio in the library, in real headless Edge with the app as deployed
// (the phone's / PWA's path: core.wasm in the page, a real library). No playable media is needed: the items are made of
// plain bytes with the type of a video or an audio file, and a clip's picture is a drawn frame.
//  1. the grid: a video clip "clip 0:06" (the icon and the length) over its frame, an audio file "music mp3" with a note,
//     an audio clip "clip 0:04" with a note, a video "play mp4", a "wma" is audio too
//  2. the info sheet of a clip: the clip icon and "클립 · 0:06 · MP4 …", "원본: dance_ref.mp4 (0:12–0:18) [원본 열기]", the length (no file size);
//     [원본 열기] opens the original with the clip's range; "(휴지통)" while it is in the trash; "원본이 삭제됨" when it is gone;
//     an audio clip's sheet has no preview line
//  3. the viewer's ⋯ sheet on a clip: share / copy / save are named "원본 전체 …"
//  4. deleting an original for good: the box "이 원본으로 만든 클립 n개도 함께 삭제" (on): the clips go too; off: they stay and
//     say "원본이 삭제됨"; emptying the trash asks the same; an original with no clip has no box
//  5. a clip moved out of the lock its original is in asks once ("미리보기 한 장이 잠금 밖에 보입니다"); cancelled: it stays;
//     into a folder under the same lock: no question
//  6. the kind filter (the listing's rules): audio is its own kind and "이미지" holds no audio; a clip has its original's kind
//  7. a phone's width: the grid and a clip's info sheet
//  8. a phone's filter sheet has the kind "오디오" beside the colour section, and picking it applies
//  Screenshots (the evidence of the task): `--shots=<dir>`.
//
//   node web/tests/library_clip.mjs [browser.exe] [--shots=dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PW = "library clip password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-libclip-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }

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
  const J = JSON.stringify;
  const shot = async (name) => {
    if (!SHOTS) return;
    await a.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show"); return true; })()`); // a toast of an earlier step would cover what is shown
    await wait(400);
    const r = await a.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  };
  const wideShot = async (name, w, h) => { await a.s("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false }); await wait(400); await shot(name); };

  // ---------------------------------------------------------------- 0. the items
  const frame = (label, c1, c2) => `(async () => { const cv = document.createElement("canvas"); cv.width = 640; cv.height = 360; const g = cv.getContext("2d"); const gr = g.createLinearGradient(0, 0, 640, 360); gr.addColorStop(0, ${J(c1)}); gr.addColorStop(1, ${J(c2)}); g.fillStyle = gr; g.fillRect(0, 0, 640, 360); g.fillStyle = "#fff"; g.font = "bold 54px sans-serif"; g.fillText(${J(label)}, 36, 200); const bl = await new Promise((r) => cv.toBlob(r, "image/png")); return makePreview(new File([bl], "f.png", { type: "image/png" })); })()`;
  const ids = await a.js(`(async () => {
    const out = {};
    const vprev = await ${frame("dance_ref", "#2b5876", "#4e4376")};
    out.vid = await addLocalFile(new File([new Uint8Array(5000).fill(3)], "dance_ref.mp4", { type: "video/mp4" }), {}, vprev);
    out.aud = await addLocalFile(new File([new Uint8Array(4000).fill(5)], "theme.mp3", { type: "audio/mpeg" }), {}, null);
    out.wma = await addLocalFile(new File([new Uint8Array(3000).fill(6)], "old_song.wma", { type: "" }), {}, null);
    out.pic = await addLocalFile(new File([new Uint8Array(2000).fill(7)], "pic.png", { type: "image/png" }), {}, await ${frame("pic", "#134e5e", "#71b280")});
    await refreshLib();
    const c1 = await DS.addClip(out.vid, 12000, 18400, await ${frame("0:12", "#614385", "#516395")});
    const c2 = await DS.addClip(out.aud, 5000, 9300, null);
    out.vclip = c1.id; out.aclip = c2.id;
    await refreshLib();
    return out;
  })()`);
  check(ids && ids.vid && ids.aud && ids.wma && ids.pic && ids.vclip && ids.aclip, "a video, an audio file, a wma, a picture, a video clip and an audio clip", ids);
  const mimes = await a.js(`S.lib.items.map((i) => [i.name, i.mime, !!i.clip])`);
  check(mimes.some((m) => m[0] === "old_song" && m[1] === "audio/x-ms-wma") || mimes.some((m) => m[0] === "old_song" && m[1] === ""), "the wma is in (its type: the browser's or the extension's)", mimes);

  // ---------------------------------------------------------------- 1. the grid
  console.log("1: the grid");
  await a.js(`S.view = "all"; S.sort = "added"; refresh(); true`);
  await a.until(`document.querySelectorAll("#content .card").length >= 6`, 15000);
  await wait(1200);
  const cards = await a.js(`Object.fromEntries([...document.querySelectorAll("#content .card")].map((n) => [n.dataset.id, { badge: ((b) => b ? (b.querySelector("svg") ? b.querySelector("svg").dataset.i + " " : "") + b.textContent : "")(n.querySelector(".badge")), note: !!n.querySelector(".ph.aud svg"), img: !!n.querySelector("img") }]))`);
  check(cards[ids.vclip] && cards[ids.vclip].badge === "clip 0:06" && cards[ids.vclip].img, "a video clip: the badge is the clip icon and its length (0:06), over its frame", cards[ids.vclip]);
  check(cards[ids.vid] && cards[ids.vid].badge === "play mp4", "a video keeps the play icon and its type", cards[ids.vid]);
  check(cards[ids.aud] && cards[ids.aud].badge === "music mp3" && cards[ids.aud].note, "an audio file: a note and the music icon with its type", cards[ids.aud]);
  check(cards[ids.aclip] && cards[ids.aclip].badge === "clip 0:04" && cards[ids.aclip].note && !cards[ids.aclip].img, "an audio clip: a note (no frame) and the clip icon with its length (0:04)", cards[ids.aclip]);
  check(cards[ids.wma] && /^music /.test(cards[ids.wma].badge), "a wma is audio: the music icon", cards[ids.wma]);
  check(cards[ids.pic] && cards[ids.pic].badge === "", "a picture has no badge", cards[ids.pic]);
  await shot("1-grid-badges");

  // ---------------------------------------------------------------- 2. the info sheet
  console.log("2: the info sheet");
  const origText = () => a.js(`(document.querySelector("#info-sheet #i-orig") || {}).textContent`);
  const openInfoOf = async (id) => { await a.js(`openInfo(entryOf(${J(id)})); true`); await a.until(`!!document.querySelector("#info-sheet #i-orig")`, 5000); await a.until(`(document.querySelector("#info-sheet #i-orig") || {}).textContent !== "…"`, 8000); };
  const closeSheet = async () => { await a.js(`closeTop(); true`); await wait(500); };
  await openInfoOf(ids.vclip);
  check(await origText() === "dance_ref.mp4 (0:12–0:18)", "a clip's sheet: the original, its name and the span", await origText());
  check(await a.js(`!document.querySelector("#info-sheet #i-origopen").hidden`), "…with [원본 열기]");
  const file = await a.js(`(() => { const f = document.querySelector("#info-sheet #i-file"); return (f.querySelector("svg") || { dataset: {} }).dataset.i + " " + f.textContent; })()`);
  check(/^clip 클립 · 0:06 · MP4/.test(file), "the line under the name: the clip icon, 클립 · length · type", file);
  const rows = await a.js(`[...document.querySelectorAll("#info-sheet .group .row")].map((r) => r.textContent.replace(/\\s+/g, " ").trim())`);
  check(rows.some((r) => /^길이 *0:06$/.test(r)) && !rows.some((r) => /^파일 크기/.test(r)), "a length row instead of the file size", rows);
  await wait(900);
  await shot("2-clip-info-sheet");
  // [원본 열기]: the viewer opens on the original with the clip's range
  await a.js(`document.querySelector("#info-sheet #i-origopen").click(); true`);
  check(await a.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${J(ids.vid)}`, 10000), "[원본 열기] opens the original in the viewer");
  const pre = await a.js(`PLAYER_LOOPS.get(${J(ids.vid)})`);
  check(pre && pre.a === 12 && pre.b === 18.4, "…with the range of the clip (12.0–18.4 s)", pre);
  await a.js(`document.querySelector("#v-back").click(); true`);
  await wait(600);
  // the trash: "(휴지통)"
  await a.js(`DS.edit([${J(ids.vid)}], { trash: true }).then(() => refreshLib()).then(() => true)`);
  await openInfoOf(ids.vclip);
  check(await origText() === "dance_ref.mp4 (0:12–0:18) · 휴지통", "an original in the trash: the line says so", await origText());
  await closeSheet();
  await a.js(`DS.edit([${J(ids.vid)}], { trash: false }).then(() => refreshLib()).then(() => true)`);
  // an audio clip: no preview line, its own span
  await openInfoOf(ids.aclip);
  check(await origText() === "theme.mp3 (0:05–0:09)", "an audio clip's sheet: the original and the span", await origText());
  check(await a.js(`!/미리보기를 만들지/.test(document.querySelector("#info-sheet").textContent)`), "…and no 'could not make a preview' line");
  await wait(900);
  await shot("2-audio-clip-info-sheet");
  await closeSheet();
  // an audio file itself: its own line, no clip row
  await openInfoOf(ids.aud);
  check(!(await a.js(`!!document.querySelector("#info-sheet #i-origopen")`)) && !/미리보기를 만들지/.test(await origText()), "an audio file's sheet is the plain one (no clip line, no preview line)", await origText());
  await closeSheet();

  // ---------------------------------------------------------------- 3. the viewer's ⋯ sheet
  console.log("3: what goes out");
  await a.js(`openViewer(S.list.findIndex((x) => x.id === ${J(ids.vclip)})); true`);
  await a.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${J(ids.vclip)}`, 10000);
  await a.js(`document.querySelector("#v-more").click(); true`);
  check(await a.until(`!!document.querySelector("#v-share")`, 5000), "the ⋯ sheet opens");
  const labels = await a.js(`["#v-share", "#v-copy", "#v-save"].map((s) => (document.querySelector(s) || { textContent: "" }).textContent.trim())`);
  check(J(labels) === J(["원본 전체 공유", "복사", "원본 전체 저장"]), "on a clip: share and save say '원본 전체' (a phone's browser copies pictures only: 복사 stays as it is)", labels);
  await wait(900);
  await shot("3-clip-out-menu-phone");
  await a.js(`closeTop(); true`);
  await wait(500);
  await a.js(`document.querySelector("#v-back") && document.querySelector("#v-back").click(); true`);
  await wait(600);
  // what actually goes out: the original, whole, under the original's name (the download and the share sheet are stood in for)
  const out = await a.js(`(async () => {
    const got = { saved: [], shared: [] };
    const click = HTMLAnchorElement.prototype.click, can = navigator.canShare, share = navigator.share;
    HTMLAnchorElement.prototype.click = function () { got.saved.push([this.download, this.href.slice(0, 5)]); };
    Object.defineProperty(navigator, "canShare", { configurable: true, value: () => true });
    Object.defineProperty(navigator, "share", { configurable: true, value: async (d) => got.shared.push(d.files.map((f) => [f.name, f.size])) });
    try {
      await saveOriginal(entryOf(${J(ids.vclip)}));
      await saveOriginal(entryOf(${J(ids.aclip)}));
      await shareItem(entryOf(${J(ids.vclip)}));
    } finally {
      HTMLAnchorElement.prototype.click = click;
      Object.defineProperty(navigator, "canShare", { configurable: true, value: can });
      Object.defineProperty(navigator, "share", { configurable: true, value: share });
    }
    return got;
  })()`);
  check(out && J(out.saved) === J([["dance_ref.mp4", "blob:"], ["theme.mp3", "blob:"]]), "저장 on a clip writes the original file (video and audio)", out);
  check(out && J(out.shared) === J([[["dance_ref.mp4", 5000]]]), "공유 on a clip hands over the original, all 5000 bytes", out);

  // ---------------------------------------------------------------- 4. deleting an original for good
  console.log("4: delete for good");
  const dialog = () => a.js(`(() => { const d = document.querySelector("#confirm-dialog"); return d ? { title: d.querySelector("h3").textContent, toggle: d.querySelector("#dlg-toggle") ? { checked: d.querySelector("#dlg-toggle").checked, label: d.querySelector(".dlg-toggle span").textContent } : null } : null; })()`);
  const press = async (id) => { await a.js(`document.querySelector("#confirm-dialog ${id}").click(); true`); await wait(500); };
  const live = () => a.js(`S.lib.items.map((i) => i.id)`);
  // a) the video: two clips; the box is on; leave it on
  const vclip2 = await a.js(`DS.addClip(${J(ids.vid)}, 1000, 4000, null).then(async (r) => { await refreshLib(); return r.id; })`);
  await a.js(`DS.edit([${J(ids.vid)}], { trash: true }).then(() => { S.view = "trash"; refresh(); return true; })`);
  await a.until(`!!document.querySelector("#content .card")`, 10000);
  await a.js(`S.sel = new Set([${J(ids.vid)}]); window.__p = trashSelection(); true`);
  check(await a.until(`!!document.querySelector("#confirm-dialog #dlg-toggle")`, 8000), "the question has a box");
  let d = await dialog();
  check(d.toggle.checked && d.toggle.label === "이 원본으로 만든 클립 2개도 함께 삭제", "…'이 원본으로 만든 클립 2개도 함께 삭제', on", d);
  await wait(800);
  await shot("4-delete-original-with-clip-box");
  // first: off — the clips stay
  await a.js(`document.querySelector("#dlg-toggle").click(); true`);
  await press("#dlg-ok");
  await a.js(`window.__p`);
  await wait(600);
  let now = await live();
  check(!now.includes(ids.vid) && now.includes(ids.vclip) && now.includes(vclip2), "box off: the original is gone, both clips stay", now);
  await a.js(`S.view = "all"; refresh(); true`);
  await openInfoOf(ids.vclip);
  check(await origText() === "원본이 삭제됨" && await a.js(`document.querySelector("#info-sheet #i-origopen").hidden`), "…and the clip's sheet says '원본이 삭제됨' (no [원본 열기])", await origText());
  await wait(900);
  await shot("4-clip-original-deleted-info");
  await closeSheet();
  const gone = await a.js(`saveOriginal(entryOf(${J(ids.vclip)})).then(() => "saved", (e) => e.message)`);
  check(gone === "원본이 삭제됨", "…and 저장 on it says so", gone);
  // b) the audio: one clip; on (the default): it goes too
  await a.js(`DS.edit([${J(ids.aud)}], { trash: true }).then(() => { S.view = "trash"; refresh(); return true; })`);
  await wait(500);
  await a.js(`S.sel = new Set([${J(ids.aud)}]); window.__p = trashSelection(); true`);
  await a.until(`!!document.querySelector("#confirm-dialog")`, 8000);
  d = await dialog();
  check(d.toggle && d.toggle.checked && d.toggle.label === "이 원본으로 만든 클립 1개도 함께 삭제", "an audio file with one clip: the box says 1, on", d);
  await press("#dlg-ok");
  await a.js(`window.__p`);
  await wait(600);
  now = await live();
  check(!now.includes(ids.aud) && !now.includes(ids.aclip), "box on: the audio file and its clip are gone", now);
  // c) a file with no clip: no box
  await a.js(`DS.edit([${J(ids.wma)}], { trash: true }).then(() => { S.view = "trash"; refresh(); return true; })`);
  await wait(500);
  await a.js(`S.sel = new Set([${J(ids.wma)}]); window.__p = trashSelection(); true`);
  await a.until(`!!document.querySelector("#confirm-dialog")`, 8000);
  d = await dialog();
  check(d && d.toggle === null, "an original with no clip: no box", d);
  await press("#dlg-no");
  await a.js(`window.__p`);
  // d) emptying the trash asks the same
  const e = await a.js(`(async () => {
    const o = await addLocalFile(new File([new Uint8Array(3500).fill(9)], "second.mp3", { type: "audio/mpeg" }), {}, null);
    await refreshLib();
    const c = await DS.addClip(o, 1000, 3000, null);
    await DS.edit([o], { trash: true });
    await refreshLib();
    return { o, c: c.id };
  })()`);
  await a.js(`S.view = "trash"; refresh(); window.__p = emptyTrashAsk(); true`);
  await a.until(`!!document.querySelector("#confirm-dialog")`, 8000);
  d = await dialog();
  check(d && d.toggle && d.toggle.checked && /클립 1개/.test(d.toggle.label), "emptying the trash: the same box (1 clip)", d);
  await press("#dlg-ok");
  await a.js(`window.__p`);
  await wait(800);
  now = await live();
  check(!now.includes(e.o) && !now.includes(e.c) && !now.includes(ids.wma), "…the trash is empty and the clip went with its original", now);
  await a.js(`S.view = "all"; refresh(); true`);

  // ---------------------------------------------------------------- 5. a clip out of the lock
  console.log("5: out of a locked folder");
  const lk = await a.js(`(async () => {
    const f = await createFolder("비공개"); await lockFolder(f.id, "folder pw 1");
    const sub = await createFolder("비공개 안쪽", f.id);
    const out = await createFolder("자세 참고");
    const o = await addLocalFile(new File([new Uint8Array(4500).fill(11)], "private.mp4", { type: "video/mp4" }), { folders: [f.id] }, await ${frame("private", "#232526", "#414345")});
    const o2 = await addLocalFile(new File([new Uint8Array(3300).fill(12)], "private.mp3", { type: "audio/mpeg" }), { folders: [f.id] }, null);
    await refreshLib();
    const c = await DS.addClip(o, 2000, 5000, await ${frame("2:00", "#3a1c71", "#d76d77")});
    const c2 = await DS.addClip(o2, 2000, 5000, null);
    await refreshLib();
    return { f: f.id, sub: sub.id, out: out.id, o, o2, c: c.id, c2: c2.id };
  })()`);
  const clipState = (id) => a.js(`(entryOf(${J(id)}) || {}).folders`);
  check(J(await clipState(lk.c)) === J([lk.f]), "the clip of a video in the locked folder is in it too (copied once)", await clipState(lk.c));
  await a.js(`S.view = "folder:${lk.f}"; refresh(); true`);
  await wait(800);
  // a) into a folder under the same lock: no question
  await a.js(`S.sel = new Set([${J(lk.c)}]); window.__p = batch("move_folder", { folder: ${J(lk.sub)} }, ""); true`);
  await wait(900);
  check(!(await dialog()) && J(await clipState(lk.c)) === J([lk.sub]), "to a folder under the same lock: no question, moved", await clipState(lk.c));
  // b) out of the lock: asks; cancel leaves it
  await a.js(`S.sel = new Set([${J(lk.c)}]); window.__p = batch("move_folder", { folder: ${J(lk.out)} }, ""); true`);
  check(await a.until(`!!document.querySelector("#confirm-dialog")`, 8000), "out of the lock: it asks");
  const q = await a.js(`(() => { const d = document.querySelector("#confirm-dialog"); return { title: d.querySelector("h3").textContent, body: d.querySelector(".body-text").textContent, ok: d.querySelector("#dlg-ok").textContent }; })()`);
  check(q.title === "클립을 잠금 밖으로 옮길까요?" && /미리보기 한 장이 잠금 밖에 보입니다/.test(q.body) && q.ok === "옮기기", "…'미리보기 한 장이 잠금 밖에 보입니다'", q);
  await wait(800);
  await shot("5-clip-out-of-lock-confirm");
  await press("#dlg-no");
  await a.js(`window.__p`);
  check(J(await clipState(lk.c)) === J([lk.sub]), "cancel: the clip stays where it is", await clipState(lk.c));
  await a.js(`S.sel = new Set([${J(lk.c)}]); window.__p = batch("move_folder", { folder: ${J(lk.out)} }, ""); true`);
  await a.until(`!!document.querySelector("#confirm-dialog")`, 8000);
  await press("#dlg-ok");
  await a.js(`window.__p`);
  await wait(600);
  check(J(await clipState(lk.c)) === J([lk.out]), "[옮기기]: it moves", await clipState(lk.c));
  // c) an audio clip: the words are about its name and span (it has no preview)
  await a.js(`S.sel = new Set([${J(lk.c2)}]); window.__p = batch("move_folder", { folder: ${J(lk.out)} }, ""); true`);
  await a.until(`!!document.querySelector("#confirm-dialog")`, 8000);
  const q2 = await a.js(`document.querySelector("#confirm-dialog .body-text").textContent`);
  check(/이름과 구간이 잠금 밖에 보입니다/.test(q2), "an audio clip (no preview): its name and range are what shows", q2);
  await press("#dlg-no");
  await a.js(`window.__p`);
  // d) a clip already outside the lock: moving it about asks nothing
  await a.js(`S.sel = new Set([${J(lk.c)}]); window.__p = batch("add_folder", { folder: ${J(lk.sub)} }, ""); true`);
  await wait(800);
  check(!(await dialog()), "a clip that is outside the lock already: no question");
  await a.js(`S.view = "all"; refresh(); true`);

  // ---------------------------------------------------------------- 6. the kind filter
  console.log("6: the kind filter");
  const kindIds = async (k) => a.js(`DS.list({ view: "all", filters: Object.assign(noFilters(), ${J({ kind: k })}) }, 0, 100).items.map((i) => i.id)`);
  const names = async (ids2) => a.js(`${J(ids2)}.map((id) => entryOf(id).name).sort()`);
  const aud = await a.js(`(async () => {
    const o = await addLocalFile(new File([new Uint8Array(2600).fill(21)], "kinds.mp3", { type: "audio/mpeg" }), {}, null);
    const w = await addLocalFile(new File([new Uint8Array(2700).fill(22)], "kinds.wma", { type: "audio/x-ms-wma" }), {}, null);
    await refreshLib();
    const c = await DS.addClip(o, 1000, 3000, null);
    const v = await DS.addClip(${J(lk.o)}, 1000, 3500, null);
    await refreshLib();
    return { o, w, c: c.id, v: v.id };
  })()`);
  const nAudio = await names(await kindIds("audio"));
  check(nAudio.includes("kinds") && nAudio.filter((n) => n === "kinds").length === 2 && nAudio.some((n) => /^kinds 0:01–0:03$/.test(n)), "'오디오': the audio files and the audio clip", nAudio);
  const nImage = await names(await kindIds("image"));
  check(!nImage.some((n) => /kinds|private/.test(n)) && nImage.includes("pic"), "'이미지': no audio (and no video, no clip of either)", nImage);
  const nVideo = await names(await kindIds("video"));
  check(nVideo.some((n) => /^private 0:01–0:03$/.test(n)) && nVideo.some((n) => n === "private") && !nVideo.some((n) => /kinds/.test(n)), "'동영상': the videos and their clips", nVideo);
  check(J(await kindIds("link")) === "[]", "'링크': none here");
  check((await kindIds("")).length === (await a.js(`S.lib.items.filter((i) => !i.deleted).length`)), "no kind: everything");
  check((await a.js(`(() => { const f = noFilters(); f.kind = "audio"; return filterCount(f); })()`)) === 1, "a kind counts as one filter");

  // ---------------------------------------------------------------- 7. a phone's width
  console.log("7: a phone");
  await a.js(`S.view = "all"; S.sel = new Set(); refresh(); true`);
  await a.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 780, deviceScaleFactor: 2, mobile: false });
  await wait(900);
  const fits = await a.js(`[...document.querySelectorAll("#content .card .badge")].every((b) => { const r = b.getBoundingClientRect(), c = b.closest(".card").getBoundingClientRect(); return r.left >= c.left - 1 && r.right <= c.right + 1; })`);
  check(fits, "the badges sit inside their cards at 390 px");
  const covered = await a.js(`[...document.querySelectorAll("#content .card")].filter((c) => c.querySelector(".ph") && c.querySelector(".badge")).filter((c) => { const b = c.querySelector(".badge").getBoundingClientRect(), g = document.createRange(); g.selectNodeContents(c.querySelector(".ph > div")); return [...g.getClientRects(), ...[...c.querySelectorAll(".ph svg, .ph small")].map((e) => e.getBoundingClientRect())].some((r) => r.left < b.right - 1 && r.right > b.left + 1 && r.top < b.bottom - 1 && r.bottom > b.top + 1); }).map((c) => c.querySelector(".ph small").textContent)`);
  check(Array.isArray(covered) && !covered.length, "…and cover no icon, type or name on the cards without a picture", covered);
  await shot("7-phone-grid-badges");
  await openInfoOf(ids.vclip);
  await wait(900);
  await shot("7-phone-clip-info-sheet");
  check(await a.js(`(() => { const s = document.querySelector("#info-sheet").getBoundingClientRect(); const r = document.querySelector("#info-sheet #i-origrow").getBoundingClientRect(); return r.left >= s.left && r.right <= s.right && r.width > 100; })()`), "the clip's original line fits the sheet");
  await closeSheet();

  // ---------------------------------------------------------------- 8. the phone's filter sheet (the toolbar button)
  console.log("8: the phone's filter sheet");
  await a.js(`document.querySelector("#b-filter").click(); true`);
  check(await a.until(`!!document.querySelector(".fsheet [data-kind]")`, 5000), "the filter button opens a sheet with the kinds");
  const chips = await a.js(`[...document.querySelectorAll(".fsheet [data-kind]")].map((b) => [b.dataset.kind, b.textContent.trim()])`);
  check(J(chips) === J([["image", "이미지"], ["video", "동영상"], ["audio", "오디오"], ["link", "링크"]]), "이미지 · 동영상 · 오디오 · 링크", chips);
  check(await a.js(`!!document.querySelector(".fsheet #fp-color")`), "…and the colour section is in the same sheet");
  await a.js(`document.querySelector('.fsheet [data-kind="audio"]').click(); true`);
  check(await a.until(`S.filters.kind === "audio" && document.querySelector('.fsheet [data-kind="audio"]').getAttribute("aria-pressed") === "true"`, 5000), "'오디오' applies at once and shows pressed");
  const shown = await names(await a.js(`S.list.map((i) => i.id)`));
  check(shown.length > 0 && J(shown) === J(await names(await kindIds("audio"))), "the list behind it holds the audio files and audio clips only", shown);
  check(await a.js(`document.querySelector("#b-filter .d-badge")?.textContent === "1"`), "the button counts it");
  await wait(900);
  await shot("8-phone-filter-sheet-audio");
  await a.js(`document.querySelector(".fsheet #fp-clear").click(); true`);
  check(await a.until(`S.filters.kind === "" && !document.querySelector("#b-filter .d-badge")`, 5000), "clear takes the kind off");
  await closeSheet();
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 700, deviceScaleFactor: 1, mobile: false });

  check(!a.errors.length, "no script errors", a.errors);
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "library_clip: all passed");
process.exit(fails ? 1 : 0);
