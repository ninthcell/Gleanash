// The desktop start screens and the "originals are coming" band, in headless Edge with `window.__TAURI__` answering the command surface from this
// file (the shell opens no window without a display). The page code,
// the stylesheet and the strings are the built ones.
//
//  1. the start screen has the "this PC becomes an archive" line and no role card
//  2. create: the new text, no role card, the chosen drive's free space (`disk_free`)
//  3. connect: the "whole library is copied" box, no role card, the free space of the
//     chosen folder; `join` goes out without a `role`
//  4. after connecting: the band "Downloading originals · n / N · x / y" with the numbers
//     of `sync_status.originals_missing`, moving with `sync` events; the warning when the
//     library drive has less free than `bytes`; both gone at 0 missing
//  5. the same four screens in English
// Screenshots (ko) go to target/shots-desktop/ (git-ignored).
//   node web/tests/desk_start.mjs [--port 8979] [--out target/shots-desktop]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 0); // 0: a free port (sweep runs several of these together)
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const W = 1000, H = 760;
const GB = 1073741824;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };

// The command surface (docs/DESKTOP_IPC.md): one envelope in, one answer out. `window.__w` is the
// test's handle: the library's state (open or not, what is missing, the free bytes) and every command sent.
const TRANSPORT = `
window.__w = { open: false, sent: [], free: ${50 * GB}, missing: { count: 1200, bytes: ${8 * GB} }, L: {}, lang: "ko" };
window.__emit = (name, payload) => (window.__w.L[name] || []).forEach((f) => f({ payload }));
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd === "shell") return payload.op === "pick_folder" ? ["D:\\\\Gleanash\\\\lib"] : { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload)), w = window.__w;
      w.sent.push(env);
      const sync = () => ({ relay: "wss://relay.example", running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [],
        peers: [{ device: "dev-phone", name: "Phone", kind: "phone", role: "cache", sync: "in_sync", direct: false }], originals_missing: w.missing });
      const answer = () => {
        switch (env.cmd) {
          case "status": return w.open ? { state: "open", name: "My library", demo: false } : { state: "closed" };
          case "settings": return { lang: w.lang, relay: "wss://relay.example", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "set_settings": return { lang: w.lang, relay: "wss://relay.example", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "disk_free": return { free: w.free };
          case "join": w.open = true; return null;
          case "folders": return [];
          case "counts": return { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP-1", dir: "D:\\\\Gleanash\\\\lib", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return sync();
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [{ id: "dev-this", name: "DESKTOP-1", kind: "desktop", role: "archive", this: true, member: "m1", connected: true, direct: false, sync: "in_sync" }];
          case "members": return [{ id: "m1", name: "PC" }];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "list": return { rev: 1, total: 0, offset: 0, items: [] };
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    },
  },
  event: { listen: async (name, fn) => { (window.__w.L[name] = window.__w.L[name] || []).push(fn); return () => {}; } },
};
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-start-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;
try {
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  const shot = async (name) => {
    fs.mkdirSync(OUT, { recursive: true });
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
  };
  const text = (sel) => t.js(`(document.querySelector(${JSON.stringify(sel)}) || {}).textContent || ""`);
  const click = (sel) => t.js(`document.querySelector(${JSON.stringify(sel)}).click(); true`);
  const noRoleCard = () => t.js(`!document.querySelector(".role-pick, .role-opt, .join-role-q")`);
  const sentOf = (cmd) => t.js(`window.__w.sent.filter((e) => e.cmd === ${JSON.stringify(cmd)})`);

  // One pass in a language: the screens up to the connected library, then the band.
  async function pass(lang, S) {
    console.log("== " + lang);
    await t.js(`localStorage.setItem("lang", ${JSON.stringify(lang)}); sessionStorage.setItem("langSynced", "1"); window.__w.lang = ${JSON.stringify(lang)}; true`);
    await t.js(`window.__w.open = false; window.__w.sent = []; window.__w.free = ${50 * GB}; window.__w.missing = { count: 1200, bytes: ${8 * GB} }; true`);
    await t.go("/");
    if (!(await t.until(`!!document.querySelector("#w-create")`, 20000))) throw new Error("no start screen: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
    const shots = lang === "ko";

    // 1. start
    check((await text("#d-archive-note")) === S.archiveLine, "start: the archive line", await text("#d-archive-note"));
    check(await noRoleCard(), "start: no role card");
    check((await t.js(`document.title`)) === "Gleanash" && (await text("#lf h2")) === "Gleanash", "start: the Windows app is called Gleanash (the web app is Gleanash Go)", await t.js(`[document.title, document.querySelector("#lf h2").textContent]`));
    if (shots) await shot("start-screen");
    // The window's minimum size (760 x 480, desktop-tauri/src/app.rs): nothing to scroll, no native bar.
    // A shorter window scrolls, and the page's own thin indicator shows (no native bar either).
    const metrics = (width, height) => t.s("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
    const fit = () => t.js(`(() => { const l = document.querySelector(".login"); return { over: l.scrollHeight - l.clientHeight, bar: l.offsetWidth - l.clientWidth }; })()`);
    await metrics(760, 480);
    await wait(150);
    const small = await fit();
    check(small.over <= 0 && small.bar === 0, "start: fits the 760 x 480 window with no scrollbar", small);
    if (shots) await shot("start-screen-min");
    await metrics(760, 300);
    await wait(150);
    const meterSeen = await t.latch(`!!document.querySelector(".login > .scroll-meter > span.on")`); // it shows for 650 ms only
    const tiny = await t.js(`(() => { const l = document.querySelector(".login"); l.scrollTop = 40; return { over: l.scrollHeight - l.clientHeight, bar: l.offsetWidth - l.clientWidth }; })()`);
    await wait(200);
    check(tiny.over > 0 && tiny.bar === 0, "start: a window too short scrolls, without a native bar", tiny);
    check(await t.until(meterSeen, 8000), "start: the thin scroll indicator shows while scrolling");
    await metrics(W, H);

    // 2. create
    await click("#w-create");
    await t.until(`!!document.querySelector("#lf[data-mode=create]")`);
    check((await text("#lf .lead")) === S.createLead, "create: the archive text", await text("#lf .lead"));
    check(await noRoleCard(), "create: no role card");
    check(await t.js(`document.querySelector("#d-free").hidden`), "create: no free space before a folder is chosen");
    await click("#pick");
    check(!!(await t.until(`document.querySelector("#d-free") && !document.querySelector("#d-free").hidden`, 5000)), "create: the free space shows after choosing");
    check((await text("#d-free")) === S.createFree, "create: free space of the drive", await text("#d-free"));
    check((await sentOf("disk_free")).some((e) => e.dir === "D:\\Gleanash\\lib"), "create: asked disk_free for the chosen folder");
    if (shots) await shot("create-screen");

    // 3. connect
    await click("#w-back");
    await click("#w-join");
    await t.until(`!!document.querySelector("#lf[data-mode=join]")`);
    check(await noRoleCard(), "connect: no role card");
    check((await text("#d-copynote b")) === S.copyTitle, "connect: the whole-library title", await text("#d-copynote b"));
    check((await text("#d-copynote")).includes(S.copyBody), "connect: the whole-library text", await text("#d-copynote"));
    await click("#pick");
    await t.until(`document.querySelector("#d-free") && !document.querySelector("#d-free").hidden`, 5000);
    check((await text("#d-free")) === S.joinFree, "connect: free space of the folder", await text("#d-free"));
    if (shots) await shot("connect-screen");
    await t.js(`(() => { const c = document.querySelector("#code"), p = document.querySelector("#pw");
      c.value = "K7QM-2XPA-9RTD"; p.value = "a password"; document.querySelector("#lf").requestSubmit(); return true; })()`);
    check(!!(await t.until(`!!document.querySelector("#d-side")`, 15000)), "connect: the library opens", t.errors.slice(-3));
    const join = (await sentOf("join"))[0];
    check(!!join && join.code === "K7QM2XPA9RTD" && !("role" in join) && join.dir === "D:\\Gleanash\\lib", "connect: join goes out without a role", join);
    check(!(await sentOf("set_role")).length, "no set_role command");

    // 4. the band
    check(!!(await t.until(`!!document.querySelector("#d-orig-band")`, 8000)), "band: shown while originals are missing");
    check((await text("#d-orig-band")) === S.band(0, "1,200", "0 B", "8.0 GB"), "band: 0 / 1,200 · 0 B / 8.0 GB", await text("#d-orig-band"));
    check(!(await t.js(`!!document.querySelector("#d-orig-warn")`)), "band: no warning with 50 GB free");
    await t.js(`window.__w.missing = { count: 900, bytes: ${6 * GB} }; window.__emit("gl:event", { ev: "sync", status: { running: true, role: "archive", peers: [], transfers: [], originals_missing: window.__w.missing } }); true`);
    check(!!(await t.until(`document.querySelector("#d-orig-band").textContent.includes("300")`, 8000)), "band: moves with the sync event");
    check((await text("#d-orig-band")) === S.band(300, "1,200", "2.0 GB", "8.0 GB"), "band: 300 / 1,200 · 2.0 GB / 8.0 GB", await text("#d-orig-band"));
    check((await t.js(`document.querySelector(".d-orig-bar i").style.width`)) === "25%", "band: the bar is at 25%");
    if (shots) await shot("originals-band");

    // free space below what is still to come: the warning
    await t.js(`window.__w.free = ${3 * GB} + ${Math.round(0.1 * GB)}; DK.freeAt = 0; loadOrigFree(); true`);
    check(!!(await t.until(`!!document.querySelector("#d-orig-warn")`, 8000)), "warning: shown when free < the bytes still to come");
    check((await text("#d-orig-warn")) === S.warn("6.0 GB", "D:", "3.1 GB"), "warning: text with the sizes and the drive", await text("#d-orig-warn"));
    check(!!(await t.js(`!!document.querySelector("#d-orig-band")`)), "warning: the band stays");
    if (shots) await shot("originals-space-warning");

    // room again: the warning goes
    await t.js(`window.__w.free = ${50 * GB}; DK.freeAt = 0; loadOrigFree(); true`);
    check(!!(await t.until(`!document.querySelector("#d-orig-warn")`, 8000)), "warning: gone when there is room");

    // a file under way counts as received; originals of closed locked folders show as a count of their own
    const send = (missing) => t.js(`window.__w.missing = ${JSON.stringify(missing)}; window.__emit("gl:event", { ev: "sync", status: { running: true, role: "archive", peers: [], transfers: [], originals_missing: window.__w.missing } }); true`);
    await send({ count: 900, bytes: 6 * GB, partial: 2 * GB, locked: 268, locked_receiving: false });
    check(!!(await t.until(`!!document.querySelector("#d-orig-locked")`, 8000)), "locked: the line shows beside the others");
    check((await text("#d-orig-locked")) === S.lockedAlso("268"), "locked: how many at most, no size", await text("#d-orig-locked"));
    check((await text("#d-orig-band")) === S.band(300, "1,200", "4.0 GB", "8.0 GB") + S.lockedAlso("268"), "band: the arrived part of a file counts: 4.0 GB / 8.0 GB", await text("#d-orig-band"));
    check((await t.js(`document.querySelector(".d-orig-bar i").style.width`)) === "50%", "band: the bar is at 50%");
    if (shots) await shot("originals-locked");
    // only locked ones left: shown while one is arriving, with no total
    await send({ count: 0, bytes: 0, partial: 0, locked: 268, locked_receiving: true });
    check(!!(await t.until(`!document.querySelector("#d-orig-locked")`, 8000)), "locked only: one line");
    check((await text("#d-orig-band")) === S.lockedOnly("268"), "locked only: the count", await text("#d-orig-band"));
    check(!(await t.js(`!!document.querySelector(".d-orig-bar") || !!document.querySelector("#d-orig-warn")`)), "locked only: no bar, no warning (sizes unknown)");
    check(!(await t.js(`localStorage.getItem("origPeak:D:\\\\Gleanash\\\\lib")`)), "locked only: no remembered total");
    if (shots) await shot("originals-locked-only");
    // nothing arriving: what is counted may be links, which never get a file
    await send({ count: 0, bytes: 0, partial: 0, locked: 3, locked_receiving: false });
    check(!!(await t.until(`!document.querySelector("#d-orig-band")`, 8000)), "locked only, nothing arriving: no band");

    // all here: the band goes
    await send({ count: 900, bytes: 6 * GB });
    await t.until(`!!document.querySelector("#d-orig-band")`, 8000);
    await t.js(`window.__w.missing = { count: 0, bytes: 0 }; window.__emit("gl:event", { ev: "sync", status: { running: true, role: "archive", peers: [], transfers: [], originals_missing: window.__w.missing } }); true`);
    check(!!(await t.until(`!document.querySelector("#d-orig-band")`, 8000)), "band: gone at 0 missing");
    check(!(await t.js(`localStorage.getItem("origPeak:D:\\\\Gleanash\\\\lib")`)), "band: the remembered total is dropped at 0");
  }

  await pass("ko", {
    archiveLine: "이 PC는 스크랩북의 보관 기기가 됩니다: 모든 사진 원본을 이 PC에 둡니다.",
    createLead: "스크랩북을 둘 빈 폴더를 고르세요. 이 PC가 스크랩북의 보관 기기가 됩니다. 모든 사진 원본이 이 폴더에 저장되고, 휴대폰의 Gleanash Go는 여기서 원본을 가져갑니다.",
    createFree: "이 드라이브의 남은 공간: 50.0 GB",
    copyTitle: "이 PC에 스크랩북 전체를 복사합니다",
    copyBody: "기록과 미리보기, 모든 사진 원본을 고른 폴더로 받습니다. 원본이 많으면 몇 시간 걸릴 수 있고, 스크랩북 크기만큼 디스크 공간이 필요합니다.",
    joinFree: "고른 폴더의 남은 공간: 50.0 GB",
    band: (a, n, x, y) => `원본을 받는 중 · ${a} / ${n}개 · ${x} / ${y}`,
    lockedAlso: (n) => `잠긴 폴더 원본 최대 ${n}개도 받는 중`,
    lockedOnly: (n) => `잠긴 폴더 원본 최대 ${n}개를 받는 중`,
    warn: (need, drive, free) => `공간이 모자랍니다. 원본에 ${need}가 필요한데 ${drive} 드라이브에 ${free}가 남았습니다. 공간을 비우거나 스크랩북을 다른 드라이브로 옮기세요. 받기는 공간이 생기면 이어집니다.`,
  });
  await pass("en", {
    archiveLine: "This PC becomes an archive of the scrapbook: it keeps every original.",
    createLead: "Choose an empty folder for the scrapbook. This PC becomes its archive: every original is stored in this folder, and Gleanash Go on your phone gets originals from here.",
    createFree: "Free space on this drive: 50.0 GB",
    copyTitle: "The whole scrapbook is copied to this PC",
    copyBody: "Records, previews and every original are downloaded into the folder you chose. With many originals this can take hours, and it needs as much disk space as the scrapbook.",
    joinFree: "Free space in the chosen folder: 50.0 GB",
    band: (a, n, x, y) => `Downloading originals · ${a} / ${n} · ${x} / ${y}`,
    lockedAlso: (n) => `Also downloading originals in locked folders · up to ${n}`,
    lockedOnly: (n) => `Downloading originals in locked folders · up to ${n}`,
    warn: (need, drive, free) => `Not enough space. The originals need ${need} but drive ${drive} has ${free} free. Free up space or move the scrapbook to another drive. Downloading resumes when there is room.`,
  });
  const errs = t.errors.filter((e) => !/favicon/.test(e));
  check(!errs.length, "no page errors", errs.slice(0, 3));
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `FAIL: ${fails}` : "all ok");
process.exit(fails ? 1 : 0);
