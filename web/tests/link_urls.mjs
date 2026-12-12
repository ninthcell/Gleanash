// An item's address (`url`) is a field any device of the library can write, so Gleanash Go
// makes a link of it only when it is a plain web address (`webUrl`: http or https, no space or control
// character, at most 2,000 characters). Anything else is shown as text, in the info sheet and on the
// viewer's link card. (The desktop's side: control_tests.rs.)
//
//   node web/tests/link_urls.mjs [browser.exe] [--port 8854] [--dist <built web dir>]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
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

const long = (n) => "https://example.com/" + "a".repeat(n - "https://example.com/".length);
const GOOD = ["https://example.com", "http://example.com/a?b=1&c=%EA%B0%80#d", "https://example.com/\"><b>x</b>", long(2000)];
const BAD = [
  "javascript:alert(1)", "JavaScript:alert(1)", "data:text/html,x", "file:///C:/x.exe", "C:\\x.exe", "\\\\host\\share\\x.exe",
  "//host/x", "ms-settings:", "www.example.com", "https://example.com/a b", "https://example.com/a\tb", "https://example.com/a\u3000b",
  long(2001), // (no case begins or ends with a space: storing an address trims it)
];

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-linkurls-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.js(`createLibrary("link test", "link test password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");
  const all = [...GOOD, ...BAD];
  await t.js(`(async () => {
    const all = ${J(all)};
    for (let i = 0; i < all.length; i++) await DS.addAddress(all[i], { name: "n" + i });
    await DS.reload();
  })()`);
  check(await t.until(`S.lib.items.length === ${all.length}`, 20000), "the address items", await t.js(`S.lib.items.length`));
  await t.js(`refresh()`);
  check(await t.until(`S.list.length === ${all.length}`, 10000), "all listed", await t.js(`S.list.length`));

  for (let i = 0; i < all.length; i++) {
    const url = all[i], good = i < GOOD.length;
    const what = `${good ? "link" : "text only"}: ${J(url.length > 60 ? url.slice(0, 40) + `… (${url.length})` : url)}`;
    const at = `S.list.findIndex((x) => x.name === "n${i}")`;

    await t.js(`openInfo(S.list[${at}])`);
    check(await t.until(`!!document.querySelector("#info-sheet #i-url")`, 4000), `info sheet, ${what}: open`);
    const info = await t.js(`({ text: document.querySelector("#info-sheet #i-url").value, links: [...document.querySelectorAll("#info-sheet a")].map((a) => a.getAttribute("href")) })`);
    // (the address field is a textarea: it keeps the text as it is)
    check(J(info.links) === J(good ? [url] : []) && info.text === url, `info sheet, ${what}`, info);
    await t.js(`closeAll()`);
    await t.until(`!document.querySelector("#info-sheet")`, 4000);

    await t.js(`openViewer(${at})`);
    check(await t.until(`!!document.querySelector("#v-track > :nth-child(2) .linkcard")`, 4000), `viewer, ${what}: open`);
    const card = await t.js(`(() => { const c = document.querySelector("#v-track > :nth-child(2) .linkcard"); return { text: c.querySelectorAll("p")[1].textContent, links: [...c.querySelectorAll("a")].map((a) => a.getAttribute("href")) }; })()`);
    check(J(card.links) === J(good ? [url] : []) && card.text === url, `viewer card, ${what}`, card);
    await t.js(`document.querySelector("#v-back").click()`);
    await t.until(`!document.querySelector(".viewer")`, 4000);
    await wait(100);
  }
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
