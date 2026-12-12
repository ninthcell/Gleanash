// A picture dragged in from another web page (web/js/5b-clipboard.js), in real
// headless Edge: the web app as deployed, and a second origin that serves the pictures. Chrome hands such a drag over
// without the file, so the page fetches the picture itself (CORS); when that fails the address alone is saved.
//
// A. fetched: the item, its name and source (the picture's own address, also inside a link), no cookies and no referrer
// B. not fetched: refused (no CORS), not found, not a picture, too large (said or counted), too slow (5 s, with the progress)
// C. not asked at all: a video page's thumbnail, several addresses, a file in the drag
// D. a mood board's drop and paste take the same way
//
// The picture server speaks https (the self-signed test certificate of web/tests/fixtures, the browser starts with
// --ignore-certificate-errors), so the page's deployed Content-Security-Policy is what lets it through, unchanged.
//
//   node web/tests/picture_drop.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import https from "node:https";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PW = "picture drop password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900))); if (!ok) fails++; return ok; };

// ---------------------------------------------------------------- the other web site
/** A PNG of one colour: every colour is another file (equal files would merge into one item). */
function png(rgb, w = 40, h = 30) {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]), len = Buffer.alloc(4), crc = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    crc.writeUInt32BE(zlib.crc32(body));
    return Buffer.concat([len, body, crc]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(w, 0);
  head.writeUInt32BE(h, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.concat([Buffer.from([0]), Buffer.from(Array(w).fill(rgb).flat())]);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", head), chunk("IDAT", zlib.deflateSync(Buffer.concat(Array(h).fill(row)))), chunk("IEND", Buffer.alloc(0))]);
}

let colour = 0;
const nextPng = () => { colour += 37; return png([colour % 256, (colour * 3) % 256, (colour * 7) % 256]); };
const requests = []; // {path, cookie, referer, origin}
/** The first part of the path says how the site behaves. */
const site = https.createServer({
  key: fs.readFileSync(path.join(ROOT, "web", "tests", "fixtures", "tls-test-key.pem")),
  cert: fs.readFileSync(path.join(ROOT, "web", "tests", "fixtures", "tls-test-cert.pem")),
}, (req, res) => {
  const p = new URL(req.url, "http://x").pathname, how = p.split("/")[1];
  requests.push({ path: p, cookie: req.headers.cookie || "", referer: req.headers.referer || "", origin: req.headers.origin || "" });
  const open = { "Access-Control-Allow-Origin": "*", "Cache-Control": "no-store" };
  const picture = (head = open, type = "image/png") => { res.writeHead(200, { ...head, "Content-Type": type }); res.end(nextPng()); };
  if (how === "nocors") return picture({ "Cache-Control": "no-store" });
  if (how === "missing") { res.writeHead(404, { ...open, "Content-Type": "image/png" }); return res.end(nextPng()); }
  if (how === "html") { res.writeHead(200, { ...open, "Content-Type": "text/html" }); return res.end("<p>a page</p>"); }
  if (how === "big") { res.writeHead(200, { ...open, "Content-Type": "image/png", "Content-Length": String(64 * 1024 * 1024 + 1) }); return res.write(nextPng()); }
  if (how === "huge") { // no length: only the bytes tell
    res.writeHead(200, { ...open, "Content-Type": "image/png" });
    const mb = Buffer.alloc(1 << 20);
    let left = 65;
    const more = () => { while (left > 0) { left--; if (!res.write(mb)) return res.once("drain", more); } res.end(); };
    return more();
  }
  if (how === "stuck") { res.writeHead(200, { ...open, "Content-Type": "image/png" }); return res.write(nextPng().subarray(0, 20)); } // never ends
  if (how === "late") return setTimeout(picture, 2500);
  if (how === "type") return picture(open, "Image/PNG; charset=binary");
  picture();
});
await new Promise((r) => site.listen(0, "127.0.0.1", r));
const SITE = `https://127.0.0.1:${site.address().port}`;
const asked = (p) => requests.filter((r) => r.path === p);

// ---------------------------------------------------------------- the app
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-drop-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

/** In the page: drop (or paste) what a drag from a web page carries, and give back the items it made. */
const PAGE = `
window.__png = async (name, colour) => {
  const c = document.createElement("canvas"); c.width = 30; c.height = 20;
  const g = c.getContext("2d"); g.fillStyle = colour; g.fillRect(0, 0, 30, 20);
  return new File([await new Promise((r) => c.toBlob(r, "image/png"))], name, { type: "image/png" });
};
window.__data = ({ uri, plain, html, files = [] }) => {
  const dt = new DataTransfer();
  if (uri) dt.setData("text/uri-list", uri);
  if (plain) dt.setData("text/plain", plain);
  if (html) dt.setData("text/html", html);
  for (const f of files) dt.items.add(f);
  return dt;
};
window.__sleep = (ms) => new Promise((r) => setTimeout(r, ms));
window.__titles = [];
new MutationObserver(() => { for (const h of document.querySelectorAll("#u-title, .bd-busy")) if (h.textContent && !__titles.includes(h.textContent)) __titles.push(h.textContent); }).observe(document, { subtree: true, childList: true });
window.__drop = async (what, n = 1, how = "drop") => {
  const had = new Set(S.lib.items.map((i) => i.id));
  const dt = __data(what);
  document.dispatchEvent(how === "drop" ? new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }) : new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  const t0 = Date.now();
  const fresh = () => S.lib.items.filter((i) => !had.has(i.id));
  while (fresh().length < n && Date.now() - t0 < 20000) await __sleep(50);
  const ms = Date.now() - t0;
  while (!document.querySelector("#s-ok") && Date.now() - t0 < 22000) await __sleep(50);
  const out = fresh().map((i) => ({ name: i.name, ext: i.ext, mime: i.mime, url: i.url, thumb: !!i.has_thumb, pending: !!i.pending }));
  await __sleep(400); closeAll();
  while (layers.length) await __sleep(50);
  await __sleep(400);
  return { items: out, ms };
};
true`;
const img = (src) => `<meta charset="utf-8"><img src="${src}">`;
/** What a browser's drag of a picture carries (`link`: the picture is inside a link to that page). */
const dragged = (src, link) => ({ uri: link || src, plain: link || src, html: link ? `<a href="${link}">${img(src)}</a>` : img(src) });

const srv = await serveDist(OUT);
let br;
try {
  br = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base, args: ["--ignore-certificate-errors"] });
  const a = await br.tab();
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "끌기"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(PAGE);
  // A cookie the site would get, were the request sent with credentials.
  await a.s("Network.setCookie", { name: "session", value: "secret", url: SITE, secure: true, sameSite: "None" });
  const drop = (what, n, how) => a.js(`__drop(${J(what)}, ${n || 1}, ${J(how || "drop")})`);
  const only = (r) => (r && r.items && r.items.length === 1 ? r.items[0] : null);
  const picture = (it, name, url) => !!it && it.name === name && it.url === url && it.ext === "png" && it.mime === "image/png" && it.thumb && !it.pending;
  const address = (it, url) => !!it && it.url === url && it.ext === "url" && it.pending && !it.thumb;

  // ================================================================ A. fetched
  console.log("A: fetched");
  let src = `${SITE}/ok/cat%20one.png?w=1`;
  let r = await drop(dragged(src));
  check(picture(only(r), "cat one", src), "a dragged picture without its file: fetched, with its address as the source", r);
  check(asked("/ok/cat%20one.png").length === 1 && asked("/ok/cat%20one.png")[0].origin === srv.base && !asked("/ok/cat%20one.png")[0].cookie && !asked("/ok/cat%20one.png")[0].referer, "…asked once, with no cookie and no referrer", asked("/ok/cat%20one.png"));
  check((await a.js(`__titles.length`)) === 0, "a quick one shows no progress", await a.js(`__titles`));
  // The cookie check above means something only if a request with credentials would carry it.
  await a.js(`fetch(${J(`${SITE}/ok/control.png`)}, { credentials: "include" }).then(() => true, () => true)`);
  check(asked("/ok/control.png").length === 1 && asked("/ok/control.png")[0].cookie === "session=secret", "(control: with credentials the cookie goes along)", asked("/ok/control.png"));
  src = `${SITE}/ok/linked.png`;
  r = await drop(dragged(src, "https://art.example/work/7"));
  check(picture(only(r), "linked", src), "a picture inside a link: the source is still the picture's address", r);
  src = `${SITE}/ok/photo-123?fm=png`;
  r = await drop({ html: img(src) });
  check(picture(only(r), "photo-123", src), "an address without an extension: the type's", r);
  src = `${SITE}/ok/`;
  r = await drop({ html: img(src) });
  check(only(r) && /^붙여넣은 이미지 /.test(only(r).name) && only(r).url === src && only(r).thumb, "an address that ends in no name: a pasted picture's name", r);
  src = `${SITE}/type/typed.png`;
  r = await drop(dragged(src));
  check(picture(only(r), "typed", src), "the type is read without case or parameters", r);
  src = `${SITE}/ok/by-address.png`;
  r = await drop({ plain: src }, 1, "paste");
  check(picture(only(r), "by-address", src), "a pasted address of a picture file: fetched too", r);

  // ================================================================ B. not fetched
  console.log("B: not fetched: the address alone");
  for (const [how, what] of [["nocors", "the site refuses (no CORS)"], ["missing", "not found"], ["html", "not a picture"], ["big", "larger than 64 MB by its length"], ["huge", "larger than 64 MB by its bytes"]]) {
    src = `${SITE}/${how}/a.png`;
    r = await drop(dragged(src));
    check(address(only(r), src) && asked(`/${how}/a.png`).length === 1, `${what}: an address-only item`, r);
  }
  await a.js(`__titles.length = 0`);
  src = `${SITE}/stuck/a.png`;
  r = await drop(dragged(src));
  check(address(only(r), src) && r.ms >= 4900 && r.ms < 10000, "an answer that does not end: given up after 5 s, an address-only item", r);
  check((await a.js(`__titles`)).includes("그림 받는 중…"), "…with the progress sheet while it waited", await a.js(`__titles`));
  await a.js(`__titles.length = 0`);
  src = `${SITE}/late/slow.png`;
  r = await drop(dragged(src));
  check(picture(only(r), "slow", src) && (await a.js(`__titles`)).includes("그림 받는 중…"), "a slow one (2.5 s): the progress, then the picture", { r, titles: await a.js(`__titles`) });

  // ================================================================ C. not asked
  console.log("C: not asked");
  const before = requests.length;
  const video = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
  r = await drop(dragged(`${SITE}/ok/thumb.png`, video));
  check(address(only(r), video), "a video page's thumbnail: the link item, as before", r);
  r = await drop({ plain: `${SITE}/ok/one.png ${SITE}/ok/two.png` }, 2, "paste");
  check(r.items.length === 2 && r.items.every((i) => i.ext === "url"), "several addresses: address-only items", r);
  r = await a.js(`(async () => __drop({ files: [await __png("held.png", "#c00")], html: ${J(img(`${SITE}/ok/held.png`))}, uri: "https://art.example/work/8" }))()`);
  check(picture(only(r), "held", `${SITE}/ok/held.png`), "a drag with its file: the file, the img address as the source", r);
  r = await a.js(`(async () => __drop({ files: [await __png("image.png", "#0c0")], html: ${J(img(`${SITE}/ok/unnamed.png`))} }))()`);
  check(only(r) && /^붙여넣은 이미지 /.test(only(r).name) && only(r).url === `${SITE}/ok/unnamed.png`, "an unnamed picture (image.png): named, with the img address", r);
  r = await a.js(`(async () => __drop({ files: [await __png("image.png", "#00c"), await __png("second.png", "#cc0")], html: ${J(img(`${SITE}/ok/pair.png`))} }, 2))()`);
  check(r.items.length === 2 && r.items.every((i) => !i.url && i.thumb), "two files: no source from the one img", r);
  check(requests.length === before, "none of these asked the site", requests.slice(before));

  // ================================================================ D. a mood board
  console.log("D: a mood board");
  const id = await a.js(`DS.boardNew("끌기 보드", null, [])`);
  await a.js(`(async () => { await DS.reload(); openBoard(${J(id)}); return true; })()`);
  check(await a.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 20000), "a board");
  const onStage = (what, how) => a.js(`(() => {
    const dt = __data(${J(what)}), stage = document.querySelector(".mboard .bd-stage");
    const o = { bubbles: true, cancelable: true, clientX: 500, clientY: 400 };
    stage.dispatchEvent(${J(how)} === "drop" ? new DragEvent("drop", { ...o, dataTransfer: dt }) : new ClipboardEvent("paste", { ...o, clipboardData: dt }));
    return true;
  })()`);
  const lastItem = () => a.js(`(() => { const i = BOARD.els[BOARD.els.length - 1].item; return { name: i.name, url: i.url, ext: i.ext, thumb: !!i.has_thumb }; })()`);
  await a.js(`__titles.length = 0`);
  src = `${SITE}/late/on-board.png`;
  await onStage(dragged(src), "drop");
  check(await a.until(`BOARD.els.length === 1`, 20000), "a dragged picture is put on it");
  r = await lastItem();
  check(r.name === "on-board" && r.url === src && r.ext === "png" && r.thumb, "…as a picture with its source", r);
  check((await a.js(`__titles`)).includes("그림 받는 중…") && (await a.js(`!document.querySelector(".bd-busy")`)), "the board's busy line said it was downloading", await a.js(`__titles`));
  src = `${SITE}/nocors/on-board.png`;
  await onStage(dragged(src), "paste");
  check(await a.until(`BOARD.els.length === 2`, 20000), "a refused one is put on it too");
  r = await lastItem();
  check(r.url === src && r.ext === "url", "…as an address", r);

  check(a.errors.length === 0, "no page errors", a.errors);
  check((await a.js(`__csp`)).length === 0, "no CSP violations", await a.js(`__csp`));
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close().catch(() => {});
  srv.close();
  site.closeAllConnections();
  site.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all passed");
process.exit(fails ? 1 : 0);
