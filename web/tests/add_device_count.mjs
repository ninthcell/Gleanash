// The add-device screen shows how many devices are members of the library and warns from the 16th member on
// (the 17th device would not fit the official relay's per-room connection cap).
// It only warns: the code, the QR and the link stay.
//   - Gleanash Go (phone, 390x844): a made-up library from a --dev-create build, `DS.devices` answering the rows
//     `deviceListView` makes and a stand-in pairing offer;
//   - Gleanash (desktop, 1100x900): the page as in desk_margins.mjs, `window.__TAURI__` answering the command surface
//     (`devices`, `members`, `pair_offer` and its `pair_code` event), so the real adapter (1g-tauri.js) counts.
// Each case also holds two rows that are no members of the current epoch (a device not admitted yet, a removed one): they
// are not counted. 15 members: no warning; 16: warning; 3: none. ko and en.
//   node web/tests/add_device_count.mjs [--port 8984] [--out target/shots-desktop] [--langs ko,en]
// Screenshots (git-ignored): add-device-<go|desktop>-<lang>-<n>.png for n = 3 and 16.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8984);
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const LANGS = arg("langs", "ko,en").split(",");
const COUNTS = [3, 15, 16, 17];
const SHOT_COUNTS = new Set([3, 16]);
const MAX_PEERS = 16; // the relay's default (relay/src/index.js)

let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400))); if (!ok) fails++; return ok; };

// What the screen must say, by language (the texts come from i18n/strings.json by their Korean key).
const TEXT = {
  ko: { count: (n) => `이 스크랩북의 현재 기기: ${n}대`, warn: (n) => `이 스크랩북에는 이미 기기 ${n}대가 있습니다. 릴레이에는 한 번에 ${MAX_PEERS}대까지만 연결됩니다. 쓰지 않는 기기는 '연결 끊기'로 정리하세요` },
  en: { count: (n) => `Devices in this scrapbook now: ${n}`, warn: (n) => `This scrapbook already has ${n} devices. The relay connects only ${MAX_PEERS} at a time. Tidy up devices you no longer use with 'Disconnect'` },
};

// ---- desktop: the command surface. window.__N members (the first is this device), plus two rows that are not members.
const TRANSPORT = `
(() => {
  const listeners = {};
  const n = +(localStorage.getItem("__n") || 3), lang = localStorage.getItem("lang") || "ko";
  const names = ["DESKTOP-8F3K", "MacBook Air", "iPhone", "Galaxy S24", "iPad", "Pixel 9", "Laptop", "Studio PC"];
  const devices = [], members = [];
  for (let i = 1; i <= n; i++) {
    devices.push({ id: "dev-" + i, name: i === 1 ? names[0] : names[(i - 1) % names.length] + " " + i, kind: i === 1 ? "desktop" : "web", role: i === 1 ? "archive" : "cache", this: i === 1, member: "m" + i, connected: i <= 4, direct: false, sync: "in_sync" });
    members.push({ id: "m" + i, name: "device " + i, this: i === 1 });
  }
  devices.push({ id: "dev-new", name: "Not admitted yet", kind: "web", role: "cache", member: "mnew", connected: false, direct: false, sync: "" });
  devices.push({ id: "dev-gone", name: "Disconnected", kind: "web", role: "cache", member: "mgone", removed: true, connected: false, direct: false, sync: "" });
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, payload) => {
        if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
        const env = JSON.parse(new TextDecoder().decode(payload));
        const answer = () => {
          switch (env.cmd) {
            case "status": return { state: "open", name: "Cola", demo: false };
            case "folders": return [];
            case "counts": return { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
            case "info": return { device: "dev-1", dir: "C:\\\\Users\\\\halla\\\\Pictures\\\\Cola", hidden: 0, broken: 0, needs_key: [] };
            case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
            case "settings": return { lang, relay: "wss://relay.example.workers.dev", web_origin: "https://go.example.app", keep_running: true, autostart: true, dpapi: true, remember_key: true, direct: true };
            case "space": return { full: null, read_only: false, unsaved: false, text: "" };
            case "devices": return devices;
            case "members": return members;
            case "member_state": return { me: "m1" };
            case "backup": return { dest: "D:\\\\Backups\\\\Cola", every: "daily", last: null, archives_unseen: [] };
            case "list": return { rev: 1, total: 0, offset: 0, items: [] };
            case "recently_deleted": return [];
            case "missing_originals": return [];
            case "pair_offer":
              setTimeout(() => (listeners["gl:event"] || (() => {}))({ payload: { ev: "pair_code", code: "K7QM-2XPA-9RTD", link: "https://go.example.app/#join=K7QM-2XPA-9RTD", seconds: 600 } }), 50);
              return null;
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

// ---- what the page shows once the add-device sheet has its code
const PROBE = `(() => {
  const sh = document.querySelector("#add-device");
  if (!sh) return null;
  const R = (e) => (e ? e.getBoundingClientRect() : null);
  const shown = (e) => !!e && !e.hidden && R(e).height > 0;
  const count = sh.querySelector("#pair-members"), warn = sh.querySelector("#pair-members-warn");
  const chain = [count, warn, sh.querySelector("#pair-box")].filter(shown);
  const gaps = [];
  for (let i = 1; i < chain.length; i++) gaps.push(+(R(chain[i]).top - R(chain[i - 1]).bottom).toFixed(1));
  const r = R(sh);
  return {
    count: count && count.textContent, n: count && +count.dataset.count,
    warnShown: shown(warn), warn: warn && warn.textContent.trim(),
    code: shown(sh.querySelector("#pair-code")), qr: shown(sh.querySelector("#pair-qr")), link: shown(sh.querySelector("#pair-link")),
    gaps, rect: [r.left, r.top, r.width, r.height],
  };
})()`;

function verify(label, p, n, lang) {
  const tx = TEXT[lang];
  check(!!p, `${label}: the sheet is open`);
  if (!p) return;
  check(p.n === n &&p.count === tx.count(n), `${label}: says ${tx.count(n)} (the two non-member rows are not counted)`, p);
  const want = n >= MAX_PEERS;
  check(p.warnShown === want, `${label}: ${want ? "warns" : "no warning"} at ${n} members`, p);
  if (want) check(p.warn === tx.warn(n), `${label}: the warning names ${n} devices and the limit ${MAX_PEERS}`, p.warn);
  check(p.code && p.qr && p.link, `${label}: the code, the QR and the link stay`, p);
  check(p.gaps.every((g) => g >= 8), `${label}: boxes at least 8 px apart`, p.gaps);
}

async function shot(t, name, clip) {
  const res = await t.s("Page.captureScreenshot", clip ? { format: "png", clip: { ...clip, scale: 1 } } : { format: "png" });
  if (!res.result) throw new Error("captureScreenshot: " + JSON.stringify(res.error));
  fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(res.result.data, "base64"));
  console.log("  " + name + ".png");
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-add-device-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8", env: process.env });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;
fs.mkdirSync(OUT, { recursive: true });
try {
  // ======================================================== Gleanash Go
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile-go"), base: srv.base });
  const g = await br.tab();
  await g.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await g.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await g.s("Page.bringToFront");
  await g.go("/");
  await g.js(`localStorage.setItem("lang", "ko")`);
  await g.s("Page.reload");
  check(await g.until(`!!document.querySelector("#w-create")`, 30000), "Go: first screen");
  await g.js(`document.querySelector("#w-create").click()`);
  await g.js(`document.querySelector("#lib-name").value = "cola"; document.querySelector("#pw").value = "library password"; document.querySelector("#pw2").value = "library password"; document.querySelector("#lb").click()`);
  check(await g.until(`!!document.querySelector("#fab") && !!S.lib`, 60000), "Go: library created");

  // The rows as the page builds them: n members of the current epoch (this device first) and two that are not.
  const ROWS = (n) => `(() => {
    const records = [], ids = new Set();
    for (let i = 1; i <= ${n}; i++) { records.push({ id: "dev-" + i, name: i === 1 ? "iPhone" : "Device " + i, kind: i === 1 ? "web" : "desktop", role: i === 1 ? "cache" : "archive", created: i, member: "m" + i, by: "" }); ids.add("m" + i); }
    records.push({ id: "dev-new", name: "Not admitted yet", kind: "web", role: "cache", created: 99, member: "mnew", by: "" });
    records.push({ id: "dev-gone", name: "Disconnected", kind: "web", role: "cache", created: 98, member: "mgone", by: "" });
    return deviceListView({ records, peers: [], links: new Map(), fallbackName: deviceKindLabel, memberIds: ids, removedIds: new Set(["mgone"]), removing: false,
      me: { id: "dev-1", member: "m1", kind: "web", role: "cache", name: "iPhone" } });
  })()`;
  for (const lang of LANGS) {
    for (const n of COUNTS) {
      const label = `Go ${lang} ${n}`;
      console.log(label);
      await g.js(`localStorage.setItem("lang", ${JSON.stringify(lang)})`);
      await g.s("Page.reload");
      check(await g.until(`!!document.querySelector("#fab") && !!S.lib`, 60000), `${label}: library open again`);
      await g.js(`(() => { const rows = ${ROWS(n)}; DS.devices = () => rows; DS.pairOffer = async ({ onCode }) => { setTimeout(() => onCode({ code: "K7QM-2XPA-9RTD", link: "https://go.example.app/#join=K7QM-2XPA-9RTD", seconds: 600 }), 20); return { cancel() {} }; }; openAddDevice(); return true; })()`);
      await g.until(`!!document.querySelector("#add-device #pair-code")`, 10000);
      await wait(500);
      const p = await g.js(PROBE);
      verify(label, p, n, lang);
      if (SHOT_COUNTS.has(n)) await shot(g, `add-device-go-${lang}-${n}`);
      await g.js(`closeAll(); true`);
      await wait(300);
    }
  }
  check(!g.errors.length, "Go: no script errors", g.errors);
  await br.close();
  br = null;

  // ======================================================== Gleanash desktop
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile-desk"), base: srv.base });
  const d = await br.tab();
  await d.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 900, deviceScaleFactor: 1, mobile: false });
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  for (const lang of LANGS) {
    for (const n of COUNTS) {
      const label = `desktop ${lang} ${n}`;
      console.log(label);
      await d.go("/");
      await d.js(`localStorage.setItem("lang", ${JSON.stringify(lang)}); localStorage.setItem("__n", ${n})`);
      await d.s("Page.reload");
      check(await d.until(`!!document.querySelector("#d-side")`, 30000), `${label}: the desktop layout drew`);
      check(await d.until(`DS.devices().length >= ${n}`, 10000), `${label}: the adapter has the device list`);
      await d.js(`openAddDevice(); true`);
      await d.until(`!!document.querySelector("#add-device #pair-code")`, 10000);
      await wait(500);
      const p = await d.js(PROBE);
      verify(label, p, n, lang);
      if (p && SHOT_COUNTS.has(n)) {
        const [x, y, w, h] = p.rect, pad = 24;
        await shot(d, `add-device-desktop-${lang}-${n}`, { x: Math.max(0, x - pad), y: Math.max(0, y - pad), width: Math.min(1100, w + 2 * pad), height: Math.min(900, h + 2 * pad) });
      }
      await d.js(`while (document.querySelector(".sheet.open")) closeTop(); true`);
      await wait(300);
    }
  }
  check(!d.errors.length, "desktop: no script errors", d.errors);
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
console.log(fails ? `\n${fails} failed` : "\nall ok");
process.exit(fails ? 1 : 0);
