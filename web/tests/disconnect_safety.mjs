// The losses and words around 연결 끊기.
//   Gleanash Go (a --dev-create library, `DS` answering made-up device rows):
//     - disconnecting the only archive says so in the confirmation and then wants its name typed; another device does not;
//     - members that have not taken the new key since a 연결 끊기 are listed on the device page (and marked in the list);
//     - an archive not seen for a week: "it was only off" first, losing it last; one notice, not two;
//     - after a disconnect, until an archive is met again (the engine's `recheck`): logout and "move to a new phone" say
//       "checking again with the archive PC" instead of the inflated counts.
//   Gleanash (the desktop page with a stand-in `window.__TAURI__`, so the real adapter 1g-tauri.js answers):
//     - a disconnected archive offers keeping its copy first; erasing is the plain button and names the original files,
//       with the scrapbook's name to type;
//     - "keep my copy" offers to disconnect who disconnected it (`member_state.removed_by_ids`).
//   node web/tests/disconnect_safety.mjs [msedge.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };
const J = JSON.stringify;

// ---- the desktop's command surface: this PC (an archive) was disconnected by "iPhone" until `keep_branch`.
const TRANSPORT = `
(() => {
  const listeners = {};
  const S = window.__desk = { removed: true, calls: [] };
  const devices = [
    { id: "dev-1", name: "DESKTOP-8F3K", kind: "desktop", role: "archive", this: true, member: "m1", connected: false, direct: false, sync: "" },
    { id: "ph-1", name: "iPhone", kind: "web", role: "cache", member: "m2", connected: false, direct: false, sync: "" },
  ];
  const members = [{ id: "m1", name: "DESKTOP-8F3K", this: true }, { id: "m2", name: "iPhone", this: false }];
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, payload) => {
        if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
        const env = JSON.parse(new TextDecoder().decode(payload));
        if (!["status", "folders", "counts", "info", "sync_status", "settings", "space", "devices", "members", "member_state", "backup", "list", "recently_deleted", "missing_originals", "plain_copies"].includes(env.cmd)) S.calls.push(env);
        const answer = () => {
          switch (env.cmd) {
            case "status": return { state: "open", name: "Cola", demo: false };
            case "folders": return [];
            case "counts": return { all: 1500, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
            case "info": return { device: "dev-1", dir: "C:\\\\Users\\\\me\\\\Pictures\\\\Cola", hidden: 0, broken: 0, needs_key: [] };
            case "sync_status": return { relay: true, running: false, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [], removed_by: S.removed ? "iPhone" : null };
            case "settings": return { lang: "ko", relay: "wss://relay.example.workers.dev", web_origin: "https://go.example.app", keep_running: true, autostart: true, dpapi: true, remember_key: true, direct: true };
            case "space": return { full: null, read_only: false, unsaved: false, text: "" };
            case "devices": return devices;
            case "members": return members;
            case "member_state": return S.removed ? { me: "m1", removed_by: "iPhone", removed_by_ids: ["m2"] } : { me: "m1", removed_by_ids: [] };
            case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
            case "list": return { rev: 1, total: 0, offset: 0, items: [] };
            case "recently_deleted": return [];
            case "missing_originals": return [];
            case "erase_info": return { library_dir: "C:\\\\Users\\\\me\\\\Pictures\\\\Cola", library_bytes: 5000000000, library_bytes_complete: true, library_name: "Cola", items: 1500, originals: 1234, open: true, sole_archive: null, local_only: null };
            case "keep_branch": S.removed = false; setTimeout(() => (listeners["gl:event"] || (() => {}))({ payload: { ev: "sync" } }), 20); return null;
            case "removal_targets": return [env.member];
            default: return null;
          }
        };
        return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
      },
    },
    event: { listen: async (name, fn) => { listeners[name] = fn; return () => {}; } },
  };
})();
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-disc-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8", env: process.env });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST);
let br = null;
/** Type into the open text dialog and press its button. */
const typeAnswer = (t, v) => t.js(`(() => { const i = document.querySelector("#text-dialog #dlg-in"); i.value = ${J(v)}; document.querySelector("#text-dialog #dlg-ok").click(); return true; })()`);
try {
  // ======================================================== Gleanash Go
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile-go"), base: srv.base });
  const g = await br.tab();
  await g.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await g.go("/");
  await g.js(`localStorage.setItem("lang", "ko")`);
  await g.s("Page.reload");
  check(await g.until(`!!document.querySelector("#w-create")`, 30000), "Go: first screen");
  await g.js(`document.querySelector("#w-create").click()`);
  await g.js(`document.querySelector("#lib-name").value = "cola"; document.querySelector("#pw").value = "library password"; document.querySelector("#pw2").value = "library password"; document.querySelector("#lb").click()`);
  check(await g.until(`!!document.querySelector("#fab") && !!S.lib`, 60000), "Go: library created");

  // This phone after a 연결 끊기 (an id of epoch 1); "My PC" (the only archive) has followed, "Galaxy" has not.
  await g.js(`(() => {
    const records = [
      { id: "phone01_fpfp", name: "iPhone", kind: "web", role: "cache", created: 1, member: "m1" },
      { id: "pc01_fpfp", name: "My PC", kind: "desktop", role: "archive", created: 2, member: "mpc" },
      { id: "gx", name: "Galaxy", kind: "web", role: "cache", created: 3, member: "m3" },
    ];
    const rows = deviceListView({ records, peers: [], links: new Map(), fallbackName: deviceKindLabel, memberIds: new Set(["m1", "mpc", "m3"]), removedIds: new Set(), removing: false,
      me: { id: "phone01_fpfp", member: "m1", kind: "web", role: "cache", name: "iPhone" } });
    DS.devices = () => rows;
    DS.removalTargets = async (m) => [m];
    window.__disc = [];
    DS.disconnect = async (t) => { __disc.push(t); };
    return true;
  })()`);

  console.log("Go: disconnecting the only archive");
  await g.js(`openDisconnect("mpc", "My PC"); true`);
  check(await g.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 5000), "the confirmation opens");
  let body = await g.js(`document.querySelector("#confirm-dialog").innerText`);
  check(body.includes(await g.js(`t("'{0}'은(는) 이 스크랩북의 유일한 보관 기기입니다. 그 PC가 꺼져 있을 뿐이라면 연결을 끊지 마세요.", "My PC")`)) && body.includes("되찾을 수 없습니다"), "it says 'My PC' is the only archive, with the three statements", body);
  await g.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await g.until(`!!document.querySelector("#text-dialog #dlg-in")`, 5000), "then the name is asked");
  body = await g.js(`document.querySelector("#text-dialog").innerText`);
  check(body.includes(await g.js(`t("유일한 보관 기기의 연결 끊기")`)) && body.includes("되찾을") === false && body.includes(await g.js(`t("연결을 끊으려면 «{0}»을(를) 입력하세요", "My PC")`)), "titled and asking for «My PC»", body);
  await typeAnswer(g, "my pc");
  await wait(300);
  check(await g.js(`!!document.querySelector("#text-dialog") && document.querySelector("#text-dialog #dlg-err").textContent.length > 0 && __disc.length === 0`), "another text is refused, nothing disconnected");
  await typeAnswer(g, "My PC");
  check(await g.until(`__disc.length === 1`, 5000) && (await g.js(`JSON.stringify(__disc)`)) === J([["mpc"]]), "the name typed: disconnected", await g.js(`JSON.stringify(__disc)`));
  await g.js(`closeAll(); true`);
  await wait(300);

  console.log("Go: disconnecting a phone");
  await g.js(`__disc.length = 0; openDisconnect("m3", "Galaxy"); true`);
  check(await g.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 5000), "the confirmation opens");
  body = await g.js(`document.querySelector("#confirm-dialog").innerText`);
  check(!body.includes("유일한 보관 기기"), "no only-archive warning", body);
  await g.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await g.until(`__disc.length === 1`, 5000) && !(await g.js(`!!document.querySelector("#text-dialog")`)), "disconnected without a name to type");
  await g.js(`closeAll(); true`);
  await wait(300);

  console.log("Go: devices that have not taken the new key");
  await g.js(`openDevices(); true`);
  check(await g.until(`!!document.querySelector("#member-behind")`, 5000), "the device page lists them");
  const behind = await g.js(`document.querySelector("#member-behind").innerText`);
  check(behind.includes("Galaxy") && !behind.includes("My PC") && !behind.includes("iPhone"), "only Galaxy (My PC followed, this phone is not listed)", behind);
  check(await g.js(`document.querySelectorAll("#dev-tab-list .dev-behind").length === 1 && document.querySelector('#dev-tab-list [data-member="m3"] .dev-behind') !== null`), "and its row is marked");
  await g.js(`closeAll(); true`);
  await wait(300);

  console.log("Go: an archive not seen for 8 days");
  const un = await g.js(`(() => { try {
    const keep = [DS.unseenArchives, DS.archives, archiveDevices];
    DS.unseenArchives = () => [{ name: "My PC", days: 8 }];
    DS.archives = () => [{ id: "pc01_fpfp", name: "My PC" }];
    archiveDevices = () => [["pc01_fpfp", { role: "archive", name: "My PC" }]];
    const text = unseenArchiveText({ name: "My PC", days: 8 }), html = safetyDevicesHtml();
    [DS.unseenArchives, DS.archives, archiveDevices] = keep;
    return { text, unseen: (html.match(/archive-unseen/g) || []).length, one: html.includes('id="one-archive"'),
      normal: t("보관 기기 '{0}'에 {1}일 동안 연결되지 않았습니다. 그 PC가 꺼져 있었을 뿐이라면 정상입니다. 켜면 저절로 따라잡습니다.", "My PC", 8),
      sole: t("그 PC가 유일한 보관 기기입니다. 그 컴퓨터를 정말 잃었을 때만 '연결 끊기'를 하세요. 연결을 끊어도 원본은 돌아오지 않습니다.") };
  } catch (e) { return { error: String(e && e.stack || e) }; } })()`);
  if (un.error) check(false, "the notice could be made", un.error);
  else check(un.text.startsWith(un.normal) && un.text.endsWith(un.sole), "'it was only off' first, losing it (the only archive) last", un.text);
  if (!un.error) check(un.unseen === 1 && !un.one, "one notice for that archive, not also the one-archive notice", un);

  console.log("Go: after a disconnect, before the archive is met again");
  const rc = await g.js(`(() => {
    archiveDevices = () => [["pc01_fpfp", { role: "archive", name: "My PC" }]];
    SYNC.st = Object.assign({}, SYNC.st || {}, { recheck: true, local_writes: 3 });
    return { lo: syncLocalOnly().recheck, n: notYetElsewhere() };
  })()`);
  check(rc.lo === true && rc.n > 0, "syncLocalOnly carries the engine's recheck", rc);
  const mv = await g.js(`(() => { SYNC.st = Object.assign({}, SYNC.st, { recheck: true, local_writes: 3 }); openMovePhone(); return { text: document.querySelector("#mv-count").textContent, want: recheckText(), out: document.querySelector("#mv-out").disabled }; })()`);
  check(mv.text === mv.want && mv.out, "move to a new phone: 'checking again with the archive PC', still waiting", mv);
  await g.js(`closeAll(); true`);
  await wait(300);
  await g.js(`(() => { DS.localOnly = () => ({ pictures: 0, edits: 4, addresses: 0, writes: 2, total: 4, ids: [], bytes: 0, oldest: 0, blocked: { n: 0, bytes: 0 }, recheck: true }); logout(); return true; })()`);
  check(await g.until(`!!document.querySelector("#logout #lo-text")`, 5000), "logout asks");
  const lo = await g.js(`({ text: document.querySelector("#lo-text").innerText, rc: document.querySelector("#lo-text").dataset.recheck, yes: document.querySelector("#lo-yes").innerText, want: recheckText(), edits: t("다른 기기에 아직 보내지 않은 편집 {0}개도 사라집니다.", 4), plain: t("지우고 로그아웃") })`);
  check(lo.rc === "1" && lo.text.includes(lo.want) && !lo.text.includes(lo.edits) && lo.yes.trim() === lo.plain, "logout: the recheck words instead of '4 edits', the plain button", lo);
  await g.js(`closeAll(); true`);
  check(!g.errors.length, "Go: no script errors", g.errors);
  await br.close();
  br = null;

  // ======================================================== Gleanash desktop
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile-desk"), base: srv.base });
  const d = await br.tab();
  await d.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 900, deviceScaleFactor: 1, mobile: false });
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await d.go("/");
  await d.js(`localStorage.setItem("lang", "ko")`);
  await d.s("Page.reload");
  check(await d.until(`!!document.querySelector("#d-side")`, 30000), "desktop: the layout drew");
  console.log("desktop: this archive was disconnected");
  check(await d.until(`!!document.querySelector("#member-removed-sheet")`, 10000), "the removed screen", await d.js(`JSON.stringify(DS.member())`));
  const rs = await d.js(`(() => { const b = [...document.querySelectorAll("#member-removed-sheet .stack button")]; return { ids: b.map((x) => x.id), keep: b[0] && b[0].className, wipe: b[1] && b[1].className, way: document.querySelector("#rm-way-back").textContent }; })()`);
  check(rs.ids.join() === "rm-keep,rm-wipe" && rs.keep.includes("primary") && !rs.wipe.includes("danger"), "keeping the copy comes first and is the primary button; erasing is plain", rs);
  check(rs.way.includes("원본이 모두 있지만") && rs.way.includes("'기기 추가'로 새로 연결"), "it says this PC has every original and not to erase it", rs.way);
  await d.js(`document.querySelector("#rm-wipe").click()`);
  check(await d.until(`!!document.querySelector("#text-dialog #dlg-in")`, 5000), "erasing asks with the scrapbook's name");
  body = await d.js(`document.querySelector("#text-dialog").innerText`);
  check(body.includes("원본 파일 1234개") && body.includes("항목 1500개") && body.includes("«Cola»"), "it names the 1234 original files and wants «Cola»", body);
  await typeAnswer(d, "cola");
  await wait(300);
  check(await d.js(`!__desk.calls.some((c) => c.cmd === "wipe")`), "another text: nothing erased");
  await d.js(`closeTop(); true`);
  await wait(300);
  await d.js(`openDevices(); true`);
  check(await d.until(`!!document.querySelector("#member-removed #mb-keep")`, 5000), "the device page has the same two answers");
  check(await d.js(`[...document.querySelectorAll("#member-removed .actions button")].map((b) => b.id).join() === "mb-keep,mb-wipe"`), "keep first there too");
  await d.js(`document.querySelector("#member-removed #mb-keep").click()`);
  check(await d.until(`__desk.calls.some((c) => c.cmd === "keep_branch")`, 5000), "keep_branch sent");
  check(await d.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 5000), "then a 연결 끊기 of iPhone is offered");
  body = await d.js(`document.querySelector("#confirm-dialog").innerText`);
  check(body.includes(await d.js(`t("'{0}' 연결도 끊을까요?", "iPhone")`)) && body.includes("어느 쪽을 따를지"), "'Disconnect iPhone too?', saying the others will ask which side", body);
  await d.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await d.until(`__desk.calls.some((c) => c.cmd === "disconnect_members")`, 5000), "disconnect sent");
  check(J(await d.js(`__desk.calls.find((c) => c.cmd === "disconnect_members").members`)) === J(["m2"]), "for iPhone only");
  check(!d.errors.length, "desktop: no script errors", d.errors);
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
console.log(fails ? `\n${fails} failed` : "\nall ok");
process.exit(fails ? 1 : 0);
