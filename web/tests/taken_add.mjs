// Adding a photo in the web app (web/js/1b-session.js `addLocalFile`): the date taken
// from the photo's own metadata is stored with it, and an Android gallery's picked File
// whose content URI stops answering a later read (or slice) still gets it, because the
// probe reads the bytes already in memory (and the size comes from them when file.size
// is not known). Fixed vectors from core/tests/fixtures/taken_vectors.json.
//   node web/tests/taken_add.mjs [browser.exe] [--port N]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +opt("--port", 0) || 0;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

const fixture = JSON.parse(fs.readFileSync(path.join(ROOT, "core", "tests", "fixtures", "taken_vectors.json"), "utf8"));
const vec = (name) => { const v = fixture.vectors.find((x) => x.name === name); return { name, b64: v.b64, expect: v.expect }; };
const V1 = vec("jpeg-exif-original-offset-subsec"), V2 = vec("jpeg-exif-digitized-only-offset");

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-takenadd-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT, PORT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
const br = await browser({ exe: EXE, profile, base: srv.base });

try {
  const t = await br.tab();
  await t.go("/");
  await t.js(`createLibrary("taken add test", "taken add password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 30000), "library created");
  await t.js(`localStore.set("temporaryAddOk", "1")`);
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#fab")`, 20000), "the phone shell is up");

  const out = await t.js(`(async () => {
    const vec = ${JSON.stringify([V1, V2])};
    const bytesOf = (b64) => Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const b1 = bytesOf(vec[0].b64), b2 = bytesOf(vec[1].b64);
    const real = new File([b1], "camera.jpg", { type: "image/jpeg" });
    const id1 = await addLocalFile(real, { folders: [], tags: [] }, await makePreview(real));
    let slices = 0;
    const noSlice = {
      name: "phone.jpg", type: "image/jpeg", size: 0,
      arrayBuffer: async () => b2.slice().buffer,
      slice() { slices++; throw new DOMException("The requested file could not be read", "NotReadableError"); },
    };
    const id2 = await addLocalFile(noSlice, { folders: [], tags: [] }, null);
    await refreshLib();
    const pick = (it) => it && { name: it.name, size: it.size, taken: it.taken, off: it.taken_off, has_thumb: it.has_thumb };
    return { a1: pick(itemById(id1)), a2: pick(itemById(id2)), slices, info: infoHtml(itemById(id2)).includes("찍은 날짜") };
  })()`);
  check(out.a1 && out.a1.name === "camera" && out.a1.taken === V1.expect.taken && out.a1.off === V1.expect.taken_off && out.a1.size === Buffer.from(V1.b64, "base64").length, "a photo added as a File gets its EXIF date taken (and size)", out.a1);
  check(out.a2 && out.a2.name === "phone" && out.a2.taken === V2.expect.taken && out.a2.off === V2.expect.taken_off && out.a2.size === Buffer.from(V2.b64, "base64").length, "a picked File whose slice() fails (unknown size) still gets its date taken from the bytes already read", out.a2);
  check(out.slices === 0, "the add never calls slice() on a file whose bytes are already in memory", out.slices);
  check(out.info, "the item's info shows the date taken row");
  check(t.errors.length === 0, "no exceptions on the page", t.errors);
} finally {
  await br.close();
  srv.close();
  rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
