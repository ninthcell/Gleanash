// Cross-implementation parity between the desktop's Rust code and the web
// code.
//   node web/tests/parity.mjs
// 1. cargo test -p gleanash-wasm --test parity desktop_writes: a library made
//    with src/crypto.rs (compiled into the test unchanged) + the core.
// 2. Here, with web/js (Web Crypto + core.wasm): open it all — key bundle,
//    records, vault record and lock check, an item under a folder password,
//    preview and original — and compare fixed-nonce vectors byte for byte.
// 3. Write a library the web way (web.json) and let
//    cargo test … web_reads open it with the desktop's code.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import vm from "node:vm";
import { loadCore, HCore, HCrypto, MiniSession, checker } from "./core_harness.mjs";

const DIR = path.join(ROOT, "target", "parity");
fs.mkdirSync(DIR, { recursive: true });
const { check, done } = checker();
const te = new TextEncoder(), td = new TextDecoder();
const cargo = (test, env = {}) => {
  const r = spawnSync("cargo", ["test", "-p", "gleanash-wasm", "--test", "parity", "--", test, "--exact", "--nocapture"], { cwd: ROOT, encoding: "utf8", env: { ...process.env, PARITY_DIR: DIR, ...env } });
  if (r.status !== 0) console.log(r.stdout.slice(-3000), r.stderr.slice(-3000));
  return r.status === 0 ? r.stderr : null;
};

await loadCore();
console.log("desktop → web");
fs.rmSync(path.join(DIR, "desktop.json"), { force: true });
// browser.json is written by pwa_flow; web_reads reads it when it exists, so a
// leftover from an earlier run (other password) would fail this suite.
fs.rmSync(path.join(DIR, "browser.json"), { force: true });
check(cargo("desktop_writes") !== null, "desktop (src/crypto.rs) wrote a library");
const D = JSON.parse(fs.readFileSync(path.join(DIR, "desktop.json"), "utf8"));
const canonC = (v) => (Array.isArray(v) ? v.map(canonC) : v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, canonC(v[k])])) : v);

// The page's File.slice loop for the date taken (`probeTaken`, web/js/1b-session.js), run here
// with the loaded core: it must give the desktop explorer's answer for the same fixture vector.
const pctx = vm.createContext({
  console, HCore, HCrypto, TextEncoder: te, TextDecoder: td, btoa, atob, crypto: globalThis.crypto,
  navigator: { userAgent: "", platform: "", maxTouchPoints: 0 },
  matchMedia: () => ({ matches: false }), addEventListener: () => {},
  document: { querySelector: () => null }, t: (s) => s,
});
pctx.window = pctx;
pctx.GLEANASH_VERSION = "";
vm.runInContext(fs.readFileSync(path.join(ROOT, "web", "js", "1b-session.js"), "utf8"), pctx, { filename: "js/1b-session.js" });
const probeTaken = vm.runInContext("probeTaken", pctx);
const tk = await probeTaken(new Blob([HCrypto.b64d(D.expect.taken.b64)]), D.expect.taken.now, () => D.expect.taken.offset_min);
check(tk && tk.taken === D.expect.taken.taken && (tk.taken_off ?? null) === (D.expect.taken.taken_off ?? null), "taken: web probeTaken = desktop explorer (same fixture)", { web: tk, desktop: D.expect.taken });

// fixed vectors
const V = D.vectors, vk = await HCrypto.aesKey(HCrypto.b64d(V.key)), nonce = te.encode(V.nonce);
const s = async (aad, data) => HCrypto.b64e(await HCrypto.seal(vk, aad, typeof data === "string" ? te.encode(data) : data, nonce));
check(await s("gleanash:item:abcd", '{"name":"한글"}') === V.record, "item record seal = desktop bytes");
check(await s(HCrypto.recordAad("f", "f1"), "{}") === V.folder && await s(HCrypto.recordAad("v", "k1"), "{}") === V.vault && await s(HCrypto.recordAad("n", "library"), "{}") === V.meta && await s(HCrypto.recordAad("d", "d1"), "{}") === V.device, "folder / vault / meta / device AADs");
check(await s("gleanash:lock:k1", "ok") === V.lock, "lock check AAD and bytes");
check(HCrypto.b64e(await HCrypto.sealFileLegacy(V.key, "i1", "thumb", new Uint8Array([0x89, 0x50, 0x4e, 0x47]), nonce)) === V.thumb && HCrypto.b64e(await HCrypto.sealFileLegacy(V.key, "i1", "original", new Uint8Array([0xff, 0xd8, 0xff]), nonce)) === V.original, "legacy preview / original file seals (read-only format)");
check(HCrypto.isSegmented(HCrypto.b64d(D.blobs["y/original"])) && HCrypto.isSegmented(HCrypto.b64d(D.blobs["y/thumb"])), "the desktop writes segmented files (docs/FILE_FORMAT.md)");
check(HCrypto.b64e(await HCrypto.openFile(V.key, "i1", "original", HCrypto.b64d(V.original))) === HCrypto.b64e(new Uint8Array([0xff, 0xd8, 0xff])), "a legacy file still opens");
// §13.4: a frozen replica (the desktop's frozen/<epoch>.json, the web's meta "frozen:<id>") is the same bytes.
{
  const f = D.frozen_from;
  const { h } = HCore.call("replica.restore", { snapshot: f.snapshot });
  HCore.call("replica.set_epoch", { h, epoch: 1, cuts: f.cuts, fps: f.fps });
  check(HCore.callText("replica.freeze", JSON.stringify({ h })) === D.frozen, "a replica frozen in core.wasm = the desktop's bytes");
  const back = HCore.call("replica.thaw", { frozen: D.frozen, device: "backdev01_abcdefgh" });
  check(back.was === "frozendev01_abcdefgh" && JSON.stringify(back.v) === JSON.stringify(HCore.call("replica.info", { h }).v), "the desktop's frozen replica thaws under a new id");
}
const salt = te.encode("0123456789abcdef");
check(HCrypto.b64e(await HCrypto.hkdf(await HCrypto.pbkdf2("비밀번호 pass", salt, 1000), "gleanash kek")) === V.kek, "KEK = HKDF(PBKDF2(password))");
check(HCrypto.b64e(await HCrypto.pbkdf2("folder", salt, 1000)) === V.lock_key, "folder key = PBKDF2(password)");

// The constants src/crypto.rs checks in matches_web_crypto (formerly printed by
// server/tests/crypto_parity.mjs); the parity test above runs that Rust test too.
const mk = await HCrypto.pbkdf2("비밀번호 pass", salt, 1000);
const classic = {
  VECTOR_MK: HCrypto.b64e(mk), VECTOR_AUTH: HCrypto.b64e(await HCrypto.hkdf(mk, "gleanash auth")), VECTOR_KEK: HCrypto.b64e(await HCrypto.hkdf(mk, "gleanash kek")),
  VECTOR_SEALED: HCrypto.b64e(await HCrypto.seal(await HCrypto.aesKey(await HCrypto.hkdf(mk, "gleanash kek")), "gleanash:item:abcd", te.encode('한글 {"x":1}'), nonce)),
};
check(classic.VECTOR_MK === "pwRXJmO7zKSz5gam9Zfojh+1QecSwbSu+mDaUAM+sGI=" && classic.VECTOR_AUTH === "S5RhtGR+y3ClXM8zCJ4Hw3PCBDcLQtYhFc48sqvbsNU=" && classic.VECTOR_KEK === "OmUSEofVwPgaYbKL6z6HpPQ5JQocOmZi7usr9Wv30XI=" && classic.VECTOR_SEALED === "bm9uY2UtMTJieXRlUxb7K+EzofIgb/IHFVNWekRq1AGMiKvk69n2iahT", "the vectors src/crypto.rs asserts (matches_web_crypto)", classic);

// the library
check((await HCrypto.openBundleRaw("wrong", D.bundle)) === null, "wrong library password does not open the bundle");
const raw = await HCrypto.openBundleRaw(D.password, D.bundle);
check(raw && raw.length === 32, "library password opens the desktop's key bundle");
// The backup key in the bundle: the desktop wrote both fields, the web opens them.
{
  const dbk = await HCrypto.openBundleBk(D.password, D.bundle);
  check(dbk && HCrypto.b64e(dbk) === D.bk && HCrypto.b64e(await HCrypto.openBk(raw, D.bundle.bk)) === D.bk && (await HCrypto.openBundleBk("wrong", D.bundle)) === null, "the desktop's bundle: the password and the library key open the same backup key");
}
const dk = await HCrypto.aesKey(raw);
raw.fill(0);
const { h } = HCore.call("replica.restore", { snapshot: D.snapshot });
const S = new MiniSession(h, dk, "webdev1");
let v = await S.view();
check(v.broken.length === 0, "every record opens (DK)", v.broken);
check(v.meta.library.name === "데스크톱 라이브러리" && JSON.stringify(v.meta.library.keys) === JSON.stringify(D.bundle), "library record: name and synced key bundle");
check(v.devices[D.device] && v.devices[D.device].kind === "desktop" && v.devices[D.device].role === "archive", "device record", v.devices);
// `temp`: read from a temporary device's record; absent without it; core.wasm writes the same plaintext
// bytes the desktop did (the same record made here with the same stamps).
check(v.devices.pubpc && v.devices.pubpc.temp === D.expect.pc_temp && !("temp" in v.devices[D.device]), "device record: `temp` of a temporary device; none on the desktop's", v.devices);
check(D.expect.pc_plain.includes(`"temp":${D.expect.pc_temp}`) && JSON.stringify(v.meta.pubpc) === JSON.stringify(JSON.parse(D.expect.pc_plain)), "…the merged record here is the desktop's plaintext", { web: v.meta.pubpc, desktop: D.expect.pc_plain });
check(v.hidden.includes("x") && !v.items.some((i) => i.id === "x"), "item in the locked folder hidden without its password");
// The relay fields: the desktop's `relay` and `relay_old` (one stamp) and its device record's `relay`,
// read with the web's own rules (js/1b-relay.js, run alone here).
const R = vm.runInContext(fs.readFileSync(path.join(ROOT, "web", "js", "1b-relay.js"), "utf8") + ";(" + "{ relayNorm, relaySame, relayUsable, relayHost, relayOldList, relayOfRecord, relayStale })", vm.createContext({}), { filename: "1b-relay.js" });
const oldKeyed = (l) => JSON.stringify(l.map((x) => ({ url: x.url, until: x.until }))); // (serde sorts the keys)
const rl = v.meta.library;
check(rl.relay === D.expect.relay && R.relayOfRecord(rl) === D.expect.relay, "library record: `relay` is the desktop's, and the web follows it", rl.relay);
check(oldKeyed(R.relayOldList(rl.relay_old)) === oldKeyed(D.expect.relay_old) && rl._h.relay === rl._h.relay_old, "library record: `relay_old` [{url, until}] read, written with the stamp of `relay`", rl);
check(v.meta[D.device].relay === D.expect.relay && !R.relayStale(rl.relay, v.meta[D.device].relay), "device record: the desktop's `relay` (the web counts it as on the library's relay)");
check(R.relayStale(rl.relay, "wss://old.example.com") && !R.relaySame("wss://a.example", "wss://b.example") && R.relaySame(" WSS://Relay.Example.com/ ", "wss://relay.example.com"), "relay spelling: same relay after trimming, lower-casing and the trailing slash; another address is stale");
check(R.relayUsable("wss://relay.example.com") && R.relayUsable("ws://127.0.0.1:8851") && !R.relayUsable("ws://relay.example.com") && !R.relayUsable("https://relay.example.com") && R.relayOfRecord({ relay: "ws://10.0.0.5:1" }) === "", "an address this page can open: wss://, or ws:// on this machine only");
check(JSON.stringify(R.relayOldList([{ url: "a", until: 1 }, { url: "", until: 2 }, { until: 3 }, "x", { url: "b", until: "9" }, { url: "c", until: 4 }, { url: "d", until: 5 }, { url: "e", until: 6 }, { url: "f", until: 7 }])) === JSON.stringify([{ url: "a", until: 1 }, { url: "c", until: 4 }, { url: "d", until: 5 }, { url: "e", until: 6 }]), "relay_old: entries without a url or a numeric `until` are skipped, at most 4");
const vault = v.vaults[D.kid];
check(vault && vault.folder === "folderF" && vault.iter === 600000, "vault record (folder password parameters)", vault);
check((await HCrypto.openLock(D.kid, vault, "nope")) === null, "wrong folder password rejected by the lock check");
const fkey = await HCrypto.openLock(D.kid, vault, D.folder_password);
check(!!fkey, "folder password opens the desktop's lock check");
S.vaults.set(D.kid, fkey);
v = await S.view();
const x = v.items.find((i) => i.id === "x"), y = v.items.find((i) => i.id === "y"), z = v.items.find((i) => i.id === "z");
check(x && x.name === "secret" && x.vault === "folderF" && JSON.stringify(x.tags) === '["숨김"]', "item sealed with the folder key opens", x);
check(y && y.star === 4 && y.file.has_thumb && JSON.stringify(y.folders) === '["folderO"]', "plain item", y);
// the palette and its shares: read here, and serialized by core.wasm byte for byte as the desktop did
check(y && JSON.stringify(y.file.palette_w) === "[70,30]" && JSON.stringify(y.file.palette) === "[[200,10,10],[10,10,200]]", "the desktop's palette shares", y && y.file);
check(D.expect.y_plain.includes('"palette":[[200,10,10],[10,10,200]],"palette_w":[70,30],"added":') && JSON.stringify(JSON.parse(D.expect.y_plain).palette_w) === "[70,30]", "…in the record right after the palette", D.expect.y_plain);
check(x && !("palette_w" in x.file), "a record without shares has no field (as before)", x && x.file);
check(z && z.url === "https://example.com/a.jpg" && !z.file.fk, "address-only item", z);
// a paper the desktop wrote: `cite` with author literal, blank fields left out and a long abstract cut to 3,000
const ct = v.items.find((i) => i.id === "ct");
check(ct && JSON.stringify(canonC(ct.cite)) === JSON.stringify(canonC(D.expect.ct_cite)), "the desktop's paper: cite (authors, identifiers, abstract cut to 3,000)", ct && ct.cite);
check(ct && ct.cite.author.length === 2 && ct.cite.author[0].family === "Vaswani" && ct.cite.author[1].literal === "OpenAI" && !("family" in ct.cite.author[1]) && ct.cite.abstract.length === 3000 && !("issue" in ct.cite) && !("volume" in ct.cite) && !("pmcid" in ct.cite), "…literal author and blank fields", ct && ct.cite);
// a link item the desktop wrote: `link`, a preview under its own key, no original
const linkHash = (canonical) => HCore.call("merge.content_hash", { b64: HCrypto.b64e(te.encode(`gleanash:link:${canonical}`)) });
const lnk = v.items.find((i) => i.id === "lnk");
check(lnk && lnk.file.link === true && lnk.file.ext === "url" && lnk.url === "https://youtu.be/dQw4w9WgXcQ" && lnk.name === "a video page" && lnk.file.title === "a video page" && lnk.file.width === 1280 && lnk.file.has_thumb && lnk.file.fk && !lnk.file.size && lnk.file.ch === linkHash("youtube:dQw4w9WgXcQ"), "the desktop's link record: `link`, `ch` of the canonical address, no size", lnk);
check(lnk && (await HCrypto.openFile(lnk.file.fk, "lnk", "thumb", HCrypto.b64d(D.blobs["lnk/thumb"]))) !== null, "…its preview opens");
// equal content: the desktop's two records with one hash are one entry here too
const dupBytes = HCrypto.b64d(D.expect.dup_bytes);
const subtleHash = HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", dupBytes)));
check(subtleHash === D.expect.dup_hash && HCore.call("merge.content_hash", { b64: D.expect.dup_bytes }) === D.expect.dup_hash, "content hash: crypto.subtle = core.wasm = desktop (sha2)", { subtleHash, want: D.expect.dup_hash });
// a clip the desktop wrote: read here with `clip`, no original of its own, the hash the desktop computed
const clp = v.items.find((i) => i.id === "clp");
check(clp && clp.file.clip && clp.file.clip.src === "vid" && clp.file.clip.a === 12000 && clp.file.clip.b === 18400 && clp.file.clip.sch === D.expect.vid_ch && clp.file.ch === D.expect.clip_ch && !clp.file.size, "the desktop's clip record: `clip`, `ch`, no size", clp);
check(JSON.stringify(clp.tags) === '["pose"]' && JSON.stringify(clp.folders) === '["folderO"]', "…its tags and folders", clp);
const clipHash = (sch, a, b) => HCore.call("merge.content_hash", { b64: HCrypto.b64e(te.encode(`gleanash:clip:${sch}:${a}:${b}`)) });
check(clipHash(D.expect.vid_ch, 12000, 18400) === D.expect.clip_ch, "clip hash = base64 SHA-256 of \"gleanash:clip:\" ‖ sch ‖ \":\" ‖ a ‖ \":\" ‖ b (desktop = core.wasm)");
// an audio file and its clip: the clip has no preview, the hash is the same function of the original's
const aclp = v.items.find((i) => i.id === "aclp");
check(aclp && aclp.file.mime === "audio/mpeg" && aclp.file.clip && aclp.file.clip.src === "aud" && aclp.file.clip.a === 5000 && aclp.file.clip.b === 9300 && aclp.file.clip.sch === D.expect.aud_ch && aclp.file.ch === D.expect.aclip_ch && !aclp.file.size && !aclp.file.has_thumb && aclp.file.fk, "the desktop's audio clip: `clip`, `ch`, no size, no preview", aclp);
check(clipHash(D.expect.aud_ch, 5000, 9300) === D.expect.aclip_ch, "audio clip hash = the desktop's");
// a mood board the desktop wrote: the list's summary and board_get give what the desktop reads
HCore.call("merge.changes", { h, keys: S.keys() });
const brd = v.items.find((i) => i.id === "brd");
const canonB = (o) => JSON.stringify(o, (_, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, x[k]])) : x));
check(brd && brd.file.board && brd.file.board.v === 1 && brd.file.mime === "application/x-gleanash-board" && canonB(brd.board) === canonB(D.expect.board.board), "the desktop's mood board in the list: `board` summary (n, bbox, rev)", brd);
const bg = HCore.call("merge.board_get", { h, keys: S.keys(), id: "brd" });
check(canonB(bg) === canonB(D.expect.board) && bg.board.n === 2 && bg.elements.txt1.text === "손 모양" && Object.values(bg.refs)[0] === "y", "board_get on the desktop's board: the same elements and references", bg);
check(JSON.stringify(bg.elements[Object.keys(bg.refs)[0]].crop) === "[2500,1000,5000,6667]", "board_get: the desktop's cropped picture keeps its `crop`", bg.elements);
// An element field this version does not know (a newer app's): read, and kept when the web writes the board again.
{
  const future = canonB({ a: -0.5, b: [1, "둘"] });
  check(canonB(bg.elements.txt1.future) === future, "board_get: an unknown element field as the desktop wrote it", bg.elements.txt1);
  const pid = Object.keys(bg.refs)[0], t1 = bg.elements.txt1;
  const boardEdit = (put) => S.write(() => (HCore.call("merge.changes", { h, keys: S.keys() }), HCore.call("merge.board_edit", { h, clock: S.clock, now: Date.now(), keys: S.keys(), id: "brd", put })));
  const ed = await boardEdit({ [pid]: { ...bg.elements[pid], x: (bg.elements[pid].x || 0) + 10 } });
  const ed2 = await boardEdit({ txt1: { ...t1, x: t1.x + 1, future: "from the input" } });
  await S.open();
  HCore.call("merge.changes", { h, keys: S.keys() });
  const after = HCore.call("merge.board_get", { h, keys: S.keys(), id: "brd" });
  check(ed && ed2 && after.elements[pid].x === (bg.elements[pid].x || 0) + 10 && after.elements.txt1.x === t1.x + 1 && canonB(after.elements.txt1.future) === future, "…after the web moved another element and that one (the input's value is not taken)", after.elements);
}
const dupE = v.items.filter((i) => i.file.ch === D.expect.dup_hash);
check(dupE.length === 1 && JSON.stringify(dupE[0].members) === '["d1","d2"]' && JSON.stringify(dupE[0].tags) === JSON.stringify(D.expect.dup_tags) && dupE[0].name === D.expect.dup_name, "the desktop's duplicates merge identically here (one entry, both tags, later name)", dupE);
const orig = await HCrypto.openFile(y.file.fk, "y", "original", HCrypto.b64d(D.blobs["y/original"]));
const thumb = await HCrypto.openFile(y.file.fk, "y", "thumb", HCrypto.b64d(D.blobs["y/thumb"]));
check(orig && HCrypto.b64e(orig) === D.expect.y_original, "original opens, same bytes");
check(thumb && HCrypto.b64e(thumb) === D.expect.y_thumb, "preview opens, same bytes");
check((await HCrypto.openFile(y.file.fk, "z", "original", HCrypto.b64d(D.blobs["y/original"]))) === null, "a file moved to another item id does not open");
// and the web can keep editing it (sealed with the folder key, merged by the core)
const r = await S.write(() => HCore.call("merge.edit_items", { h, clock: S.clock, now: Date.now(), keys: S.keys(), ids: ["x"], patch: { name: "secret (web)" } }));
check(r && r.dots.length === 1, "web edit of the desktop's locked item commits");
v = await S.view();
check(v.items.find((i) => i.id === "x").name === "secret (web)", "…and reads back");

console.log("web → desktop");
const PW = "web library password", FPW = "web folder pw";
const wraw = HCrypto.random(32);
const wbk = HCrypto.random(32);
const bundle = await HCrypto.withBk(await HCrypto.newBundle(PW, wraw), PW, wraw, wbk);
const wdk = await HCrypto.aesKey(wraw);
wraw.fill(0);
const dev = HCrypto.newId();
const W = new MiniSession(HCore.call("replica.new", { lib: HCrypto.newId(), device: dev }).h, wdk, dev);
const wh = W.h, now = Date.now();
await W.meta("library", "n", { name: "웹 라이브러리", keys: bundle });
await W.write(() => HCore.call("merge.edit_meta", { h: wh, clock: W.clock, now, id: dev, kind: "d", device: { name: "Edge · Windows", kind: "web", role: "cache", created: now } }));
// The device record's `relay` as js/1b-session.js `relayNoteDevice` writes it (a field set on the device record), and kept by a rename.
await W.write(() => HCore.call("merge.edit_meta", { h: wh, clock: W.clock, now: now + 1, id: dev, kind: "d", set: { relay: R.relayNorm("WSS://Relay.Example.com/") } }));
// …and `temp` as `setDeviceTemp` writes it (a temporary device), kept by the rename too.
await W.write(() => HCore.call("merge.edit_meta", { h: wh, clock: W.clock, now: now + 1, id: dev, kind: "d", set: { temp: now } }));
await W.write(() => HCore.call("merge.edit_meta", { h: wh, clock: W.clock, now: now + 2, id: dev, kind: "d", device: { name: "Edge · Windows (renamed)", kind: "web", role: "cache", created: now } }));
await W.write(() => HCore.call("merge.edit_folders", { h: wh, clock: W.clock, now, actions: [{ a: "create", id: "L", name: "Locked" }, { a: "create", id: "O", name: "Open" }] }));
// items: a (into L, which is then locked), b with files, c address-only
const fk = HCrypto.newFileKey();
const bOrig = te.encode("original of b — 원본"), bThumb = te.encode("thumb of b");
const blobs = { "b/original": HCrypto.b64e(await HCrypto.sealFile(fk, "b", "original", bOrig)), "b/thumb": HCrypto.b64e(await HCrypto.sealFile(fk, "b", "thumb", bThumb)) };
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "a", name: "in locked", file: { ext: "jpg", added: now }, folders: ["L"], tags: ["비밀"] }));
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "b", name: "with files", file: { ext: "png", mime: "image/png", size: bOrig.length, palette: [[9, 8, 7], [1, 2, 3]], palette_w: [64, 36], added: now, fk, has_thumb: true }, folders: ["O"], tags: ["a", "b"] }));
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "c", name: "a.jpg", file: { added: now }, url: "https://example.com/a.jpg" }));
// A record with `cite`, written raw (no edit command sets it): author literal, blank
// fields and an abstract over 3,000 characters.
const webLongAbstract = "paper abstract ".repeat(300);
const webCiteStamp = HCore.call("clock.tick", { h: W.clock, now });
const webCiteRaw = {
  type: "paper-conference", title: "A web paper",
  author: [{ family: "Lee", given: "Jia" }, { literal: "OpenAI", family: "", given: "" }],
  more: 0, issued: "2024-05-01", container: "WebConf", issue: "", volume: "", page: "",
  doi: "10.1234/web.paper", arxiv: "2405.00001v2", pmcid: "", abstract: webLongAbstract,
  pdf: "https://example.com/paper.pdf", src: "page",
};
const webCiteShown = {
  type: "paper-conference", title: "A web paper",
  author: [{ family: "Lee", given: "Jia" }, { literal: "OpenAI" }],
  issued: "2024-05-01", container: "WebConf",
  doi: "10.1234/web.paper", arxiv: "2405.00001v2",
  abstract: webLongAbstract.trim().slice(0, 3000).trimEnd(),
  pdf: "https://example.com/paper.pdf", src: "page",
};
await W.write(() => ({ id: "wct", kind: "i", doc: JSON.stringify({
  name: "web paper", file: { added: now }, cite: webCiteRaw,
  _h: { name: webCiteStamp, file: webCiteStamp, cite: webCiteStamp },
}) }));
// An item added with the date taken from its file, as `addLocalFile` puts it in the file group.
const wtkFile = { ext: "jpg", size: 10, added: now, fk: HCrypto.newFileKey(), taken: tk.taken };
if (tk.taken_off != null) wtkFile.taken_off = tk.taken_off;
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "wtk", name: "web taken", file: wtkFile }));
await W.write(() => HCore.call("merge.edit_items", { h: wh, clock: W.clock, now: now + 1, ids: ["b"], patch: { star: 3 } }));
// two records with equal content, hashed with crypto.subtle
const eBytes = te.encode("same picture from the web — 같은 사진");
const ech = HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", eBytes)));
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "e1", name: "web dup", file: { ext: "jpg", added: now, fk: HCrypto.newFileKey(), ch: ech }, tags: ["w1"] }));
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "e2", name: "web dup", file: { ext: "jpg", added: now, fk: HCrypto.newFileKey(), ch: ech }, tags: ["w2"] }));
// a video, and a clip of it made with merge.add_clip (the page's flow: view current, preview sealed under the clip's own key, one write)
const vBytes = te.encode("a video from the web — 동영상");
const vch = HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", vBytes)));
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "vw", name: "web video", file: { ext: "mp4", mime: "video/mp4", size: vBytes.length, width: 640, height: 360, added: now, fk: HCrypto.newFileKey(), has_thumb: true, ch: vch }, folders: ["O"], tags: ["video"] }));
// an audio file, and a clip of it with no preview (nothing to take a frame from)
const aBytes = te.encode("an mp3 from the web");
const ach = HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", aBytes)));
await W.write(() => HCore.call("merge.new_item", { h: wh, clock: W.clock, now, id: "wa", name: "web song", file: { ext: "mp3", mime: "audio/mpeg", size: aBytes.length, added: now, fk: HCrypto.newFileKey(), ch: ach } }));
await W.open();
HCore.call("merge.changes", { h: wh, keys: W.keys() });
const acr = await W.write(() => HCore.call("merge.add_clip", { h: wh, clock: W.clock, now: now + 1, keys: W.keys(), id: "ka", fk: HCrypto.newFileKey(), src: "wa", a: 5000, b: 9300 }));
check(acr && acr.dots.length === 1, "web: add_clip of an audio file commits one record, with no preview");
await W.open();
HCore.call("merge.changes", { h: wh, keys: W.keys() });
const cfk = HCrypto.newFileKey(), cid = "kw";
blobs["kw/thumb"] = HCrypto.b64e(await HCrypto.sealFile(cfk, cid, "thumb", te.encode("frame of the clip")));
const cr = await W.write(() => HCore.call("merge.add_clip", { h: wh, clock: W.clock, now: now + 1, keys: W.keys(), id: cid, fk: cfk, src: "vw", a: 12000, b: 18400, preview: { width: 160, height: 90, palette: [[1, 2, 3]], palette_w: [100] } }));
check(cr && cr.dots.length === 1, "web: add_clip commits one record");
await W.open();
HCore.call("merge.changes", { h: wh, keys: W.keys() });
const again = HCore.call("merge.add_clip", { h: wh, clock: W.clock, now: now + 2, keys: W.keys(), id: "kw2", fk: HCrypto.newFileKey(), src: "vw", a: 12000, b: 18400 });
check(again.existed === true && again.id === cid && again.ops.length === 0, "web: the same span again makes no record", again);
// a mood board of b and the video, made and edited with merge.board_new / board_edit
await W.open();
HCore.call("merge.changes", { h: wh, keys: W.keys() });
const br = await W.write(() => HCore.call("merge.board_new", { h: wh, clock: W.clock, now: now + 1, id: "wbrd", fk: HCrypto.newFileKey(), name: "web board", items: ["b", "vw"] }));
check(br && br.dots.length === 1, "web: board_new commits one record");
await W.open();
HCore.call("merge.changes", { h: wh, keys: W.keys() });
const be = await W.write(() => HCore.call("merge.board_edit", { h: wh, clock: W.clock, now: now + 2, keys: W.keys(), id: "wbrd", put: { wt1: { t: "txt", text: "웹에서 — note", x: 5, y: -7, w: 3000, size: 320, color: 1, z: "a5" } } }));
check(be && be.dots.length === 1, "web: board_edit commits one record");
await W.open();
HCore.call("merge.changes", { h: wh, keys: W.keys() });
const webBefore = HCore.call("merge.board_get", { h: wh, keys: W.keys(), id: "wbrd" });
// A cropped picture element: the desktop reads the same `crop` back.
const wPicId = Object.keys(webBefore.refs)[0], wPic = webBefore.elements[wPicId];
const bc = await W.write(() => HCore.call("merge.board_edit", { h: wh, clock: W.clock, now: now + 3, keys: W.keys(), id: "wbrd", put: { [wPicId]: { ...wPic, crop: [0, 0, 3000, 1001] } } }));
check(bc && bc.dots.length === 1, "web: board_edit commits a crop");
await W.open();
HCore.call("merge.changes", { h: wh, keys: W.keys() });
const webBoard = HCore.call("merge.board_get", { h: wh, keys: W.keys(), id: "wbrd" });
check(JSON.stringify(webBoard.elements[wPicId].crop) === "[0,0,3000,1001]", "web: the cropped picture keeps its `crop`", webBoard.elements);
// a link item written with merge.set_link (the preview sealed under its own key first)
const lfk = HCrypto.newFileKey(), lurl = "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=9";
blobs["lw/thumb"] = HCrypto.b64e(await HCrypto.sealFile(lfk, "lw", "thumb", te.encode("thumbnail of a page")));
const setLink = (id, fk) => HCore.call("merge.set_link", { h: wh, clock: W.clock, now: now + 2, keys: W.keys(), id, fk, url: lurl, title: "web link", preview: { width: 480, height: 270, palette: [[7, 8, 9]] } });
await W.open();
const lw = await W.write(() => setLink("lw", lfk));
check(lw && lw.dots.length === 1, "web: set_link commits one record");
await W.open();
check(setLink("b", HCrypto.newFileKey()).ops.length === 0, "web: set_link writes nothing over a record with a file");
const kid = HCrypto.newId();
const { lock, key } = await HCrypto.newLock(kid, FPW);
const lr = await W.write(() => HCore.call("merge.edit_folders", { h: wh, clock: W.clock, now: now + 2, actions: [{ a: "lock", id: "L", kid, vault: { folder: "L", ...lock, created: now } }] }), new Map([[kid, key]]));
check(lr && lr.dots.length === 3, "lock: vault record + folder + re-sealed item in one commit", lr);
W.vaults.set(kid, key);
const wv = await W.view();
const wk = wv.items.find((i) => i.id === cid);
check(wk && wk.name === "web video 0:12–0:18" && wk.file.ch === clipHash(vch, 12000, 18400) && JSON.stringify(wk.file.clip) === JSON.stringify({ a: 12000, b: 18400, sch: vch, src: "vw" }) && wk.file.fk === cfk && wk.file.has_thumb && !wk.file.size, "web library: the clip (name, hash, span, own preview key)", wk);
check(JSON.stringify(wk.tags) === '["video"]' && JSON.stringify(wk.folders) === '["O"]' && wk.file.width === 640, "…tags and folders copied once from the video, its size", wk);
const wka = wv.items.find((i) => i.id === "ka");
check(wka && wka.name === "web song 0:05–0:09" && wka.file.mime === "audio/mpeg" && wka.file.ch === clipHash(ach, 5000, 9300) && JSON.stringify(wka.file.clip) === JSON.stringify({ a: 5000, b: 9300, sch: ach, src: "wa" }) && !wka.file.has_thumb && !wka.file.size, "web library: the audio clip (name, hash, span, no preview)", wka);
const wl = wv.items.find((i) => i.id === "lw");
check(wl && wl.name === "web link" && wl.file.title === "web link" && wl.url === lurl && wl.file.link && wl.file.ext === "url" && wl.file.fk === lfk && wl.file.has_thumb && !wl.file.size && wl.file.ch === linkHash("youtube:dQw4w9WgXcQ"), "web library: the link item (title, address, hash of the canonical address, own preview key)", wl);
const wct = wv.items.find((i) => i.id === "wct");
check(wct && JSON.stringify(canonC(wct.cite)) === JSON.stringify(canonC(webCiteShown)), "web library: the paper's cite (author literal, blank fields left out, long abstract cut to 3,000)", wct && wct.cite);
const wt = wv.items.find((i) => i.id === "wtk");
check(wt && wt.file.taken === tk.taken && (wt.file.taken_off ?? null) === (tk.taken_off ?? null), "web library: the item added with a taken date shows it", wt && wt.file);
check(wv.items.length === 12 && wv.items.find((i) => i.id === "a").vault === "L" && JSON.stringify(wv.items.find((i) => i.id === "e1").members) === '["e1","e2"]', "web library as the web sees it (e1 and e2 one entry)");
fs.writeFileSync(path.join(DIR, "web.json"), JSON.stringify({
  password: PW, folder_passwords: { [kid]: FPW }, bundle, bk: HCrypto.b64e(wbk), snapshot: JSON.parse(HCore.callText("replica.snapshot", JSON.stringify({ h: wh }))), blobs,
  expect: {
    name: "웹 라이브러리", device: dev, device_relay: "wss://relay.example.com", device_temp: now, hidden_without_folder_pw: ["a"],
    items: {
      a: { name: "in locked", tags: ["비밀"], vault: "L" },
      b: { name: "with files", tags: ["a", "b"], star: 3, original: HCrypto.b64e(bOrig), palette_w: [64, 36] },
      c: { name: "a.jpg", url: "https://example.com/a.jpg" },
      wtk: { name: "web taken", taken: tk.taken, taken_off: tk.taken_off ?? null },
      lw: { name: "web link", url: lurl, link: linkHash("youtube:dQw4w9WgXcQ"), title: "web link" },
      kw: { name: "web video 0:12–0:18", tags: ["video"], clip: { src: "vw", sch: vch, a: 12000, b: 18400 }, palette_w: [100] },
      ka: { name: "web song 0:05–0:09", clip: { src: "wa", sch: ach, a: 5000, b: 9300 }, preview: false },
      wct: { name: "web paper", cite: webCiteShown },
    },
    boards: { wbrd: webBoard },
    dups: [{ members: ["e1", "e2"], tags: ["w1", "w2"], bytes: HCrypto.b64e(eBytes), ch: ech }],
  },
  vectors: {
    key: V.key,
    record: await s("gleanash:device:dev1", '{"name":"web"}'),
    thumb: HCrypto.b64e(await HCrypto.sealFileLegacy(V.key, "w1", "thumb", te.encode("thumb"), nonce)),
  },
}));
const out = cargo("web_reads", { PARITY_REQUIRE: "web.json" });
check(out !== null && /web\.json: 13 items opened with the desktop's code/.test(out), "desktop code opens the web's library: bundle, records, vault/lock check, folder-key item, files, taken date", out && out.trim().split("\n").slice(-3));

// ---------------------------------------------------------------- §13: identities and key epochs (format v4)
console.log("§13 vectors (ident/tests/vectors.json)");
globalThis.HCore = HCore;
const C = HCore.call;
const IV = JSON.parse(fs.readFileSync(path.join(ROOT, "ident", "tests", "vectors.json"), "utf8"));
const MLIB = IV.lib, doc = IV.rekey.doc;
check(C("member.id", { sign: IV.a.sign }) === IV.a.member && C("member.id", { sign: IV.b.sign }) === IV.b.member, "member id = SHA-384(label ‖ signing key)[..32] (core.wasm)");
check(C("member.bound_lib", { sign: IV.a.sign }) === MLIB && C("member.is_current_lib", { lib: MLIB }), "bound library id (s…)");
const bCard = doc.members.find((c) => c[c.length - 1].sign === IV.b.sign).slice(-1)[0];
check(C("member.cert_input", { lib: MLIB, sign: bCard.sign, rk: bCard.rk, by: bCard.cert.by, epoch: bCard.cert.epoch, at: bCard.cert.at }) === IV.cert_b.input, "certificate signing text");
check(await HCrypto.verifyText(IV.a.sign, IV.cert_b.input, IV.cert_b.sig) && !(await HCrypto.verifyText(IV.a.sign, IV.cert_b.input + " ", IV.cert_b.sig)), "the browser verifies the desktop's ML-DSA-87 certificate signature");
const si = C("rekey.signing_input", { doc });
check(si.input === IV.rekey.signing_input && si.id === IV.rekey.id, "rekey signing text and id (core.wasm = native core)");
const canon = (v) => (Array.isArray(v) ? v.map(canon) : v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, canon(v[k])])) : v);
check(JSON.stringify(canon(C("docs.pack", { rekeys: [doc], admits: [] }))) === JSON.stringify(canon(IV.docset)), "the packed document set (cards once) = the desktop's");
const passed = await HCrypto.verifyChecks(C("rekey.checks", { docs: [doc], admits: [] }));
const tree = C("rekey.tree", { lib: MLIB, docs: [doc], admits: [], ok: passed });
check(Object.keys(tree.rejected).length === 0 && tree.main_line.length === 2, "the desktop's rekey validates with the browser's signatures", tree.rejected);
const B = await HCrypto.importIdentity(IV.b.sk);
check(B.signPub === IV.b.sign && B.rkPub === IV.b.rk, "identity B from its private bytes: the desktop's public keys");
const dkRaw = await HCrypto.unwrapFrom(B, doc.wraps[IV.b.member], IV.rekey.wrap_aad_b);
check(dkRaw && HCrypto.b64e(dkRaw) === IV.dk, "B unwraps the desktop's wrap (HPKE base mode, ML-KEM-1024)");
const rnd = IV.rekey.wrap_rand[IV.b.member];
check(await HCrypto.wrapTo(IV.b.rk, IV.rekey.wrap_aad_b, dkRaw, { m: HCrypto._pq.hexBytes(rnd.m) }) === doc.wraps[IV.b.member], "the same wrap, byte for byte, from the same m");
check((await HCrypto.unwrapFrom(B, doc.wraps[IV.a.member], IV.rekey.wrap_aad_b)) === null, "B cannot open A's wrap");
const choice = C("rekey.choose", { lib: MLIB, docs: [doc], admits: [], ok: passed, me: IV.b.member, chain: [] });
check(choice.path.length === 2 && choice.stop === "current", "B follows the rekey", choice);
const prevKey = await HCrypto.aesKey(HCrypto.b64d(IV.link.prev));
check(HCrypto.b64e(await HCrypto.seal(prevKey, IV.link.aad, dkRaw, HCrypto.b64d(IV.link.nonce))) === IV.link.sealed && HCrypto.b64e(await HCrypto.open(prevKey, IV.link.aad, HCrypto.b64d(IV.link.sealed))) === IV.dk, "forward link: seal(DK_prev, link aad, DK)");
check(C("keychain.aads", { lib: MLIB, to: { n: 1, id: IV.rekey.id } }).link === IV.link.aad && C("keychain.aads", { lib: MLIB, base: { n: 1, id: IV.rekey.id } }).ring === IV.ring_aad1, "link and ring AADs");
const ring1 = await HCrypto.openRingRaw(IV.password, IV.bundle1, IV.ring_aad1);
check(ring1 && HCrypto.b64e(ring1) === HCrypto.b64e(new Uint8Array([...HCrypto.b64d(IV.link.prev), ...dkRaw])), "the desktop's key ring bundle opens with the password");
const nb = await HCrypto.newRingBundle(IV.password, IV.ring_aad1, ring1, 1000, new Uint8Array(16).fill(9), new Uint8Array(12).fill(4));
check(nb.wrapped_dk === IV.bundle1.wrapped_dk && nb.salt === IV.bundle1.salt, "the same ring bundle from the same salt and nonce");
const r0 = await HCrypto.openRingRaw(IV.password, IV.bundle0, "gleanash:dk");
check(r0 && HCrypto.b64e(r0) === IV.link.prev && (await HCrypto.openBundleRaw(IV.password, IV.bundle0)) !== null, "base-0 bundle = today's bundle");
const plan = C("keychain.plan", { lib: MLIB, bundle: IV.bundle0, path: [{ n: 0 }, { n: 1, id: IV.rekey.id }], links: { [IV.rekey.id]: IV.link.sealed } });
check(plan.ring_aad === "gleanash:dk" && plan.links.length === 1 && plan.links[0].aad === IV.link.aad, "unlock plan: bundle, then the forward link", plan);

// The fresh-key round trips use a legacy library id (any self-signed card is a root there), as wasm/tests/parity.rs does.
const LEG = "legacylib0001";
console.log("§13 desktop → web (fresh keys)");
fs.rmSync(path.join(DIR, "member_desktop.json"), { force: true });
check(cargo("member_parity::member_desktop_writes") !== null, "desktop issued a rekey (gleanash-ident)");
const MD = JSON.parse(fs.readFileSync(path.join(DIR, "member_desktop.json"), "utf8"));
const ok2 = await HCrypto.verifyChecks(C("rekey.checks", { docs: [MD.doc], admits: [] }));
check(Object.keys(C("rekey.tree", { lib: LEG, docs: [MD.doc], admits: [], ok: ok2 }).rejected).length === 0, "its hedged ML-DSA-87 signatures verify in the browser");
const aadB = C("rekey.wrap_aad", { doc: MD.doc, member: IV.b.member });
const dk2 = await HCrypto.unwrapFrom(B, MD.doc.wraps[IV.b.member], aadB);
check(dk2 && HCrypto.b64e(dk2) === MD.dk, "B unwraps the desktop's key");

console.log("§13 web → desktop");
const A2 = await HCrypto.newIdentity();
const a2 = C("member.id", { sign: A2.signPub });
const g = { n: 0 };
const rootIn = C("member.cert_input", { lib: LEG, sign: A2.signPub, rk: A2.rkPub, by: a2, epoch: g, at: 5 });
const root = { sign: A2.signPub, rk: A2.rkPub, cert: { by: a2, epoch: g, at: 5, sig: await HCrypto.signText(A2, rootIn) } };
const bIn = C("member.cert_input", { lib: LEG, sign: IV.b.sign, rk: IV.b.rk, by: a2, epoch: g, at: 6 });
const bWeb = { sign: IV.b.sign, rk: IV.b.rk, cert: { by: a2, epoch: g, at: 6, sig: await HCrypto.signText(A2, bIn) } };
const dr = C("rekey.draft", { lib: LEG, from: g, issuer: a2, at: 7, cut: {}, members: { [a2]: [root], [IV.b.member]: [root, bWeb] } });
const mdk = HCrypto.random(32);
for (const w of dr.wraps) dr.doc.wraps[w.member] = await HCrypto.wrapTo(w.rk, w.aad, mdk);
const wsi = C("rekey.signing_input", { doc: dr.doc });
dr.doc.sig = await HCrypto.signText(A2, wsi.input);
const okw = await HCrypto.verifyChecks(C("rekey.checks", { docs: [dr.doc], admits: [] }));
check(Object.keys(C("rekey.tree", { lib: LEG, docs: [dr.doc], admits: [], ok: okw }).rejected).length === 0, "the web's rekey validates here first");
const prev2 = HCrypto.random(32);
const ring2 = new Uint8Array([...HCrypto.random(32), ...prev2]);
const base2 = { n: 1, id: "b".repeat(64) };
const wb2 = { e: 1, eid: base2.id, ...(await HCrypto.newRingBundle("web ring pw", C("keychain.aads", { lib: LEG, base: base2 }).ring, ring2, 1000)) };
const to2 = { n: 2, id: wsi.id };
const link2 = HCrypto.b64e(await HCrypto.seal(await HCrypto.aesKey(prev2), C("keychain.aads", { lib: LEG, to: to2 }).link, mdk));
fs.writeFileSync(path.join(DIR, "member_web.json"), JSON.stringify({ sign: A2.signPub, cert_input: bIn, cert_sig: bWeb.cert.sig, doc: dr.doc, dk: HCrypto.b64e(mdk), bundle: wb2, password: "web ring pw", ring: HCrypto.b64e(ring2), link_to: to2, link: link2 }));
const mout = cargo("member_parity::member_web_reads", { PARITY_REQUIRE: "member_web.json" });
check(mout !== null && /member_web\.json: web signatures, wraps, ring and link verified/.test(mout), "desktop code verifies the web's signatures and opens its wraps, ring bundle and forward link", mout && mout.trim().split("\n").slice(-3));
done();
