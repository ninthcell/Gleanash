// The web app as a local-first peer, in real headless Edge/Chrome, built as
// deployed (web/build.mjs, CSP from _headers) with a local relay
// (relay/test/dev.mjs, wrangler dev):
//
// browser A: create a library → add two pictures → edit name/tags/rating/note
// → trash and restore → folder → lock it → address-only item → rename the
// library → reload → everything is there, the locked item hidden until its
// password → change the library password → logout warning names the items
// only on this device → export what the app wrote, which the desktop's Rust
// code must open (wasm/tests/parity.rs, browser.json) → a second tab follows
// and writes too → "Add device" shows a code and a QR.
// browser B (its own profile): checks desktop code entry, then emulates a tablet
// with a desktop user agent. It opens the pairing link, tries camera denial
// and scans the QR from a synthetic camera stream. It finds A
// through the relay, gets the bundle, wrong then right password → holds the
// key bundle, DK, room/PSK, and an empty-but-valid replica with its own
// device record → logs out (store wiped).
// Optionally a desktop (net/examples/netpeer.rs, prebuilt) offers a
// desktop-made bundle and browser C joins it.
//
//   node web/tests/pwa_flow.mjs [browser.exe] [--port 8851]
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 8851;
// --shots <dir>: screenshots of the logout sheet: with items only on this device (the phone's size) and the plain one.
const SHOTS = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1] || "shots") : "";
const shot = async (tab, name) => {
  if (!SHOTS) return;
  await wait(500); // the sheet finishes sliding in
  const r = await tab.s("Page.captureScreenshot", { format: "png" });
  fs.mkdirSync(SHOTS, { recursive: true });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  console.log("  " + name + ".png");
};
const PW1 = "library password one", PW2 = "library password two", FPW = "folder password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-flow-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
// A GIF of two 1×1 frames (black, then white), served beside the app: a "Copy image" of it is pasted below.
{
  const frame = (data) => "21f904000a000000" + "2c00000000010001000002" + "02" + data + "00";
  fs.writeFileSync(path.join(OUT, "blink.gif"), Buffer.from("474946383961" + "01000100800000" + "000000ffffff" + "21ff0b" + Buffer.from("NETSCAPE2.0").toString("hex") + "0301000000" +
    frame("4401") + frame("4c01") + "3b", "hex"));
}
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const browsers = [], procs = [];
const profiles = [];
const newBrowser = async () => { const p = fs.mkdtempSync(path.join(tmp, "profile-")); profiles.push(p); const b = await browser({ exe: EXE, profile: p, base: srv.base }); browsers.push(b); return b; };
const noProblems = async (t, what) => {
  const csp = await t.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !t.errors.length, `${what}: no script errors or CSP violations`, { csp, errors: t.errors });
};
const canvasFiles = `const mk = (w, h, c) => new Promise((res) => { const cv = document.createElement("canvas"); cv.width = w; cv.height = h; const g = cv.getContext("2d");
  const gr = g.createLinearGradient(0, 0, w, h); gr.addColorStop(0, c[0]); gr.addColorStop(1, c[1]); g.fillStyle = gr; g.fillRect(0, 0, w, h); cv.toBlob(res, "image/jpeg", 0.9); });`;

try {
  // ---------------------------------------------------------------- A: create, add, edit
  console.log("A: new library on this device");
  const bA = await newBrowser();
  const a = await bA.tab();
  await a.go("/");
  check(await a.until(`!!document.querySelector("#lf #w-create") && !!document.querySelector("#w-join")`), "first screen: connect (+ create in this test build)");
  check(await a.js(`document.querySelector("#lf h2").textContent === "Gleanash Go" && !!document.querySelector("#no-library")`), "first screen: Gleanash Go, with where libraries are made");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "테스트 스크랩북"; document.querySelector("#pw").value = ${JSON.stringify(PW1)}; document.querySelector("#pw2").value = "different"; document.querySelector("#lb").click()`);
  check(await a.until(`document.querySelector("#err").textContent.length > 0`), "mismatched passwords refused");
  await a.js(`document.querySelector("#pw2").value = ${JSON.stringify(PW1)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 40000), "library created (key derived, store made, library + device records)");
  const ids = await a.js(`(async () => { ${canvasFiles}
    const files = [new File([await mk(640, 480, ["#ff7a00", "#4b0082"])], "sunset.jpg", { type: "image/jpeg" }), new File([await mk(300, 500, ["#00c2ff", "#003355"])], "sea.jpg", { type: "image/jpeg" })];
    await uploadFiles(files, { folders: [], tags: ["첫"] });
    return S.lib.items.map((i) => i.id); })()`);
  check(Array.isArray(ids) && ids.length === 2, "two pictures added (sealed, stored, committed)", ids);
  const [X, Y] = [await a.js(`S.lib.items.find((i) => i.name === "sunset").id`), await a.js(`S.lib.items.find((i) => i.name === "sea").id`)];
  await a.js(`closeAll()`); await wait(500);
  check(await a.until(`[...document.querySelectorAll(".card img")].filter((i) => i.src.startsWith("blob:") && i.naturalWidth > 0).length === 2`), "grid shows both decrypted previews");
  check(await a.js(`(async () => (await L.store.blobs.has(${JSON.stringify(X)}, "original")) && (await L.store.blobs.has(${JSON.stringify(X)}, "thumb")))()`), "original and preview in the local store");
  const edited = await a.js(`(async () => {
    await patchItem(${JSON.stringify(X)}, { name: "renamed", tags: ["노을", "바다"], star: 4, annotation: "메모" });
    await editItems([${JSON.stringify(Y)}], { trash: true });
    const trashed = itemById(${JSON.stringify(Y)}).deleted;
    await editItems([${JSON.stringify(Y)}], { trash: false });
    const x = itemById(${JSON.stringify(X)});
    return { name: x.name, tags: x.tags, star: x.star, note: x.annotation, trashed, restored: !itemById(${JSON.stringify(Y)}).deleted }; })()`);
  check(edited.name === "renamed" && edited.tags.join() === "노을,바다" && edited.star === 4 && edited.note === "메모" && edited.trashed && edited.restored, "edit name / tags / rating / note, trash and restore", edited);
  const FID = await a.js(`(async () => { const f = await createFolder("Trips"); await editItems([${JSON.stringify(X)}], { add_folder: f.id }); return f.id; })()`);
  check(await a.js(`itemById(${JSON.stringify(X)}).folders.includes(${JSON.stringify(FID)})`), "folder made, item put in it");
  await a.js(`lockFolder(${JSON.stringify(FID)}, ${JSON.stringify(FPW)})`);
  const KID = await a.js(`folderById(${JSON.stringify(FID)}).lock`);
  check(typeof KID === "string" && (await a.js(`itemById(${JSON.stringify(X)}).vault`)) === FID, "folder locked (vault record), item still visible here (key open)", KID);
  check(await a.js(`(() => { const r = HCore.call("replica.record", { h: L.store.h, id: ${JSON.stringify(X)} }); return r.vers.length === 1 && r.vers[0].k === ${JSON.stringify(KID)}; })()`), "item re-sealed with the folder key in the same commit");
  const Z = await a.js(`(async () => { const id = await addAddress("https://example.com/pics/pic.jpg"); await refreshLib(); return id; })()`);
  check(await a.js(`(() => { const z = itemById(${JSON.stringify(Z)}); return z && z.pending && z.ext === "url" && z.name === "pic"; })()`), "address-only item saved and shown as pending");
  await a.js(`renameLibrary("새 이름")`);
  check(await a.js(`S.lib.name`) === "새 이름", "library renamed");
  const SUB = await a.js(`(async () => (await createFolder("Inside", ${JSON.stringify(FID)})).id)()`);
  check(await a.js(`childrenOf(${JSON.stringify(FID)}).some((f) => f.id === ${JSON.stringify(SUB)})`), "a folder inside the open locked folder is listed");
  await a.js(`relockAll()`);
  check(await a.js(`!itemById(${JSON.stringify(X)}) && L.view.hidden.includes(${JSON.stringify(X)})`), "locked again: the item is hidden");
  // A closed locked folder hides the folders inside it, not only their pictures.
  const hid = await a.js(`(() => { S.openFolders.add(${JSON.stringify(FID)}); const html = foldersNavHtml(); return { kids: childrenOf(${JSON.stringify(FID)}).length, inNav: html.includes("Inside"), closed: isClosed(${JSON.stringify(SUB)}), by: (closedLockOf(${JSON.stringify(SUB)}) || {}).id }; })()`);
  check(hid.kids === 0 && !hid.inNav && hid.closed && hid.by === FID, "closed locked folder: the folder inside it is not listed", hid);
  await noProblems(a, "A");

  // ---------------------------------------------------------------- A: reload
  console.log("A: reload");
  await a.s("Page.reload");
  check(await a.until(`!!document.querySelector("#fab") && !!S.lib`, 20000), "reopened from IndexedDB");
  const after = await a.js(`({ name: S.lib.name, n: S.lib.items.length, hidden: L.view.hidden, keys: K.vaults.size, y: (itemById(${JSON.stringify(Y)}) || {}).name, z: (itemById(${JSON.stringify(Z)}) || {}).pending, unopened: L.view.unopened, broken: L.view.broken.length })`);
  check(after.name === "새 이름" && after.n === 2 && after.hidden.includes(X) && after.keys === 0 && after.y === "sea" && after.z === true && after.broken === 0, "everything is there; the locked item hidden (folder keys are not kept)", after);
  check(await a.until(`[...document.querySelectorAll(".card img")].filter((i) => i.naturalWidth > 0).length === 1`), "preview decrypts after the reload");
  check(await a.js(`unlockFolderKey(${JSON.stringify(FID)}, "wrong")`) === false, "wrong folder password refused");
  check(await a.js(`unlockFolderKey(${JSON.stringify(FID)}, ${JSON.stringify(FPW)})`) === true, "folder password opens it");
  check(await a.js(`childrenOf(${JSON.stringify(FID)}).some((f) => f.name === "Inside")`), "opened: the folder inside it is listed again");
  const x2 = await a.js(`(() => { const x = itemById(${JSON.stringify(X)}); return x && { name: x.name, tags: x.tags, star: x.star, vault: x.vault }; })()`);
  check(x2 && x2.name === "renamed" && x2.tags.join() === "노을,바다" && x2.star === 4 && x2.vault === FID, "locked item back, with its edits", x2);
  const blobOk = await a.js(`(async () => { const b = await originalBlob(itemById(${JSON.stringify(Y)})); return b.size > 1000 && b.type === "image/jpeg"; })()`);
  check(blobOk, "original decrypts from the local store");

  // ---------------------------------------------------------------- A: the viewer's zoom is a layout size, not a scale transform
  // A scale() transform whose factor is not a whole number made Android Chrome draw a grid of faint lines
  // over a big original (an Ultra HDR phone photo); the zoomed picture is sized by width and height instead.
  console.log("A: viewer zoom");
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await a.js(`closeAll()`); await wait(500);
  // the sea picture (the first card can be the address-only item, which has no picture)
  await a.js(`[...document.querySelectorAll("#grid .card")].find((c) => c.dataset.id === ${JSON.stringify(Y)} || c.innerHTML.includes(${JSON.stringify(Y)})).click()`);
  check(await a.until(`(() => { const i = document.querySelector(".viewer .track").children[1].querySelector("img"); return !!i && i.dataset.full === "1" && i.getBoundingClientRect().width > 50; })()`, 10000), "the viewer shows the original");
  const VIMG = `document.querySelector(".viewer .track").children[1].querySelector("img")`;
  const box0 = await a.js(`(() => { const r = ${VIMG}.getBoundingClientRect(); return { w: r.width, h: r.height, cx: r.left + r.width / 2, cy: r.top + r.height / 2 }; })()`);
  const touch = (type, pts) => a.s("Input.dispatchTouchEvent", { type, touchPoints: pts.map(([x, y], i) => ({ x, y, id: i + 1 })) });
  const p0 = 60, p1 = 60 * 1.7;
  await touch("touchStart", [[box0.cx - p0 / 2, box0.cy], [box0.cx + p0 / 2, box0.cy]]);
  for (let k = 1; k <= 8; k++) { const d = p0 + (p1 - p0) * k / 8; await touch("touchMove", [[box0.cx - d / 2, box0.cy], [box0.cx + d / 2, box0.cy]]); await wait(20); }
  await touch("touchEnd", []);
  await wait(300);
  const zoomed = await a.js(`(() => { const i = ${VIMG}; const r = i.getBoundingClientRect(); return { inline: i.style.transform, w: r.width, h: r.height, m: getComputedStyle(i).transform, label: (document.querySelector("#v-zoom") || {}).textContent }; })()`);
  check(zoomed.w > box0.w * 1.5 && zoomed.w < box0.w * 1.9 && Math.abs(zoomed.h / zoomed.w - box0.h / box0.w) < 0.01, "a pinch makes the picture about 1.7 times bigger, same shape", { box0, zoomed });
  check(!/scale/.test(zoomed.inline) && /^matrix\(1, 0, 0, 1,/.test(zoomed.m), "…by its width and height: the transform is a plain translate, no scale", zoomed);
  // The viewer takes two taps as a double tap when the second comes within 280 ms of the first (wall clock in the page). Awaiting each
  // call here let a loaded machine stretch the gap past that, so the four events go out together (the browser handles them in order).
  const doubleTap = (x, y) => Promise.all([touch("touchStart", [[x, y]]), touch("touchEnd", []), touch("touchStart", [[x, y]]), touch("touchEnd", [])]);
  await doubleTap(box0.cx, box0.cy); await wait(500);
  check(await a.js(`(() => { const s = ${VIMG}.style; return !s.width && !s.height && !s.transform; })()`), "a double tap on a zoomed picture takes the zoom off (the styles are cleared)");
  await doubleTap(box0.cx, box0.cy); await wait(500);
  const dbl = await a.js(`(() => { const i = ${VIMG}; const r = i.getBoundingClientRect(); return { w: r.width, m: getComputedStyle(i).transform }; })()`);
  check(Math.abs(dbl.w / box0.w - 2.5) < 0.05 && /^matrix\(1, 0, 0, 1,/.test(dbl.m), "a double tap zooms to 2.5 times, again without a scale transform", { box0, dbl });
  await doubleTap(box0.cx, box0.cy); await wait(500);
  check(await a.js(`(() => { const i = ${VIMG}; const r = i.getBoundingClientRect(); return Math.abs(r.width - ${box0.w}) < 1 && !i.style.width; })()`), "a double tap on the 2.5× picture returns to the fit");
  const pOut0 = 120, pOut1 = 60;
  await touch("touchStart", [[box0.cx - pOut0 / 2, box0.cy], [box0.cx + pOut0 / 2, box0.cy]]);
  for (let k = 1; k <= 8; k++) { const d = pOut0 + (pOut1 - pOut0) * k / 8; await touch("touchMove", [[box0.cx - d / 2, box0.cy], [box0.cx + d / 2, box0.cy]]); await wait(20); }
  await touch("touchEnd", []);
  await wait(300);
  const outZoom = await a.js(`(() => { const i = ${VIMG}; const r = i.getBoundingClientRect(); return { w: r.width, h: r.height, inline: i.style.width }; })()`);
  check(outZoom.w < box0.w * 0.62 && outZoom.w > box0.w * 0.38 && Math.abs(outZoom.h / outZoom.w - box0.h / box0.w) < 0.01 && !!outZoom.inline, "a pinch in makes the picture smaller than the fit, same shape", { box0, outZoom });
  await doubleTap(box0.cx, box0.cy); await wait(500);
  check(await a.js(`(() => { const i = ${VIMG}; const r = i.getBoundingClientRect(); return Math.abs(r.width - ${box0.w}) < 1 && !i.style.width; })()`), "a double tap on the zoomed-out picture returns to the fit");
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  await a.js(`closeAll()`); await wait(300);

  // ---------------------------------------------------------------- A: password, logout warning, export for the desktop
  console.log("A: password, logout warning, desktop parity");
  await a.js(`changePassword(${JSON.stringify(PW1)}, ${JSON.stringify(PW2)})`);
  const pw = await a.js(`(async () => ({ old: !!(await HCrypto.openBundleRaw(${JSON.stringify(PW1)}, L.keys.bundle)), cur: !!(await HCrypto.openBundleRaw(${JSON.stringify(PW2)}, L.keys.bundle)), synced: ["salt", "iter", "wrapped_dk"].every((k) => L.view.meta.library.keys[k] === L.keys.bundle[k]), stored: JSON.stringify((await L.store.meta("keys")).bundle) === JSON.stringify(L.keys.bundle) }))()`);
  check(!pw.old && pw.cur && pw.synced && pw.stored, "password changed: new bundle stored and in the library record", pw);
  check(await a.js(`changePassword("not it", "whatever 123").then(() => "changed", (e) => e.message)`) === "지금 비밀번호가 틀렸습니다", "wrong current password refused");
  await a.js(`logout()`);
  check(await a.until(`!!document.querySelector("#logout #lo-text")`), "logout asks first");
  const lo = await a.js(`({ only: document.querySelector("#lo-text").dataset.only, text: document.querySelector("#lo-text").textContent })`);
  check(lo.only === "3" && /이 기기에만 있는 사진 2장/.test(lo.text) && /주소만 있는 항목 1개/.test(lo.text), "logout warning names the 2 pictures and the address-only item only on this device", lo);
  await shot(a, "logout-with-items-only-here");
  await a.js(`document.querySelector("#lo-no").click()`); await wait(500);
  const exp = await a.js(`(async () => {
    const x = ${JSON.stringify(X)}, y = ${JSON.stringify(Y)}, z = ${JSON.stringify(Z)};
    const blobs = {};
    for (const kind of ["original", "thumb"]) blobs[y + "/" + kind] = HCrypto.b64e(await L.store.blobs.read(y, kind));
    const orig = new Uint8Array(await (await originalBlob(itemById(y))).arrayBuffer());
    return {
      password: ${JSON.stringify(PW2)}, folder_passwords: { ${JSON.stringify(KID)}: ${JSON.stringify(FPW)} }, bundle: L.keys.bundle,
      snapshot: JSON.parse(HCore.callText("replica.snapshot", JSON.stringify({ h: L.store.h }))), blobs,
      expect: { name: "새 이름", device: L.store.device, hidden_without_folder_pw: [x],
        items: { [x]: { name: "renamed", tags: ["노을", "바다"], star: 4, vault: ${JSON.stringify(FID)} }, [y]: { name: "sea", original: HCrypto.b64e(orig) }, [z]: { name: "pic", url: "https://example.com/pics/pic.jpg" } } },
    }; })()`);
  fs.mkdirSync(path.join(ROOT, "target", "parity"), { recursive: true });
  fs.writeFileSync(path.join(ROOT, "target", "parity", "browser.json"), JSON.stringify(exp));
  const pr = spawnSync("cargo", ["test", "-p", "gleanash-wasm", "--test", "parity", "--", "web_reads", "--exact", "--nocapture"], { cwd: ROOT, encoding: "utf8", env: { ...process.env, PARITY_DIR: path.join(ROOT, "target", "parity"), PARITY_REQUIRE: "browser.json" } });
  check(pr.status === 0 && /browser\.json: 3 items opened with the desktop's code/.test(pr.stderr), "the desktop's code opens what the app wrote (bundle, records, vault + lock check, folder-key item, original, preview)", (pr.stderr || "").slice(-800));

  // ---------------------------------------------------------------- A: a second tab
  console.log("A: second tab");
  const a2 = await bA.tab();
  await a2.go("/");
  check(await a2.until(`!!document.querySelector("#fab") && !!S.lib && S.lib.items.length === 2`, 20000), "second tab opens the same library");
  check(await a.js(`L.store.leader`) === true && (await a2.js(`L.store.leader`)) === false, "one leader tab (Web Locks), the other follows");
  await a2.js(`editItems([${JSON.stringify(Y)}], { star: 1 })`);
  check(await a.until(`(itemById(${JSON.stringify(Y)}) || {}).star === 1`, 5000), "an edit in tab 2 shows in tab 1 (BroadcastChannel)");
  await Promise.all([
    a.js(`(async () => { for (let i = 0; i < 12; i++) await addAddress("https://a.example/" + i); await refreshLib(); return true; })()`),
    a2.js(`(async () => { for (let i = 0; i < 12; i++) await addAddress("https://b.example/" + i); await refreshLib(); return true; })()`),
  ]);
  await wait(800);
  const d1 = await a.js(`(async () => { await L.store.write(() => {}); await refreshLib(); return L.store.info(); })()`);
  const d2 = await a2.js(`(async () => { await L.store.write(() => {}); await refreshLib(); return L.store.info(); })()`);
  check(d1.digest === d2.digest && d1.counter === d2.counter && (await a.js(`S.lib.items.length`)) === 27, "24 commits from two tabs at once: same state in both, no dot issued twice", { d1, d2 });
  await a2.s("Page.reload");
  check(await a2.until(`!!S.lib && S.lib.items.length === 26 && L.store.info().digest === ${JSON.stringify(d1.digest)}`, 20000), "journal replays to the same state");
  await noProblems(a2, "tab 2");
  await a2.close();

  // ---------------------------------------------------------------- A: paste and drop (ported from server/tests/pwa_clipboard.mjs)
  console.log("A: paste and drop");
  const clip = await a.js(`(async () => { ${canvasFiles}
    const n0 = S.lib.items.length;
    await addFromClipboard({ text: "look https://ex.example/a.png and https://ex.example/b.jpg." }); await new Promise((r) => setTimeout(r, 700)); closeAll(); await new Promise((r) => setTimeout(r, 500));
    const links = S.lib.items.filter((i) => i.url.startsWith("https://ex.example/")).map((i) => ({ pending: i.pending, url: i.url }));
    const f = new File([await mk(50, 50, ["#111", "#eee"])], "image.png", { type: "image/png" });
    await addFromClipboard({ files: [f], html: '<img src="https://pics.example/orig.png">' }); await new Promise((r) => setTimeout(r, 700)); closeAll(); await new Promise((r) => setTimeout(r, 500));
    const pasted = S.lib.items.find((i) => i.url === "https://pics.example/orig.png");
    const blink = location.origin + "/blink.gif?w=1";
    await addFromClipboard({ files: [new File([await mk(1, 1, ["#fff", "#fff"])], "image.png", { type: "image/png" })], html: '<img src="' + blink + '">' }); await new Promise((r) => setTimeout(r, 700)); closeAll(); await new Promise((r) => setTimeout(r, 500));
    const g = S.lib.items.find((i) => i.url === blink);
    const gif = g && { ext: g.ext, mime: g.mime, w: g.width, head: String.fromCharCode(...new Uint8Array(await (await originalBlob(g)).arrayBuffer()).slice(0, 6)) };
    const dt = new DataTransfer(); dt.items.add(new File([await mk(60, 40, ["#a00", "#0a0"])], "dropped.jpg", { type: "image/jpeg" }));
    document.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
    for (let i = 0; i < 50 && !S.lib.items.some((x) => x.name === "dropped"); i++) await new Promise((r) => setTimeout(r, 100));
    closeAll(); await new Promise((r) => setTimeout(r, 400));
    return { links, pasted: pasted && { pending: pasted.pending, thumb: pasted.has_thumb, name: pasted.name }, gif, dropped: S.lib.items.some((x) => x.name === "dropped" && x.has_thumb), added: S.lib.items.length - n0 }; })()`);
  check(clip.links.length === 2 && clip.links.every((l) => l.pending), "pasted web addresses → address-only items (no download from the browser, §7)", clip);
  check(clip.pasted && !clip.pasted.pending && clip.pasted.thumb && /^붙여넣은 이미지/.test(clip.pasted.name), "a pasted picture keeps its web address as the source", clip.pasted);
  check(clip.gif && clip.gif.ext === "gif" && clip.gif.mime === "image/gif" && clip.gif.w === 1 && clip.gif.head === "GIF89a", "a pasted frame of a GIF: the GIF at its address is kept, so the viewer plays it", clip.gif);
  check(clip.dropped && clip.added === 5, "a dropped file is added", clip);

  // ---------------------------------------------------------------- pairing: A offers, B joins
  console.log("pairing: A adds a device, B scans the QR");
  await a.js(`openAddDevice()`);
  check(await a.until(`!!document.querySelector("#pair-code")`, 30000), "'Add device' shows a code (offer waiting in the pairing room)");
  const offer = await a.js(`({ code: document.querySelector("#pair-code").textContent, link: document.querySelector("#pair-link").textContent, qr: !!document.querySelector("#pair-qr svg.qr path"), title: document.querySelector("#add-device h3").textContent })`);
  check(/^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/.test(offer.code) && offer.link.endsWith("#j=" + offer.code.replace(/-/g, "")) && offer.qr && offer.title === "기기 추가", "code, link and QR (SVG drawn in the page)", offer);
  const room = await a.js(`L.keys.room`);
  const bB = await newBrowser();
  const b = await bB.tab();
  await b.s("Emulation.setDeviceMetricsOverride", { width: 1024, height: 768, deviceScaleFactor: 1, mobile: false });
  await b.go("/");
  await b.js(`$("#w-join").click()`);
  check(await b.js(`!$("#join-scan") && !$("#code").hidden`) === true,
    "desktop web without touch shows code entry");
  check(await b.js(`!!$("#join-note") && !document.querySelector(".role-pick, .role-opt")`) === true, "the connect screen explains where originals are and has no role cards");
  await b.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await b.go("/?link#j=" + offer.code.replace(/-/g, "").toLowerCase());
  check(await b.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`), "pairing link opens 'join' (beginPairing hook)");
  check(await b.js(`$("#code").value`) === offer.code.replace(/-/g, "").toUpperCase() && await b.js(`!$("#join-scan")`), "pairing link shows the prefilled code without opening the scanner");
  await b.go("/?camera");
  await b.js(`$("#w-join").click()`);
  check(await b.js(`navigator.maxTouchPoints > 0 && !/Android|Mobile/.test(navigator.userAgent)`) === true,
    "the tablet has touch input and a desktop user agent");
  check(await b.js(`!$("#join-scan").hidden && $("#join-scan").classList.contains("primary") && $("#code").hidden && $("#join-camera").hidden`) === true,
    "tablet join leads with QR scan and waits for a tap to open the camera");
  check(await b.js(`document.featurePolicy.allowsFeature("camera") && !document.featurePolicy.allowsFeature("microphone")`) === true,
    "the deployed permissions policy allows the camera and blocks the microphone");
  await b.js(`navigator.mediaDevices.getUserMedia = async () => { throw new DOMException("Denied", "NotAllowedError"); }; $("#join-scan").click()`);
  check(await b.until(`!$("#code").hidden && $("#join-camera").hidden && $("#err").textContent.includes("카메라 권한")`),
    "camera denial falls back to manual entry");
  await b.js(`
    navigator.mediaDevices.getUserMedia = () => new Promise((resolve) => { window.allowCamera = resolve; });
    $("#join-mode").click();
    $("#join-mode").click();
    window.qrCanvas = document.createElement("canvas");
    qrCanvas.width = qrCanvas.height = 320;
    window.cameraStream = qrCanvas.captureStream();
    window.cameraTrack = cameraStream.getVideoTracks()[0];
    allowCamera(cameraStream);
  `);
  check(await b.until(`!$("#code").hidden && cameraTrack.readyState === "ended"`),
    "a permission grant after switching to manual entry releases the camera");
  await b.js(`
    window.drawPairQr = (text) => {
      const qr = HQR.encode(text), ctx = qrCanvas.getContext("2d");
      const cell = Math.floor(320 / (qr.size + 8));
      ctx.fillStyle = "#fff";
      ctx.fillRect(0, 0, 320, 320);
      ctx.fillStyle = "#000";
      qr.modules.forEach((row, y) => row.forEach((black, x) => {
        if (black) ctx.fillRect((x + 4) * cell, (y + 4) * cell, cell, cell);
      }));
    };
    navigator.mediaDevices.getUserMedia = async ({ video, audio }) => {
      if (video.facingMode.ideal !== "environment" || audio !== false) throw new Error("Wrong camera constraints");
      cameraStream = qrCanvas.captureStream();
      cameraTrack = cameraStream.getVideoTracks()[0];
      return cameraStream;
    };
    $("#join-mode").click();
  `);
  await b.until(`$("#join-camera").srcObject === cameraStream`);
  await b.js(`drawPairQr("https://example.com/#j=invalid")`);
  check(await b.until(`$("#code").hidden && $("#pw").hidden && $("#err").textContent.includes("QR 코드")`),
    "an unrelated QR leaves the camera open and does not submit");
  await b.js(`drawPairQr(${JSON.stringify(offer.link)})`);
  check(await b.until(`!document.querySelector("#pw").hidden`, 60000), "found A through the relay, got the bundle; asks for the library password", await b.js(`document.querySelector("#err").textContent`));
  check(await b.js(`cameraTrack.readyState === "ended" && $("#join-camera").hidden && !location.hash`) === true,
    "scanning releases the camera and uses the code without opening the link");
  check(await a.until(`!!document.querySelector("#pair-ok")`, 15000), "A: the offer was used and confirmed");
  await b.js(`document.querySelector("#pw").value = ${JSON.stringify(PW1)}; document.querySelector("#lb").click()`);
  check(await b.until(`document.querySelector("#err").textContent === "비밀번호가 틀렸습니다"`, 20000), "the old password does not open the (changed) bundle");
  await b.js(`document.querySelector("#pw").value = ${JSON.stringify(PW2)}; document.querySelector("#lb").click()`);
  check(await b.until(`!!document.querySelector("#fab")`, 40000), "joined with the library password");
  const bs = await b.js(`(async () => {
    const k = await L.store.meta("keys"), i = L.store.info(), lib = await L.store.meta("lib");
    return { lib: lib.lib, room: k.room, dk: k.dk instanceof CryptoKey && !k.dk.extractable && k.dk.algorithm.name, psk: k.psk instanceof CryptoKey && !k.psk.extractable && k.psk.algorithm.name,
      bundle: k.bundle, inst: k.inst, records: i.records, counter: i.counter, device: i.device, devs: L.view.devices, devMeta: (L.view.meta || {})[i.device], name: S.lib.name, items: S.lib.items.length,
      digestOk: HCore.call("replica.recompute_digest", { h: L.store.h }) === i.digest, relay: L.relay }; })()`);
  const aLib = await a.js(`L.store.lib`), aBundle = await a.js(`L.keys.bundle`);
  check(bs.lib === aLib && bs.room === room && bs.dk === "AES-GCM" && bs.psk === "HMAC" && JSON.stringify(bs.bundle) === JSON.stringify(aBundle) && /^[0-9a-f]{16}$/.test(bs.inst), "B holds the key bundle, non-extractable DK and PSK, the same room id", bs);
  // Three own commits: the device record, the member record, the member fields of the device record. A fourth is the
  // device record's `relay` field, written once after the first sync with A (relayNoteDevice); this read comes before or after
  // it depending on the machine's speed, so both are right, as long as the fourth is that field.
  const devRec = bs.devMeta || {};
  check((bs.counter === 3 || (bs.counter === 4 && typeof devRec.relay === "string" && devRec.relay)) && bs.devs[bs.device] && bs.devs[bs.device].kind === "web" && bs.devs[bs.device].role === "cache" && bs.digestOk, "B: a valid replica with its own device and member records (role cache)", bs);
  // Live sync: B gets A's library from A (both open, the relay between them).
  let same = false;
  for (let i = 0; i < 300 && !same; i++) {
    const [x, y] = [await a.js("JSON.stringify([L.store.info().v, L.store.info().digest])"), await b.js("JSON.stringify([L.store.info().v, L.store.info().digest])")];
    same = x === y;
    if (!same) await wait(200);
  }
  check(same && (await b.until(`S.lib.name === ${JSON.stringify(await a.js("S.lib.name"))}`, 10000)), "B: A's library arrived over sync (equal vectors and checksums, its name)", await b.js(`({ n: S.lib.items.length, name: S.lib.name, st: SYNC.st && SYNC.st.peers })`));
  check(bs.relay === relayUrl, "B keeps the library's relay", bs.relay);
  await noProblems(b, "B");
  // B logs out: everything here is wiped (nothing only-here: no warning count)
  await b.js(`logout()`);
  check(await b.until(`!!document.querySelector("#logout #lo-text")`), "B: logout asks first");
  // No pictures, edits or address-only items only here; but no archive is in this library, so
  // B's own writes (its device record) are on no archive: they may count as other changes (A13),
  // depending on whether the engine has counted them yet.
  const bLo = await b.js(`({ ...document.querySelector("#lo-text").dataset })`);
  check(bLo.pictures === "0" && bLo.edits === "0" && bLo.addresses === "0" && bLo.only === bLo.writes, "B: nothing of the user's only here; only its own writes (device record) may be counted, as no archive holds them (A13)", bLo);
  const notes = await b.js(`["#lo-member", "#lo-copies"].map((s) => (document.querySelector("#logout " + s) || {}).textContent || "")`);
  check(/구성원으로 남습니다/.test(notes[0]) && /연결 끊기/.test(notes[0]) && /다운로드 폴더/.test(notes[1]) && /클립보드 기록/.test(notes[1]), "B: the sheet says to disconnect this device elsewhere, and that downloads and the clipboard history stay", notes);
  await shot(b, "logout-nothing-only-here");
  // What the site keeps besides the store: an Android share parked in Cache Storage and the view settings.
  await b.js(`(async () => { const c = await caches.open("gleanash-share"); await c.put("/__share/1/0", new Response("plain picture")); localStorage.setItem("openFolders", "[\\"f1\\"]"); localStorage.setItem("filters", "{}"); sessionStorage.setItem("temporaryOk", "1"); return true; })()`);
  check(await b.js(`(async () => (await caches.keys()).includes("gleanash-share") && localStorage.getItem("openFolders") !== null)()`), "B: the parked share and the view settings are there before logging out");
  // A wipe that fails: the error stays in the sheet with "다시 시도", and the page is not left.
  await b.js(`window.__same = 1`);
  const lastError = `(() => { const e = document.querySelector("#logout #lo-err"), y = document.querySelector("#lo-yes"); return !!e && !e.hidden && !y.disabled && e.textContent; })()`;
  const failedWith = async (re, what) => {
    await b.js(`document.querySelector("#lo-yes").click()`);
    const shown = await b.until(lastError, 15000);
    const text = shown ? await b.js(lastError) : await b.js(`document.body.innerText.slice(-300)`);
    check(shown && /다 지우지 못했습니다/.test(text) && re.test(text) && (await b.js(`window.__same === 1 && /다시 시도/.test(document.querySelector("#lo-yes").textContent)`)), what, text);
  };
  // The database delete says it succeeded and did nothing: the check afterwards finds the library.
  await b.js(`window.__del = indexedDB.deleteDatabase; indexedDB.deleteDatabase = () => { const r = {}; setTimeout(() => r.onsuccess(), 0); return r; }`);
  await failedWith(/IndexedDB gleanash-p2p is still there/, "B: a database that is still there after the delete is an error");
  // A connection that does not close blocks the delete: that is not success, and after a few seconds it is an error.
  await b.js(`indexedDB.deleteDatabase = window.__del; new Promise((res) => { const r = indexedDB.open("gleanash-p2p"); r.onsuccess = () => { window.__hold = r.result; res(true); }; })`);
  await failedWith(/still open elsewhere/, "B: a blocked delete is an error");
  await wait(3500); // longer than a toast stays
  check(await b.js(`dismissTop() === false && (history.back(), true)`), "B: back, Esc and a click outside do not close the sheet");
  await wait(700);
  check(await b.js(`!!${lastError} && window.__same === 1`), "B: the error is still there");
  await shot(b, "logout-failed");
  // The connection closes; an OPFS removal throws, then does nothing.
  await b.js(`(async () => { window.__hold.close(); await (await navigator.storage.getDirectory()).getDirectoryHandle("gleanash-leftover", { create: true });
    window.__rm = FileSystemDirectoryHandle.prototype.removeEntry; FileSystemDirectoryHandle.prototype.removeEntry = async () => { throw new DOMException("a file is held", "NoModificationAllowedError"); }; })()`);
  await failedWith(/a file is held/, "B: an OPFS removal that throws is an error");
  await b.js(`FileSystemDirectoryHandle.prototype.removeEntry = async () => {}`);
  await failedWith(/OPFS still has gleanash-leftover/, "B: files still in OPFS after the removal are an error");
  await b.js(`FileSystemDirectoryHandle.prototype.removeEntry = window.__rm; document.querySelector("#lo-yes").click()`);
  check(await b.until(`!window.__same && !!document.querySelector("#w-create")`, 15000), "B: the retry succeeds: back to the first screen");
  await noProblems(b, "B (after the failed wipes)"); // nothing behind the sheet ran into the closed store
  check(await b.js(`HStore.exists()`) === false, "B: the store is gone");
  check(await b.js(`(async () => !(await caches.keys()).includes("gleanash-share"))()`), "B: logout deleted the parked share (Cache Storage)");
  check(await b.js(`["openFolders", "filters"].every((k) => localStorage.getItem(k) === null) && sessionStorage.getItem("temporaryOk") === null`), "B: logout deleted the view settings and the session flags");
  await noProblems(a, "A (end)");

  // ---------------------------------------------------------------- A: logout with a second tab open
  console.log("A: logout with a second tab open");
  const a3 = await bA.tab();
  await a3.go("/");
  check(await a3.until(`!!document.querySelector("#fab") && !!S.lib`, 20000), "another tab of the library is open");
  await a.js(`window.__same = 1; logout()`);
  await a.until(`!!document.querySelector("#logout #lo-yes")`);
  await a.js(`document.querySelector("#lo-yes").click()`);
  check(await a.until(`!window.__same && !!document.querySelector("#w-create")`, 20000), "logout succeeds while the other tab is open", await a.js(`(document.querySelector("#lo-err") || {}).textContent`));
  check(await a3.until(`!!document.querySelector("#w-create")`, 20000), "the other tab reloads to the first screen");
  check(await a.js(`(async () => { const r = await navigator.storage.getDirectory(); for await (const n of r.keys()) if (n.startsWith("gleanash-")) return n; return "none"; })()`) === "none", "nothing of the library is left in OPFS");
  await a3.close();

  // ---------------------------------------------------------------- a desktop-made bundle, offered by a Rust peer
  const NETPEER = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "netpeer.exe" : "netpeer");
  const desk = path.join(ROOT, "target", "parity", "desktop.json");
  if (fs.existsSync(NETPEER) && fs.existsSync(desk)) {
    console.log("pairing: a Rust peer offers a desktop-made bundle, browser C joins");
    const D = JSON.parse(fs.readFileSync(desk, "utf8"));
    const p = spawn(NETPEER, [], { stdio: ["pipe", "pipe", "inherit"] });
    procs.push(p);
    const evs = [];
    readline.createInterface({ input: p.stdout }).on("line", (l) => { try { evs.push(JSON.parse(l)); } catch (_) { /* log */ } });
    const code = "K7QM2XPA" + Math.random().toString(36).slice(2, 6).toUpperCase().replace(/[ILOU]/g, "7");
    p.stdin.write(JSON.stringify({ cmd: "pair_offer", relay: relayUrl, code, bundle: { lib: D.snapshot.lib, relay: relayUrl, ...D.bundle } }) + "\n");
    const until = async (pred, ms) => { const end = Date.now() + ms; while (Date.now() < end) { const e = evs.find(pred); if (e) return e; await wait(100); } return null; };
    check(!!(await until((e) => e.ev === "pair_code", 30000)), "Rust peer offers (net::pairing)");
    const bC = await newBrowser();
    const c = await bC.tab();
    await c.go("/#j=" + code);
    await c.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`);
    await c.js(`document.querySelector("#lb").click()`);
    check(await c.until(`!document.querySelector("#pw").hidden`, 60000), "browser found the Rust peer and got the bundle", await c.js(`document.querySelector("#err").textContent`));
    await c.js(`document.querySelector("#pw").value = ${JSON.stringify(D.password)}; document.querySelector("#lb").click()`);
    check(await c.until(`!!document.querySelector("#fab")`, 40000), "the desktop's library password opens the desktop-made bundle in the browser");
    const res = await until((e) => e.ev === "pair_result", 15000);
    check(res && res.ok && res.kind === "web", "Rust side: pairing confirmed by the browser", res);
    // C holds only its own writes (the Rust peer pairs, it does not sync): its device record and its
    // member record, one version each, made by C (three commits: the device record, the
    // member record, the member fields of the device record).
    const cs = await c.js(`(async () => {
      const i = L.store.info(), dev = L.store.device, me = memberDebug().me;
      const recs = HCore.call("replica.ids", { h: L.store.h }).map((id) => { const r = HCore.call("replica.record", { h: L.store.h, id }); return { id, kind: r.kind, vers: r.vers.map((x) => x.dot.join(":")) }; });
      const d = HCore.call("merge.doc", { h: L.store.h, id: dev }) || {};
      return { lib: L.store.lib, room: (await L.store.meta("keys")).room, records: i.records, counter: i.counter, dev, recs, devMember: d.member === me, devKind: d.kind };
    })()`);
    const byKind = (k) => cs.recs.filter((x) => x.kind === k);
    const own = (x) => x.vers.length === 1 && x.vers[0].startsWith(cs.dev + ":");
    check(cs.records === 2 && cs.recs.length === 2 && byKind("d").length === 1 && byKind("d")[0].id === cs.dev && own(byKind("d")[0]) && cs.devKind === "web" && cs.devMember
      && byKind("m").length === 1 && own(byKind("m")[0]) && cs.counter === 3,
      "browser C: exactly its own device record (with its member) and its own member record, one version each", cs);
    const expectRoom = spawnSync(process.execPath, ["-e", `const H=require(${JSON.stringify(path.join(ROOT, "web", "js", "net.js"))});const C=require(${JSON.stringify(path.join(ROOT, "web", "js", "0-crypto.js"))});(async()=>{const r=await C.openBundleRaw(${JSON.stringify(D.password)},${JSON.stringify(D.bundle)});console.log((await H.secretsFromDk(r)).room)})()`], { encoding: "utf8" }).stdout.trim();
    check(cs.lib === D.snapshot.lib && cs.room === expectRoom, "browser C: desktop library id, room derived from the desktop's DK", { cs, expectRoom });
    p.stdin.write(JSON.stringify({ cmd: "exit" }) + "\n");
  } else console.log("  (skipped: Rust peer — build net/examples/netpeer.rs in release and run web/tests/parity.mjs first)");
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  for (const p of procs) killTree(p.pid);
  for (const b of browsers) await b.close();
  srv.close();
  await relay.stop();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
