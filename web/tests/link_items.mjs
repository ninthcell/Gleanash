// Link items on screen. Who gets "원본 링크에서 보기", who gets
// open / save / export, the card's link and ▶ signs, the address field's name and "a new preview is being fetched".
// Gleanash Go with real records in headless Edge; the desktop's page with a fake `window.__TAURI__`.
//
//   node web/tests/link_items.mjs [browser.exe] [--port N] [--dist <built web dir>] [--shots <dir>]
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const SHOTS = arg("shots", "");
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

const YT = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
const PLAIN = "https://blog.example.com/post/42";
const ONLY = "http://pics.example.com/a";
const PAGE_URL = "https://art.example.com/work/7";
const BAD = "file:///C:/x.exe";
const OTHER = "https://youtu.be/aaaaaaaaaaa";
const X_POST = "https://x.com/SpaceX/status/20";
const PAPER_CITE = {
  type: "paper-conference", title: "Attention Is All You Need",
  author: [
    { family: "Vaswani", given: "Ashish" }, { family: "Shazeer", given: "Noam" },
    { family: "Parmar", given: "Niki" }, { family: "Uszkoreit", given: "Jakob" },
  ],
  more: 2, issued: "2017-06-12", container: "NeurIPS", volume: "30", issue: "2", page: "5998-6008",
  doi: "10.48550/arxiv.1706.03762", arxiv: "1706.03762v7",
  abstract: "The dominant sequence transduction models are based on complex recurrent or convolutional neural networks. " + "A long abstract sentence. ".repeat(20),
  src: "arxiv",
};
/** What the screens should show for each row of §3.6's table. */
const CASES = [
  { name: "pic-src", url: PAGE_URL, link: false, src: true, play: false },
  { name: "pic-none", url: "", link: false, src: false, play: false },
  { name: "link-yt", url: YT, link: true, src: true, play: true, thumb: true },
  { name: "link-plain", url: PLAIN, link: true, src: true, play: false, thumb: true },
  { name: "addr-only", url: ONLY, link: true, src: true, play: false },
  { name: "pic-bad", url: BAD, link: false, src: false, play: false },
];
/** A drawn preview (the same picture on both sides). */
const DRAW = `async (hue, text) => {
  const c = document.createElement("canvas"); c.width = 480; c.height = 270;
  const x = c.getContext("2d"), g = x.createLinearGradient(0, 0, 200, 270);
  g.addColorStop(0, "hsl(" + hue + ",55%,70%)"); g.addColorStop(1, "hsl(" + hue + ",40%,28%)");
  x.fillStyle = g; x.fillRect(0, 0, 480, 270);
  x.fillStyle = "#fff"; x.font = "bold 40px sans-serif"; x.textAlign = "center"; x.fillText(text, 240, 90);
  return new Promise((res) => c.toBlob(res, "image/png"));
}`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-linkitems-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

const shot = async (t, name) => {
  if (!SHOTS) return;
  await wait(500);
  const r = await t.s("Page.captureScreenshot", { format: "png" });
  fs.mkdirSync(SHOTS, { recursive: true });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  console.log("  " + name + ".png");
};

/** The card's signs. */
const cardOf = (t, id) => t.js(`(() => { const c = document.querySelector('.card[data-id=${J(id)}]'); return c && { link: !!c.querySelector(".c-link"), play: !!c.querySelector(".c-play") }; })()`);
/** The info component in `root`. */
const infoOf = (t, root) => t.js(`(() => { const r = document.querySelector(${J(root)}); if (!r) return null;
  const src = [...r.querySelectorAll("#i-src > *")];
  const stale = r.querySelector("#i-stale");
  return { label: r.querySelector('label[for="i-url"]').textContent, value: r.querySelector("#i-url").value,
    src: src.map((e) => ({ tag: e.tagName, text: e.textContent.trim(), href: e.getAttribute("href"), rel: e.getAttribute("rel"), target: e.getAttribute("target"), url: e.dataset.srcUrl || null })),
    links: [...r.querySelectorAll("a[href]")].length,
    open: !!r.querySelector("#i-open"), save: !!r.querySelector("#i-save"), exp: !!r.querySelector("#i-export"), stale: !!stale && !stale.hidden }; })()`);
/** The viewer: the slide on screen and the button at the bottom. */
const viewerOf = (t) => t.js(`(() => { const v = document.querySelector(".viewer"), s = v && v.querySelector("#v-track > :nth-child(2)"); if (!s) return null;
  const links = (r) => [...r.querySelectorAll(".src-link")].map((e) => e.getAttribute("href") || e.dataset.srcUrl);
  return { lk: !!s.querySelector(".lk"), card: !!s.querySelector(".linkcard"), site: (s.querySelector(".lk-site") || {}).textContent || "",
    slide: links(s), bottom: links(v.querySelector("#v-src")), anchors: s.querySelectorAll("a").length + v.querySelectorAll("#v-src a").length }; })()`);

// ------------------------------------------------------------------ Gleanash Go (phone)
async function phone() {
  console.log("Gleanash Go (phone)");
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Page.bringToFront");
  await t.js(`localStorage.setItem("lang", "ko")`).catch(() => {});
  await t.go("/");
  await t.js(`localStorage.setItem("lang", "ko")`);
  await t.go("/");
  await t.js(`createLibrary("link items", "link items password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");
  await t.js(`(async () => {
    const draw = ${DRAW};
    const picture = async (name, hue, url) => {
      await DS.addFile(new File([await draw(hue, name)], name + ".png", { type: "image/png" }), {});
      await DS.reload();
      const it = S.lib.items.find((x) => x.name === name);
      if (url) await DS.edit([it.id], { url });
    };
    const link = async (name, hue, url) => {
      const id = HCrypto.newId(), fk = HCrypto.newFileKey();
      await L.store.blobs.put(id, "thumb", await HCrypto.sealFile(fk, id, "thumb", new Uint8Array(await (await draw(hue, name)).arrayBuffer())));
      await writeOps(() => HCore.call("merge.set_link", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id, fk, url, title: name, preview: { width: 480, height: 270, palette: [] } }), undefined, [id]);
    };
    await picture("pic-src", 30, ${J(PAGE_URL)});
    await picture("pic-none", 80, "");
    await link("link-yt", 0, ${J(YT)});
    await link("link-plain", 200, ${J(PLAIN)});
    await DS.addAddress(${J(ONLY)}, { name: "addr-only" });
    await picture("pic-bad", 280, ${J(BAD)});
    await DS.reload();
    refresh();
  })()`);
  check(await t.until(`S.list.length === ${CASES.length}`, 20000), "the six items", await t.js(`S.list.map((x) => x.name)`));
  const ids = await t.js(`Object.fromEntries(S.list.map((x) => [x.name, x.id]))`);
  check(await t.until(`document.querySelectorAll(".card img").length >= 5 && [...document.querySelectorAll(".card img")].every((i) => i.naturalWidth > 0)`, 20000), "the previews are drawn");
  await shot(t, "phone-grid");

  for (const c of CASES) {
    const id = ids[c.name];
    const mark = await cardOf(t, id);
    check(mark && mark.link === c.link && mark.play === c.play, `${c.name}: card signs`, mark);

    await t.js(`openInfo(itemById(${J(id)}))`);
    check(await t.until(`!!document.querySelector("#info-sheet #i-url")`, 4000), `${c.name}: info sheet`);
    await wait(150);
    const i = await infoOf(t, "#info-sheet");
    check(i.label === (c.link ? "링크 주소" : "출처 주소") && i.value === c.url, `${c.name}: the address field is "${c.link ? "링크 주소" : "출처 주소"}"`, i);
    const want = c.src ? [{ tag: "A", text: "원본 링크에서 보기", href: c.url, rel: "noopener noreferrer", target: "_blank", url: null }] : [];
    check(J(i.src) === J(want) && i.links === want.length, `${c.name}: ${c.src ? "원본 링크에서 보기 in a new tab" : "no button, the address is text only"}`, i);
    check(i.save === !c.link && !i.stale, `${c.name}: ${c.link ? "no save" : "save"}, nothing being fetched`, i);
    if (SHOTS && (c.name === "link-yt" || c.name === "pic-src")) {
      // Opened to full height and scrolled to the buttons at its end.
      await t.js(`(() => { const b = document.querySelector('[aria-label="정보 시트 펼치기"]'); if (b) b.click(); return true; })()`);
      await wait(400);
      await t.js(`(() => { for (const e of [document.querySelector("#info-sheet"), ...document.querySelectorAll("#info-sheet *")]) if (e.scrollHeight > e.clientHeight + 4) e.scrollTop = e.scrollHeight; return true; })()`);
      await shot(t, `phone-info-${c.name}`);
    }
    await t.js(`closeAll()`);
    await t.until(`!document.querySelector("#info-sheet")`, 4000);

    await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(id)}))`);
    check(await t.until(`!!document.querySelector("#v-track > :nth-child(2) > *")`, 4000), `${c.name}: viewer`);
    if (c.thumb) check(await t.until(`(() => { const i = document.querySelector("#v-track > :nth-child(2) .lk img"); return i && i.naturalWidth > 0; })()`, 8000), `${c.name}: the preview is on the slide`);
    const v = await viewerOf(t);
    if (c.link) check(v.lk === !!c.thumb && v.card === !c.thumb && J(v.slide) === J([c.url]) && v.bottom.length === 0, `${c.name}: ${c.thumb ? "preview with the button under it" : "the link card with the button"}`, v);
    else check(!v.lk && !v.card && J(v.bottom) === J(c.src ? [c.url] : []) && v.anchors === (c.src ? 1 : 0), `${c.name}: ${c.src ? "the button at the bottom" : "no button"}`, v);
    if (c.thumb) check(v.site === new URL(c.url).hostname.replace(/^www\./, ""), `${c.name}: the site's name`, v.site);
    if (["link-yt", "pic-src", "addr-only"].includes(c.name)) await shot(t, `phone-viewer-${c.name}`);

    await t.js(`document.querySelector("#v-more").click()`);
    check(await t.until(`!!document.querySelector("#v-share")`, 4000), `${c.name}: the more sheet`);
    check((await t.js(`!!document.querySelector("#v-save")`)) === !c.link, `${c.name}: ${c.link ? "no save" : "save"} in the more sheet`);
    await t.js(`closeAll()`);
    await t.until(`!document.querySelector(".viewer") && !document.querySelector(".sheet")`, 4000);
    await wait(150);
  }

  console.log("the address of a link item changes");
  const yt = ids["link-yt"];
  await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(yt)}))`);
  await t.until(`!!document.querySelector("#v-track .lk")`, 4000);
  await t.js(`document.querySelector(".viewer").openInfo()`);
  await t.until(`!!document.querySelector("#info-sheet #i-url")`, 4000);
  const type = (url) => t.js(`(() => { const e = document.querySelector("#info-sheet #i-url"); e.value = ${J(url)}; e.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await type(OTHER);
  check(await t.until(`!document.querySelector("#info-sheet #i-stale").hidden`, 8000), "another video: a new preview is being fetched");
  let i = await infoOf(t, "#info-sheet");
  check(i.src.length === 1 && i.src[0].href === OTHER, "the button follows the new address", i);
  await shot(t, "phone-info-fetching");
  await type("https://youtu.be/dQw4w9WgXcQ?t=5");
  check(await t.until(`document.querySelector("#info-sheet #i-stale").hidden`, 8000), "the same video written another way: nothing to fetch");
  await type(PLAIN + "/other");
  await t.until(`(document.querySelector("#info-sheet #i-src > *") || {}).href === ${J(PLAIN + "/other")}`, 4000);
  await t.js(`closeTop()`);
  check(await t.until(`(() => { const a = document.querySelector("#v-track > :nth-child(2) .src-link"); return a && a.getAttribute("href") === ${J(PLAIN + "/other")}; })()`, 4000), "the slide shows the address written");
  await t.js(`closeAll()`);
  // The closed sheet stays in the page while it slides away: gone before the next one, which has the same id.
  await t.until(`!document.querySelector(".viewer") && !document.querySelector("#info-sheet")`, 4000);
  check(await t.until(`(() => { const c = document.querySelector('.card[data-id=${J(yt)}]'); return c && c.querySelector(".c-link") && !c.querySelector(".c-play"); })()`, 4000), "the card loses its ▶");

  // A media item's source is free text: the button goes and comes with what is written.
  await t.js(`openInfo(itemById(${J(ids["pic-src"])}))`);
  await t.until(`!!document.querySelector("#info-sheet #i-src > *")`, 4000);
  await type("file:///C:/x.exe");
  await t.until(`!document.querySelector("#info-sheet #i-src > *")`, 4000);
  i = await infoOf(t, "#info-sheet");
  check(i.src.length === 0 && i.links === 0 && i.value === "file:///C:/x.exe", "no web address: no button", i);
  await type(PAGE_URL);
  check(await t.until(`!!document.querySelector("#info-sheet #i-src > a")`, 4000), "a web address again: the button is back");
  await t.js(`closeAll()`);
  await t.until(`!document.querySelector("#info-sheet")`, 4000);

  // As it comes from the desktop: the record under the same id with a new key first, the preview after it.
  console.log("a preview made anew under the same item");
  const img = `document.querySelector('.card[data-id=${J(yt)}] img')`;
  const before = await t.js(`${img}.src`);
  await t.js(`(async () => {
    const id = ${J(yt)}, fk = window.__fk = HCrypto.newFileKey();
    await writeOps(() => HCore.call("merge.set_link", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id, fk, url: ${J(OTHER)}, title: "link-yt", preview: { width: 480, height: 270, palette: [] } }), undefined, [id]);
    await refreshLib();
  })()`);
  check(await t.until(`itemById(${J(yt)}).fk === window.__fk`, 5000), "the record has the new key");
  await wait(600);
  check(await t.js(`${img}.src === ${J(before)} && ${img}.naturalWidth > 0`), "the old picture stays while the new one is not here");
  await t.js(`(async () => {
    const draw = ${DRAW}, id = ${J(yt)};
    await L.store.blobs.put(id, "thumb", await HCrypto.sealFile(window.__fk, id, "thumb", new Uint8Array(await (await draw(120, "new")).arrayBuffer())));
    syncThumbArrived(id);
  })()`);
  check(await t.until(`${img}.src !== ${J(before)} && ${img}.naturalWidth > 0`, 10000), "the new picture shows without a reload");

  // ---- paper information and "PDF 다시 찾기"
  console.log("paper information");
  await t.js(`window.__paperFake = (over = {}) => {
    const base = {
      id: "paper-fake", name: "Attention Is All You Need", ext: "url", mime: "", size: 0, width: 0, height: 0,
      tags: [], folders: [], annotation: "", url: "https://arxiv.org/abs/1706.03762", star: 0, palette: [], palette_w: [],
      added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, fk: "", file: false, clip: null,
      link: true, board: null, vault: null, siblings: 0, pending: false, ch: "", members: [], cite: ${J(PAPER_CITE)},
    };
    return Object.assign({}, base, over);
  };
  window.__paperRows = () => [...document.querySelectorAll("#info-sheet #i-cite .group > .row")].map((r) => [r.children[0].textContent, r.children[1].textContent.trim()]);
  true`);
  await t.js(`openInfo(__paperFake()); true`);
  check(await t.until(`!!document.querySelector("#info-sheet #i-cite")`, 4000), "paper info: the group is drawn when cite is there");
  let pinfo = await t.js(`(() => { const r = document.querySelector("#info-sheet #i-cite");
    const a = r.querySelector("#i-cite-doi a"), x = r.querySelector("#i-cite-arxiv a");
    return { label: (r.querySelector(".i-lbl") || {}).textContent || "", rows: window.__paperRows(),
      doi: a ? a.getAttribute("href") : null, doiRel: a ? a.rel : "", doiTarget: a ? a.target : "",
      arxiv: x ? x.getAttribute("href") : null, arxivRel: x ? x.rel : "", arxivTarget: x ? x.target : "",
      copy: !!r.querySelector("#i-copy-doi") || !!r.querySelector("#i-copy-arxiv") }; })()`);
  check(pinfo && pinfo.label === "논문 정보", "paper info: heading", pinfo);
  check(pinfo && J(pinfo.rows[0]) === J(["저자", "Vaswani, Shazeer, Parmar 외 3명"]), "paper info: authors short (three surnames, the rest counted with more)", pinfo && pinfo.rows[0]);
  check(pinfo && J(pinfo.rows[1]) === J(["연도", "2017"]), "paper info: issued year only", pinfo && pinfo.rows[1]);
  check(pinfo && J(pinfo.rows[2]) === J(["학회·학술지", "NeurIPS 30(2), 5998-6008쪽"]), "paper info: conference/journal, volume(issue) and pages", pinfo && pinfo.rows[2]);
  check(pinfo && pinfo.rows[3] && pinfo.rows[3][0] === "DOI" && pinfo.doi === "https://doi.org/10.48550/arxiv.1706.03762" && pinfo.doiRel === "noopener noreferrer" && pinfo.doiTarget === "_blank", "paper info: DOI link to doi.org in a new tab", pinfo && { row: pinfo.rows[3], doi: pinfo.doi, rel: pinfo.doiRel, target: pinfo.doiTarget });
  check(pinfo && pinfo.rows[4] && pinfo.rows[4][0] === "arXiv" && pinfo.arxiv === "https://arxiv.org/abs/1706.03762v7" && pinfo.arxivRel === "noopener noreferrer" && pinfo.arxivTarget === "_blank", "paper info: arXiv link to the abs page in a new tab", pinfo && { row: pinfo.rows[4], arxiv: pinfo.arxiv, rel: pinfo.arxivRel, target: pinfo.arxivTarget });
  check(pinfo && pinfo.rows[5] && pinfo.rows[5][0] === "초록" && pinfo.rows[5][1].startsWith("The dominant sequence transduction models") && !pinfo.copy, "paper info: abstract row; no copy buttons on Gleanash Go", pinfo && { row: pinfo.rows[5] && pinfo.rows[5][1].slice(0, 40), copy: pinfo.copy });
  check(await t.js(`getComputedStyle(document.querySelector("#i-cite-abstract-v")).webkitLineClamp === "2"`), "paper info: the abstract is clamped to two lines");
  await t.js(`document.querySelector("#i-cite-authors").click(); true`);
  check(await t.js(`document.querySelector("#i-cite-authors").getAttribute("aria-expanded") === "true" && document.querySelector("#i-cite-authors-v").textContent === "Ashish Vaswani, Noam Shazeer, Niki Parmar, Jakob Uszkoreit 외 2명"`), "paper info: tapping the authors expands every given name and keeps the rest count", await t.js(`document.querySelector("#i-cite-authors-v").textContent`));
  await t.js(`document.querySelector("#i-cite-abstract").click(); true`);
  check(await t.js(`document.querySelector("#i-cite-abstract").getAttribute("aria-expanded") === "true" && document.querySelector("#i-cite-abstract-v").classList.contains("open")`), "paper info: tapping the abstract expands it");
  await t.js(`closeAll(); true`);
  await t.until(`!document.querySelector("#info-sheet")`, 4000);

  console.log("paper values as text");
  const WEIRD = {
    ...PAPER_CITE,
    title: '<img src=x onerror="window.__paperXss=1">',
    author: [{ literal: "<script>window.__paperXss=2</script>" }, { family: "B".repeat(400), given: "G".repeat(300) }],
    container: "C".repeat(1200), volume: "V".repeat(400), issue: "I".repeat(400), page: "P".repeat(400),
    doi: '10.1234/abc"><img src=x onerror=window.__paperXss=3>',
    arxiv: '1706.03762"><script>window.__paperXss=4</script>',
    abstract: '<img src=x onerror="window.__paperXss=5"> ' + "long ".repeat(1000),
  };
  await t.js(`window.__paperXss = undefined; openInfo(__paperFake({ cite: ${J(WEIRD)} })); true`);
  check(await t.until(`!!document.querySelector("#info-sheet #i-cite")`, 4000), "weird paper values: the group is drawn");
  pinfo = await t.js(`(() => { const r = document.querySelector("#info-sheet #i-cite"), text = r ? r.textContent : ""; return {
    xss: window.__paperXss === undefined, injected: r ? r.querySelectorAll("img, script").length : -1,
    hasText: text.includes("<img src=x onerror=") && text.includes("long long"), long: text.length > 1500,
  }; })()`);
  check(pinfo && pinfo.xss && pinfo.injected === 0, "weird paper values: markup stays text (no elements, no script)", pinfo);
  check(pinfo && pinfo.hasText && pinfo.long, "weird paper values: the long and script-looking text is shown as written", pinfo);
  await t.js(`closeAll(); true`);
  await t.until(`!document.querySelector("#info-sheet")`, 4000);

  console.log("PDF 다시 찾기: when the button is there");
  const cond = await t.js(`(() => {
    const saved = SYNC.st;
    const look = (it) => { const d = document.createElement("div"); d.innerHTML = infoHtml(it); const b = d.querySelector("#i-refind"), w = d.querySelector(".refind-why"); return {
      group: !!d.querySelector("#i-cite"), btn: !!b, disabled: !!b && b.disabled === true, why: (w && w.textContent || "").trim(), text: (b && b.textContent || "").trim() }; };
    const out = {};
    try {
      SYNC.st = { peers: [] };
      out.noDesktop = look(__paperFake());
      SYNC.st = { peers: [{ kind: "desktop", sync: "in_sync" }] };
      out.desktop = look(__paperFake());
      out.noCite = look(__paperFake({ cite: null }));
      out.photo = look(__paperFake({ cite: null, ext: "png", mime: "image/png", link: false, file: true, url: "https://example.org/p.png" }));
      out.pdf = look(__paperFake({ ext: "pdf", mime: "application/pdf", link: false, file: true }));
      const desc = Object.getOwnPropertyDescriptor(Navigator.prototype, "onLine");
      try { Object.defineProperty(Navigator.prototype, "onLine", { configurable: true, get: () => false }); out.offline = look(__paperFake()); }
      finally { if (desc) Object.defineProperty(Navigator.prototype, "onLine", desc); else delete Navigator.prototype.onLine; }
    } finally { SYNC.st = saved; }
    return out;
  })()`);
  check(cond.noDesktop.group && cond.noDesktop.btn && cond.noDesktop.disabled && cond.noDesktop.text === "PDF 다시 찾기" && cond.noDesktop.why === "연결된 기기 없음", "PDF 다시 찾기: with no connected desktop it is off and says why", cond.noDesktop);
  check(cond.desktop.btn && !cond.desktop.disabled && cond.desktop.why === "", "PDF 다시 찾기: with a connected desktop it is on", cond.desktop);
  check(cond.offline.btn && cond.offline.disabled && cond.offline.why === "오프라인", "PDF 다시 찾기: offline it is off", cond.offline);
  check(!cond.noCite.group && !cond.noCite.btn && !cond.photo.group && !cond.photo.btn, "no cite: no paper group and no PDF 다시 찾기 button (a picture is unchanged)", { noCite: cond.noCite, photo: cond.photo });
  check(cond.pdf.group && !cond.pdf.btn, "a PDF item with cite: the paper group, but no PDF 다시 찾기", cond.pdf);

  console.log("Gleanash Go: PDF 다시 찾기 asks its desktop");
  const refindReq = await t.js(`(async () => {
    const savedEng = SYNC.engine, savedSt = SYNC.st;
    try {
      SYNC.st = { peers: [{ kind: "desktop", sync: "in_sync" }] };
      window.__refindInputs = [];
      SYNC.engine = { input: (m) => window.__refindInputs.push(m) };
      const p = syncRefindPdf("paper-peer", "https://example.org/peer-paper");
      while (!window.__refindInputs.length) await new Promise((r) => setTimeout(r, 10));
      const m = window.__refindInputs[0];
      syncFetchDone(m.req, null);
      const ok = await p;
      return { ok, input: m.in, url: m.url, id: m.id };
    } finally { SYNC.engine = savedEng; SYNC.st = savedSt; }
  })()`);
  check(refindReq && refindReq.ok === true && refindReq.input === "fetch_url" && refindReq.url === "https://example.org/peer-paper" && refindReq.id === "paper-peer", "Gleanash Go: PDF 다시 찾기 asks the connected desktop with fetch_url", refindReq);
  const refindFail = await t.js(`(async () => {
    const savedEng = SYNC.engine, savedSt = SYNC.st;
    try {
      SYNC.st = { peers: [{ kind: "desktop", sync: "in_sync" }] };
      window.__refindInputs = [];
      SYNC.engine = { input: (m) => window.__refindInputs.push(m) };
      const p = syncRefindPdf("paper-peer", "https://example.org/peer-paper");
      const err = p.then(() => "", (e) => e.message);
      while (!window.__refindInputs.length) await new Promise((r) => setTimeout(r, 10));
      syncFetchDone(window.__refindInputs[0].req, "no pdf");
      return await err;
    } finally { SYNC.engine = savedEng; SYNC.st = savedSt; }
  })()`);
  check(refindFail === "PDF를 찾지 못했습니다", "Gleanash Go: a failed lookup says PDF를 찾지 못했습니다", refindFail);
}

// ------------------------------------------------------------------ the desktop's page
const chOf = (canonical) => createHash("sha256").update("gleanash:link:" + canonical).digest("base64");
const DESK_ITEMS = [
  ...CASES.map((c, n) => ({
    id: "demo0" + n, name: c.name, ext: c.link ? "url" : "png", mime: c.link ? "" : "image/png", size: c.link ? 0 : 900000, width: 480, height: 270, url: c.url, has_thumb: c.name !== "addr-only", file: !c.link,
    link: !!c.thumb, pending: c.name === "addr-only", ...(c.thumb ? { ch: chOf(c.name === "link-yt" ? "youtube:dQw4w9WgXcQ" : c.url) } : {}),
  })),
  // The address was changed, the preview is still the old one's.
  { id: "demo06", name: "link-stale", ext: "url", mime: "", size: 0, width: 480, height: 270, url: OTHER, has_thumb: true, file: false, link: true, pending: false, ch: chOf("youtube:dQw4w9WgXcQ") },
  { id: "demo07", name: "link-x", ext: "url", mime: "", size: 0, width: 480, height: 270, url: X_POST, has_thumb: true, file: false, link: true, pending: false, ch: chOf("x:20") },
  // A paper link (no original) and a paper PDF (an original): both carry `cite`.
  { id: "paper1", name: "Attention Is All You Need", ext: "url", mime: "", size: 0, url: "https://arxiv.org/abs/1706.03762", has_thumb: false, file: false, link: true, pending: false, cite: PAPER_CITE },
  { id: "paper2", name: "Attention PDF", ext: "pdf", mime: "application/pdf", size: 12345, url: "https://arxiv.org/pdf/1706.03762", has_thumb: false, file: true, link: false, pending: false, cite: PAPER_CITE },
].map((x) => ({ tags: [], folders: [], annotation: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, members: [], ...x }));

const TRANSPORT = `
(() => {
  const listeners = {};
  const mock = window.__mock = { opened: [], calls: [], refuse: "", refinds: [], refindFail: "" };
  const items = ${J(DESK_ITEMS)};
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, payload) => {
        if (cmd === "shell") { if (payload.op === "window") return { maximized: false, on_top: false, focused: true }; return null; }
        const env = JSON.parse(new TextDecoder().decode(payload));
        mock.calls.push(env.cmd);
        if (env.cmd === "refind_pdf") {
          mock.refinds.push(env.id);
          if (mock.refindFail) return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: false, code: "failed", error: mock.refindFail }));
          return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: { message: "" } }));
        }
        const answer = () => {
          switch (env.cmd) {
            case "status": return { state: "open", name: "내 스크랩북", demo: false };
            case "folders": return [];
            case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [["png", 3], ["url", 4]], folders: {} };
            case "info": return { device: "DESKTOP-8F3K", dir: "C:/Users/me/Pictures/내 스크랩북", hidden: 0, broken: 0, needs_key: [] };
            case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
            case "settings": return { lang: "ko", relay: "wss://relay.example.workers.dev", web_origin: "https://gleanash.example", keep_running: true, dpapi: true, remember_key: true, direct: true, autostart: false, update_auto: true };
            case "space": return { full: null, read_only: false, unsaved: false, text: "" };
            case "devices": return [];
            case "members": return [];
            case "member_state": return { me: "m1" };
            case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
            case "list": return { rev: 1, total: items.length, offset: 0, items };
            case "item": return { ...items.find((x) => x.id === env.id), original_here: true };
            case "recently_deleted": case "missing_originals": return [];
            case "update_status": return { state: "off", current: { version: "0.1.0", seq: 0 }, auto: true };
            case "plain_copies": return { now: 0, idle_ms: 900000, n: 0, pending: 0, foreign: 0, copies: [] };
            case "open_url": mock.opened.push(env.url); return null;
            default: return null;
          }
        };
        if (env.cmd === "open_url" && mock.refuse) return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: false, code: "bad_request", error: mock.refuse }));
        return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
      },
    },
    event: { listen: async (name, fn) => { (listeners[name] = listeners[name] || []).push(fn); return () => {}; } },
  };
})();
try { localStorage.setItem("lang", "ko"); } catch (_) {}
`;

async function desktop() {
  console.log("the desktop's page");
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 800, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.s("Page.bringToFront");
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= ${DESK_ITEMS.length}`, 30000))) throw new Error("the desktop layout did not draw: " + J(t.errors.concat(t.logs).slice(-4)));
  await t.js(`(async () => {
    const draw = ${DRAW};
    const urls = {};
    for (let n = 0; n < ${DESK_ITEMS.length}; n++) urls["demo0" + n] = URL.createObjectURL(await draw(n * 47, ${J(DESK_ITEMS.map((x) => x.name))}[n]));
    DS.thumb = (it) => (it.has_thumb ? urls[it.id] : null);
    DS.original = async (it) => ({ url: urls[it.id], done() {} });
    HMUI.refresh();
    for (const x of S.list) reloadThumb(x.id);
  })()`);
  await wait(600);
  await shot(t, "desk-grid");

  const menu = () => t.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((e) => e.textContent)`);
  const pick = (label) => t.js(`(() => { const b = [...document.querySelectorAll(".d-menu .mi")].find((e) => e.querySelector(".lbl").textContent === ${J(label)}); if (!b) return false; b.click(); return true; })()`);
  const opened = () => t.js(`__mock.opened.splice(0)`);
  const rightClick = (id) => t.js(`(() => { closeMenu(); S.sel = new Set(); const c = document.querySelector('.card[data-id=${J(id)}]'); const r = c.getBoundingClientRect(); c.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 20 })); return true; })()`);

  for (const [n, c] of CASES.entries()) {
    const id = "demo0" + n;
    const mark = await cardOf(t, id);
    check(mark && mark.link === c.link && mark.play === c.play, `${c.name}: card signs`, mark);

    await t.js(`(() => { S.sel = new Set([${J(id)}]); S.focus = ${J(id)}; updateSel(); renderInspector(false); return true; })()`);
    await wait(250);
    const i = await infoOf(t, "#d-insp-panel");
    check(i && i.label === (c.link ? "링크 주소" : "출처 주소"), `${c.name}: inspector, the address field's name`, i);
    const want = c.src ? [{ tag: "BUTTON", text: "원본 링크에서 보기", href: null, rel: null, target: null, url: c.url }] : [];
    check(J(i.src) === J(want) && i.links === 0, `${c.name}: inspector, ${c.src ? "원본 링크에서 보기" : "no button"}`, i);
    check(i.open === !c.link && i.exp === !c.link && !i.stale, `${c.name}: inspector, ${c.link ? "no open, no export" : "open and export"}`, i);
    if (c.name === "link-yt" || c.name === "pic-src") await shot(t, `desk-inspector-${c.name}`);
    if (c.src) {
      await t.js(`document.querySelector("#d-insp-panel .src-link").click()`);
      await wait(100);
      const o = await opened();
      check(J(o) === J([c.url]), `${c.name}: the button asks the shell to open it`, o);
    }

    await rightClick(id);
    const m = await menu();
    check(m.includes("원본 링크에서 보기") === c.src && m.includes("기본 앱으로 열기") === !c.link && m.includes("내보내기…") === !c.link && m.includes("복사"), `${c.name}: right-click menu`, m);
    if (c.name === "link-yt") await shot(t, "desk-menu-link");
    if (c.src) { await pick("원본 링크에서 보기"); await wait(100); const o = await opened(); check(J(o) === J([c.url]), `${c.name}: the menu opens it`, o); }
    await t.js(`closeMenu()`);

    await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(id)}))`);
    await t.until(`!!document.querySelector("#v-track > :nth-child(2) > *")`, 4000);
    await wait(200);
    const v = await viewerOf(t);
    if (c.link) check(v.lk === !!c.thumb && v.card === !c.thumb && J(v.slide) === J([c.url]) && v.bottom.length === 0 && v.anchors === 0, `${c.name}: viewer slide`, v);
    else check(J(v.bottom) === J(c.src ? [c.url] : []) && v.anchors === 0, `${c.name}: viewer, ${c.src ? "the button at the bottom" : "no button"}`, v);
    if (c.name === "link-yt" || c.name === "pic-src") await shot(t, `desk-viewer-${c.name}`);
    await t.js(`document.querySelector("#v-more").click()`);
    await t.until(`!!document.querySelector(".d-menu")`, 4000);
    const vm = await menu();
    check(vm.includes("기본 앱으로 열기") === !c.link && vm.includes("내보내기…") === !c.link, `${c.name}: viewer menu`, vm);
    await t.js(`closeMenu(); closeAll()`);
    await t.until(`!document.querySelector(".viewer")`, 4000);
    await wait(150);
  }

  await t.js(`(() => { S.sel = new Set(["demo06"]); updateSel(); renderInspector(false); return true; })()`);
  check(await t.until(`document.querySelector("#d-insp-panel #i-stale") && !document.querySelector("#d-insp-panel #i-stale").hidden`, 5000), "the hash is another address': a new preview is being fetched");
  await shot(t, "desk-inspector-fetching");

  await t.js(`(() => { S.sel = new Set(["demo02", "demo03"]); updateSel(); renderInspector(false); return true; })()`);
  check(!(await t.js(`!!document.querySelector("#m-export")`)), "two link items: no export");
  await t.js(`openItemMenu(200, 200)`);
  let m = await menu();
  check(!m.includes("내보내기…") && !m.includes("원본 링크에서 보기"), "…nor in their menu (and no single address to open)", m);
  await t.js(`(() => { closeMenu(); S.sel = new Set(["demo00", "demo02"]); updateSel(); renderInspector(false); openItemMenu(200, 200); return true; })()`);
  m = await menu();
  check((await t.js(`!!document.querySelector("#m-export")`)) && m.includes("내보내기…"), "a picture among them: export", m);

  await t.js(`(() => { closeMenu(); __mock.refuse = "웹 주소가 아닙니다"; S.sel = new Set(["demo00"]); updateSel(); renderInspector(false); document.querySelector("#d-insp-panel .src-link").click(); return true; })()`);
  check(await t.until(`(document.querySelector("#toast.show") || {}).textContent === "웹 주소가 아닙니다"`, 4000), "what the shell refuses is said");

  // ---- an X post: no ▶, a click on its preview opens it, a drag does not (the player's address is kept, not loaded)
  console.log("an X post (desktop)");
  await t.js(`window.__src = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, "src"); Object.defineProperty(HTMLIFrameElement.prototype, "src", { configurable: true, get() { return this.dataset.src; }, set(u) { this.dataset.src = u; } }); true`);
  const xs = await cardOf(t, "demo07");
  check(xs && xs.link && !xs.play, "the card: the link sign, no ▶", xs);
  await t.js(`openViewer(S.list.findIndex((x) => x.id === "demo07"))`);
  check(await t.until(`(document.querySelector("#v-track > :nth-child(2) .lk-img") || {}).naturalWidth > 0`, 8000), "the preview");
  await wait(300);
  const at = await t.js(`(() => { const r = document.querySelector("#v-track > :nth-child(2) .lk-img").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  const mouse = (type, x, y, button = "left") => t.s("Input.dispatchMouseEvent", { type, x, y, button, buttons: type === "mouseReleased" ? 0 : button === "left" ? 1 : 2, clickCount: 1 });
  const players = () => t.js(`[...document.querySelectorAll(".viewer iframe")].map((f) => f.dataset.src)`);
  await mouse("mousePressed", at.x, at.y);
  for (const d of [10, 20, 40]) await mouse("mouseMoved", at.x + d, at.y);
  await mouse("mouseReleased", at.x + 40, at.y);
  await wait(200);
  check((await players()).length === 0, "a drag opens nothing", await players());
  await mouse("mousePressed", at.x, at.y, "right");
  await mouse("mouseReleased", at.x, at.y, "right");
  await wait(200);
  check((await players()).length === 0, "the right button opens nothing", await players());
  await t.js(`closeMenu()`);
  await mouse("mousePressed", at.x, at.y);
  await mouse("mouseReleased", at.x, at.y);
  await wait(200);
  const opened1 = await players();
  check(opened1.length === 1 && opened1[0].startsWith("https://platform.twitter.com/embed/Tweet.html?id=20&"), "a click opens the post in its place", opened1);
  await t.js(`closeAll(); true`);
  await t.until(`!document.querySelector(".viewer")`, 4000);
  await t.js(`openViewer(S.list.findIndex((x) => x.id === "demo07"))`);
  await t.until(`!!document.querySelector("#v-track > :nth-child(2) .lk-play")`, 4000);
  await t.js(`document.querySelector("#v-track > :nth-child(2) .lk-play").focus(); true`);
  await t.s("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
  await t.s("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
  await wait(200);
  check((await players()).length === 1, "Enter on it too", await players());
  await t.js(`closeAll(); Object.defineProperty(HTMLIFrameElement.prototype, "src", window.__src); true`);
  await t.until(`!document.querySelector(".viewer")`, 4000);

  // ---- paper information in the inspector, the DOI/arXiv links, the copy buttons and "PDF 다시 찾기"
  console.log("paper information (desktop)");
  await t.js(`(() => { __mock.refuse = ""; S.sel = new Set(["paper1"]); S.focus = "paper1"; updateSel(); renderInspector(false); return true; })()`);
  check(await t.until(`!!document.querySelector("#d-insp-panel #i-cite")`, 5000), "paper info: the inspector shows the group");
  const dinfo = await t.js(`(() => { const r = document.querySelector("#d-insp-panel #i-cite");
    const rows = [...r.querySelectorAll(".group > .row")].map((x) => [x.children[0].textContent, x.children[1].textContent.trim()]);
    const d = r.querySelector("#i-cite-doi [data-open-web]"), a = r.querySelector("#i-cite-arxiv [data-open-web]");
    const b = document.querySelector("#d-insp-panel #i-refind");
    return { label: (r.querySelector(".i-lbl") || {}).textContent || "", rows,
      doi: d ? d.dataset.openWeb : "", arxiv: a ? a.dataset.openWeb : "",
      copies: !!r.querySelector("#i-copy-doi") && !!r.querySelector("#i-copy-arxiv"),
      retry: !!b, disabled: !!b && b.disabled === true, retryText: b ? b.textContent.trim() : "" }; })()`);
  check(dinfo && dinfo.label === "논문 정보" && J(dinfo.rows[0]) === J(["저자", "Vaswani, Shazeer, Parmar 외 3명"]) && J(dinfo.rows[1]) === J(["연도", "2017"]) && J(dinfo.rows[2]) === J(["학회·학술지", "NeurIPS 30(2), 5998-6008쪽"]), "paper info: heading, authors, year and conference/journal rows", dinfo);
  check(dinfo && dinfo.doi === "https://doi.org/10.48550/arxiv.1706.03762" && dinfo.arxiv === "https://arxiv.org/abs/1706.03762v7" && dinfo.copies, "paper info: DOI and arXiv links (built here) with the address row's copy buttons", dinfo);
  await t.js(`document.querySelector("#d-insp-panel #i-cite-doi [data-open-web]").click(); true`);
  await wait(100);
  let dopened = await opened();
  check(J(dopened) === J(["https://doi.org/10.48550/arxiv.1706.03762"]), "paper info: the DOI link asks the shell to open doi.org", dopened);
  await t.js(`document.querySelector("#d-insp-panel #i-cite-arxiv [data-open-web]").click(); true`);
  await wait(100);
  dopened = await opened();
  check(J(dopened) === J(["https://arxiv.org/abs/1706.03762v7"]), "paper info: the arXiv link asks the shell to open the abs page", dopened);
  await t.js(`document.querySelector("#d-insp-panel #i-cite-authors").click(); true`);
  check(await t.js(`document.querySelector("#d-insp-panel #i-cite-authors-v").textContent === "Ashish Vaswani, Noam Shazeer, Niki Parmar, Jakob Uszkoreit 외 2명"`), "paper info: tapping the authors expands them in the inspector");
  check(dinfo && dinfo.retry && !dinfo.disabled && dinfo.retryText === "PDF 다시 찾기", "PDF 다시 찾기: beside 원본 링크에서 보기 on a paper link item (desktop on)", dinfo);
  await t.js(`document.querySelector("#d-insp-panel #i-refind").click(); true`);
  check(await t.until(`__mock.refinds.includes("paper1")`, 3000), "PDF 다시 찾기: the button asks the shell (refind_pdf)");
  await wait(100);
  await t.js(`__mock.refindFail = "PDF를 찾지 못했습니다"; document.querySelector("#d-insp-panel #i-refind").click(); true`);
  check(await t.until(`(document.querySelector("#toast.show") || {}).textContent === "PDF를 찾지 못했습니다"`, 4000), "PDF 다시 찾기: a failure is said");
  await t.js(`__mock.refindFail = ""; true`);

  await t.js(`(() => { S.sel = new Set(["paper2"]); updateSel(); renderInspector(false); return true; })()`);
  check(await t.until(`!!document.querySelector("#d-insp-panel #i-cite")`, 5000), "a PDF with cite: the group is drawn");
  check(await t.js(`!document.querySelector("#d-insp-panel #i-refind")`), "a PDF with cite: no PDF 다시 찾기 button");
  await t.js(`(() => { S.sel = new Set(["demo00"]); updateSel(); renderInspector(false); return true; })()`);
  await wait(250);
  check(await t.js(`!document.querySelector("#d-insp-panel #i-cite") && !document.querySelector("#d-insp-panel #i-refind")`), "a picture without cite: no paper group and no PDF 다시 찾기 button");

  await t.js(`openViewer(S.list.findIndex((x) => x.id === "paper1"))`);
  check(await t.until(`!!document.querySelector("#v-track > :nth-child(2) .lk-acts [data-refind]")`, 4000), "paper link in the viewer: PDF 다시 찾기 beside 원본 링크에서 보기");
  await t.js(`closeAll(); true`);
  await t.until(`!document.querySelector(".viewer")`, 4000);
}

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  await phone();
  await desktop();
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all passed");
process.exit(fails ? 1 : 0);
