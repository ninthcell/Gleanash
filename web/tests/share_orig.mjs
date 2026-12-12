// The share target in headless Edge with the built app: a web page of another site cannot put things into the library through
// the share target; what the worker cannot tell from the system's share sheet is saved only when confirmed; an
// `/__orig/` answer is sandboxed and is never a page; a relay link made with an earlier key is refused; a saved file's
// name and type are cleaned. (The worker's rules one by one: sw_unit.mjs.)
//
//   node web/tests/share_orig.mjs [browser.exe] [--port N] [--shot file.png]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-shareorig-"));
const OUT = path.join(tmp, "dist");
{
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);

// The other site (127.0.0.1 against the app's localhost): a page that submits a form to the share target by itself.
const evil = http.createServer((req, res) => {
  const hide = req.url.startsWith("/hidden");
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  res.end(`<!doctype html>${hide ? '<meta name="referrer" content="no-referrer">' : ""}<form method="post" enctype="multipart/form-data" action="${srv.base}/share">
    <input name="url" value="https://example.com/from-another-site.png"><input name="title" value="x"></form>`);
});
await new Promise((r) => evil.listen(0, "127.0.0.1", r));
const EVIL = `http://127.0.0.1:${evil.address().port}`;
let br = null;

const parked = (t) => t.js(`caches.open("gleanash-share").then((c) => c.keys()).then((k) => k.length)`);
const items = (t) => t.js(`S.lib.items.length`);
const ready = `typeof S !== "undefined" && !!S.lib && !!navigator.serviceWorker.controller && !!document.querySelector("#fab")`;
const asking = `!!document.querySelector("#confirm-dialog")`;
const answer = async (t, id) => { await t.js(`document.querySelector(${J(id)}).click()`); await t.until(`!(${asking})`, 5000); await wait(700); };
/** A file shared by the system: a form from the app's own page, which sends `Origin: null` as its pages have no referrer. */
const shareFiles = (t, names) => t.js(`(() => {
  const f = document.createElement("form"); f.method = "POST"; f.action = "/share"; f.enctype = "multipart/form-data";
  const file = document.createElement("input"); file.type = "file"; file.name = "files"; file.multiple = true;
  const dt = new DataTransfer();
  ${J(names)}.forEach((n, i) => dt.items.add(new File([new Uint8Array([137, 80, 78, 71, i])], n, { type: "image/png" })));
  file.files = dt.files; f.append(file); document.body.append(f); f.submit(); return true; })()`);

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.go("/");
  await t.js(`createLibrary("share test", "share test password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.go("/");
  check(await t.until(ready, 30000), "the library is open and the service worker is in control");
  const n0 = await items(t);

  console.log("1: another site's form");
  await t.s("Page.navigate", { url: EVIL + "/" });
  await t.until(`!!document.forms[0]`);
  await t.js(`document.forms[0].submit()`);
  await wait(1500);
  // The browser's own error page: the worker answered 403 with nothing (the server's 404 for a POST it passed on has a body).
  check((await t.js(`location.href`)).startsWith("chrome-error://") && (await t.js(`document.body.textContent`)).includes("403"), "refused with 403, the app does not open", await t.js(`[location.href, document.body.textContent.slice(0, 200)]`));
  await t.go("/");
  check(await t.until(ready, 30000), "the app again");
  await wait(500);
  check((await parked(t)) === 0 && !(await t.js(asking)) && (await items(t)) === n0, "nothing parked, nothing asked, nothing saved", { parked: await parked(t) });

  console.log("2: another site that hides itself (no-referrer): asked, and refused by the user");
  await t.s("Page.navigate", { url: EVIL + "/hidden" });
  await t.until(`!!document.forms[0]`);
  await t.js(`document.forms[0].submit()`);
  check(await t.until(`location.origin === ${J(srv.base)} && ${asking}`, 30000), "the app asks before it saves");
  const body = await t.js(`document.querySelector("#confirm-dialog").textContent`);
  check(body.includes("https://example.com/from-another-site.png") && body.includes("직접 공유한 것이 아니면"), "it shows the address", body);
  check((await items(t)) === n0, "nothing saved yet");
  await answer(t, "#dlg-no");
  check((await items(t)) === n0 && (await parked(t)) === 0, "cancel: nothing saved, the parked share is gone", { parked: await parked(t) });

  console.log("3: a share of two files, confirmed");
  await shareFiles(t, ["one.png", "tw‮o.png"]);
  check(await t.until(asking, 30000), "asked");
  const files = await t.js(`document.querySelector("#confirm-dialog .body-text").innerText`);
  check(files.includes("파일 2개") && files.includes("one.png") && files.includes("two.png"), "it says how many files and which (format characters left out)", files);
  if (arg("shot", "")) { await wait(500); fs.writeFileSync(arg("shot"), Buffer.from((await t.s("Page.captureScreenshot", { format: "png" })).result.data, "base64")); }
  await answer(t, "#dlg-ok");
  check(await t.until(`S.lib.items.length === ${n0 + 2}`, 20000), "saved", await items(t));
  check(await t.until(`caches.open("gleanash-share").then((c) => c.keys()).then((k) => k.length === 0)`, 10000), "the parked files are gone", await parked(t));
  await t.js(`closeAll()`);
  await wait(700);

  console.log("3b: a share left behind goes after a day");
  const old = String(Date.now() - 2 * 24 * 3600 * 1000);
  const parkOld = () => t.js(`caches.open("gleanash-share").then(async (c) => {
    await c.put("/__share/${old}/0", new Response("x", { headers: { "Content-Type": "image/png", "X-Name": "old.png" } }));
    await c.put("/__share/${old}/meta", new Response(JSON.stringify({ title: "", text: "", url: "", files: 1, bytes: 1 }))); return true; })`);
  const hasOld = () => t.js(`caches.open("gleanash-share").then((c) => c.keys()).then((k) => k.some((r) => r.url.includes("/${old}/")))`);
  await parkOld();
  check(await hasOld(), "an old share parked by hand");
  await t.js(`handleIncoming().then(() => true)`);
  await wait(300);
  check((await parked(t)) === 0 && !(await t.js(asking)) && (await items(t)) === n0 + 2, "the page drops it unasked", { parked: await parked(t) });
  await parkOld();
  await shareFiles(t, ["three.png"]);
  check(await t.until(asking, 30000), "a new share is asked about");
  check(!(await hasOld()), "the worker dropped the old one when it parked the new one");
  await answer(t, "#dlg-no");
  check(await t.until(`caches.open("gleanash-share").then((c) => c.keys()).then((k) => k.length === 0)`, 10000) && (await items(t)) === n0 + 2, "refused: nothing parked, nothing saved", await parked(t));

  console.log("4: /__orig/");
  await t.js(`DS.addFile(new File([new Uint8Array(4096).map((_, i) => i % 7)], "clip.mp4", { type: "video/mp4" }), { folders: [], tags: [] }).then(() => DS.reload())`);
  check(await t.until(`S.lib.items.some((i) => i.name === "clip" && i.mime === "video/mp4")`, 20000), "a video added");
  const IT = `S.lib.items.find((i) => i.name === "clip")`;
  const head = (mime, range) => t.js(`(async () => { const s = await originalStreamURL(${mime === null ? IT : `{ ...${IT}, mime: ${J(mime)} }`});
    const r = await fetch(s.url, ${range ? `{ headers: { Range: "bytes=0-99" } }` : "{}"}); const n = (await r.arrayBuffer()).byteLength;
    return { url: s.url, status: r.status, n, type: r.headers.get("Content-Type"), csp: r.headers.get("Content-Security-Policy"), nosniff: r.headers.get("X-Content-Type-Options") }; })()`);
  const whole = await head(null, false);
  check(whole.status === 200 && whole.n === 4096 && whole.type === "video/mp4" && whole.csp === "sandbox; default-src 'none'" && whole.nosniff === "nosniff", "whole file: type, sandbox, nosniff", whole);
  const part = await head(null, true);
  check(part.status === 206 && part.n === 100 && part.csp === "sandbox; default-src 'none'" && part.nosniff === "nosniff", "a range", part);
  const bad = await head("video/mp4,text/html", false);
  check(bad.type === "application/octet-stream", "a hostile type is not passed on", bad);
  const nav = await head(null, false);
  const t2 = await br.tab();
  await t2.go(nav.url);
  const page = await t2.js(`({ text: document.body ? document.body.textContent : "", status: performance.getEntriesByType("navigation")[0]?.responseStatus, type: document.contentType })`);
  check(page.status === 404 || (page.status === undefined && !page.text), "opened as a page: 404", page);
  await t2.close();

  console.log("5: a relay link made with an earlier key");
  const relay = await t.js(`(async () => {
    const other = await crypto.subtle.importKey("raw", crypto.getRandomValues(new Uint8Array(48)), { name: "HMAC", hash: "SHA-384" }, false, ["sign"]);
    const keys = L.keys;
    L.keys = { ...keys, epochs: [{ n: 0, id: "", psk: other }, ...(keys.epochs || [])] };
    const link = async (psk) => "#" + (await HNet.relayQrParams("relay.example.test", psk));
    const old = await relayAcceptHash(await link(other)), before = L.relay;
    const now = await relayAcceptHash(await link(keys.psk));
    L.keys = keys;
    return { old, before, now, after: L.relay }; })()`);
  check(relay.old === "mismatch" && !String(relay.before).includes("relay.example.test"), "the earlier epoch's link is refused and changes nothing", relay);
  check(relay.now === "ok" && String(relay.after).includes("relay.example.test"), "the current one is taken", relay);

  console.log("6: names and types that go out");
  // The desktop's `safe_name` cases (src/demo.rs tests), and its `safe_file_name`.
  const cases = [
    ["..\\..\\Windows\\evil.exe", "_.._Windows_evil.exe"], ["../../etc/passwd", "_.._etc_passwd"], ["C:\\x.jpg", "C__x.jpg"], ["...", "file"],
    ["CON.jpg", "_CON.jpg"], ["nul", "_nul"], ["com7.png", "_com7.png"], ["console.png", "console.png"], ["COM¹", "_COM¹"], ["COM10", "COM10"],
    ["photo‮gpj.exe", "photogpj.exe"], ["﻿a​b⁦c\u{e0041}.‏png", "abc.png"], ["‮‍", "file"], ["C­ON", "_CON"],
    ["a.lnk . ", "a.lnk.txt"], ["a ".repeat(100), "a ".repeat(60).trimEnd()], ["a.URL", "a.URL.txt"], ["a.searchConnector-ms", "a.searchConnector-ms.txt"], ["노을.png", "노을.png"], ["a\nb\u0000.png", "a_b_.png"],
  ];
  const got = await t.js(`${J(cases.map((c) => c[0]))}.map(safeFileName)`);
  check(J(got) === J(cases.map((c) => c[1])), "safeFileName gives the desktop's names", got.filter((g, i) => g !== cases[i][1]));
  const long = await t.js(`safeFileName("가".repeat(300) + ".jpeg")`);
  check([...long].length <= 120 && long.endsWith(".jpeg"), "a long name keeps its extension", long);
  const out = await t.js(`(async () => {
    let seen = null;
    const click = HTMLAnchorElement.prototype.click, make = URL.createObjectURL;
    let type = "";
    URL.createObjectURL = (b) => { type = b.type; return make(b); };
    HTMLAnchorElement.prototype.click = function () { seen = this.download; };
    await saveOriginal({ ...${IT}, name: "..\\u202e/evil", ext: "lnk", mime: "text/html,x" });
    HTMLAnchorElement.prototype.click = click; URL.createObjectURL = make;
    return { name: seen, type }; })()`);
  check(out.name === "_evil.lnk.txt" && out.type === "application/octet-stream", "saving an item with a hostile name and type", out);

  const csp = await t.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !t.errors.length, "no script errors or CSP violations", { csp, errors: t.errors.slice(0, 3) });
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  evil.close();
  await wait(500);
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
