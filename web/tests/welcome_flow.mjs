// Gleanash Go's first screen and connect screen (§4 items 4 and 6):
//   - a deploy build (no `--dev-create`) has no way to start a library in the web app:
//     no create code in app.js, no #w-create on the first screen, and a script asking for the
//     "create" screen still gets the first screen;
//   - the first screen says where libraries come from and where originals live, with no Windows
//     button while APP_LINKS.windows is empty and a button once it is set (the build sets the landing page's
//     download section); it names no phone app;
//   - the connect screen has the archive note and no role cards;
//   - the "no archive" notice carries the Windows button only when the link is set;
//   - a `--dev-create` build has the create path (#w-create → the form).
//
//   node web/tests/welcome_flow.mjs [browser.exe] [--shots dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1]) : "";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-welcome-"));
const build = (name, ...flags) => {
  const out = path.join(tmp, name);
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), ...flags, `--out=${out}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
  console.log("  " + r.stdout.trim());
  return out;
};
const DEPLOY = build("deploy");
const DEV = build("dev", "--dev-create");

// ---------------------------------------------------------------- the built files
const appJs = (dir) => fs.readFileSync(path.join(dir, "assets", fs.readdirSync(path.join(dir, "assets")).find((f) => /^app-.*\.js$/.test(f))), "utf8");
{
  const dep = appJs(DEPLOY), dev = appJs(DEV);
  check(/const GLEANASH_DEV_CREATE = false;/.test(dep), "deploy build: GLEANASH_DEV_CREATE is false");
  // (7-desktop.js, in every build, has the desktop's own start screen and its own "w-create"; it runs only in the Tauri window.)
  check(!/function (createWelcomeHtml|bindCreateWelcome)/.test(dep), "deploy build: the web first screen's create code is cut out of app.js");
  check(!/DS\.create\(/.test(dep), "deploy build: nothing in app.js calls DS.create (the web session's create)");
  check(/const GLEANASH_DEV_CREATE = true;/.test(dev) && /w-create/.test(dev) && /DS\.create\(/.test(dev) && /function bindCreateWelcome/.test(dev), "--dev-create build: the create path is there");
}

const shot = async (t, name) => {
  if (!SHOTS) return;
  fs.mkdirSync(SHOTS, { recursive: true });
  await wait(300);
  const res = await t.s("Page.captureScreenshot", { format: "png" });
  if (!res.result) return console.log("  could not take", name, JSON.stringify(res.error));
  fs.writeFileSync(path.join(SHOTS, name), Buffer.from(res.result.data, "base64"));
};

const phone = async (t) => {
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Page.bringToFront");
};

let b = null, srv = null, srv2 = null;
try {
  // ---------------------------------------------------------------- deploy build
  srv = await serveDist(DEPLOY);
  b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base });
  const t = await b.tab();
  await phone(t);
  console.log("deploy build: first screen");
  await t.go("/");
  check(await t.until(`!!document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "choose"`, 20000), "first screen is up");
  check(await t.js(`!document.querySelector("#w-create")`), "no 'new library' button");
  check(await t.js(`document.querySelector("#lf h2").textContent === "Gleanash Go" && document.querySelector("#w-join").classList.contains("primary") && document.querySelector("#w-join").textContent.trim() === "스크랩북에 연결하기"`), "title 'Gleanash Go', primary button '스크랩북에 연결하기'");
  const more = await t.js(`document.querySelector("#no-library").innerText`);
  check(/아직 스크랩북이 없나요\?/.test(more) && /컴퓨터의 Gleanash 앱에서 만듭니다/.test(more) && /미리보기와 열어 본 사진만/.test(more), "'No library yet?' explains where libraries are made and where originals are", more);
  check(!/휴대폰|App Store|Google Play|준비 중/.test(more), "no phone app line and no 'coming soon'", more);
  check(await t.js(`(document.querySelector("#get-windows") || {}).href === "https://gleanash.ninthcellstudio.com/ko/#get" && document.querySelectorAll("#no-library a").length === 1`), "the build's Windows link: the landing page's Korean download section", await t.js(`(document.querySelector("#get-windows") || {}).href`));
  const win0 = await t.js(`JSON.stringify(APP_LINKS.windows)`);
  await t.js(`APP_LINKS.windows = ""; showWelcome(); true`);
  check(await t.js(`!document.querySelector("#get-windows") && !document.querySelector("#no-library a")`), "empty links: no Windows button and no links, only text");
  check(await t.js(`!document.querySelector("#no-library").innerText.includes("Windows")`), "empty Windows link: the body text only");
  await t.js(`APP_LINKS.windows = { ko: "https://example.com/ko", default: "https://example.com/" }; true`);
  check(await t.js(`appLink("windows")`) === "https://example.com/ko", "a link by language: Korean UI gets the ko address");
  await t.js(`APP_LINKS.windows = { ja: "https://example.com/ja", default: "https://example.com/" }; true`);
  check(await t.js(`appLink("windows")`) === "https://example.com/", "no address for the UI language: the default");
  await t.js(`APP_LINKS.windows = JSON.parse(${JSON.stringify(win0)}); showWelcome(); true`);
  await shot(t, "welcome-deploy-ko.png");

  console.log("deploy build: APP_LINKS set");
  await t.js(`APP_LINKS.windows = "https://example.com/Gleanash-Setup.exe"; showWelcome(); true`);
  const links = await t.js(`({ win: (document.querySelector("#get-windows") || {}).href, text: (document.querySelector("#get-windows") || {}).textContent })`);
  check(links.win === "https://example.com/Gleanash-Setup.exe" && /Windows용 Gleanash 받기/.test(links.text), "Windows button with its link", links);
  await t.js(`APP_LINKS.windows = "javascript:alert(1)"; showWelcome(); true`);
  check(await t.js(`!document.querySelector("#get-windows")`), "a link that is not https is never drawn");
  await t.js(`APP_LINKS.windows = ""; showWelcome(); true`);

  console.log("deploy build: a script asking for the create screen");
  await t.js(`showWelcome({ mode: "create" }); true`);
  check(await t.js(`document.querySelector("#lf").dataset.mode === "choose" && !document.querySelector("#lib-name") && !document.querySelector("#w-create")`), "'create' is not a screen here: the first screen comes back");
  check(await t.js(`!!document.querySelector("#w-join")`), "and it still connects");

  console.log("deploy build: connect screen");
  await t.js(`document.querySelector("#w-join").click()`);
  check(await t.until(`document.querySelector("#lf").dataset.mode === "join" && !!document.querySelector("#join-note")`, 5000), "connect screen is up with the archive note");
  const note = await t.js(`document.querySelector("#join-note").innerText`);
  check(/보관 기기\(Gleanash를 설치한 컴퓨터\)에 있습니다/.test(note) && /미리보기와 열어 본 사진만 받아 둡니다/.test(note) && /보관 기기로 넘어갈 때까지/.test(note), "the note says where originals are", note);
  check(await t.js(`document.querySelector("#lf h2").textContent === "스크랩북에 연결하기" && !document.querySelector(".role-pick, .role-opt, [data-role]")`), "title '스크랩북에 연결하기', no role cards");
  await shot(t, "join-deploy-ko.png");
  await t.js(`document.querySelector("#w-back").click()`);
  check(await t.until(`document.querySelector("#lf").dataset.mode === "choose" && !!document.querySelector("#w-join")`, 5000), "back returns to the first screen");

  console.log("deploy build: the 'no archive' notice");
  check(await t.js(`!/id="get-windows"/.test(noArchiveHtml())`), "Windows link empty: the notice has its text and no button");
  await t.js(`APP_LINKS.windows = "https://example.com/Gleanash-Setup.exe"; true`);
  check(await t.js(`(() => { const d = document.createElement("div"); d.innerHTML = noArchiveHtml(); const a = d.querySelector("#no-archive #get-windows"); return !!a && a.getAttribute("href") === APP_LINKS.windows && /Windows용 Gleanash 받기/.test(a.textContent); })()`), "Windows link set: the notice has the [Windows용 Gleanash 받기] button");
  await t.js(`APP_LINKS.windows = ""; true`);

  console.log("deploy build: English");
  await t.js(`setLang("en")`);
  await wait(300);
  await t.go("/");
  check(await t.until(`!!document.querySelector("#w-join")`, 20000), "first screen again, in English");
  const en = await t.js(`document.querySelector("#lf").innerText`);
  check(/Your Gleanash scrapbook on your phone and in any browser/.test(en) && /Connect to your scrapbook/.test(en) && /No scrapbook yet\?/.test(en) && !/Coming soon|App Store|Google Play/.test(en), "English text from §3.1 (no phone app line)", en);
  check(await t.js(`document.title === "Gleanash Go" && document.querySelector(".build-id").textContent.trim().startsWith("Gleanash Go ")`), "page title and the build line under the first screen say Gleanash Go", await t.js(`[document.title, document.querySelector(".build-id").textContent]`));
  await shot(t, "welcome-deploy-en.png");
  await t.js(`setLang("ko")`);
  check(!t.errors.length, "no script errors", t.errors);
  await b.close(); b = null;
  srv.close(); srv = null;

  // ---------------------------------------------------------------- test build
  console.log("--dev-create build");
  srv2 = await serveDist(DEV);
  b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv2.base });
  const d = await b.tab();
  await phone(d);
  await d.go("/");
  check(await d.until(`!!document.querySelector("#w-create") && !!document.querySelector("#w-join")`, 20000), "first screen has #w-create and #w-join");
  await d.js(`document.querySelector("#w-create").click()`);
  check(await d.until(`!!document.querySelector("#lib-name") && !!document.querySelector("#pw2")`, 5000), "#w-create opens the new-library form");
  check(!d.errors.length, "no script errors", d.errors);
} finally {
  if (b) await b.close();
  if (srv) srv.close();
  if (srv2) srv2.close();
  try { fs.rmSync(tmp, { recursive: true, force: true }); } catch (_) { /* held */ }
}
console.log(fails ? `\n${fails} failed` : "\nall ok");
process.exit(fails ? 1 : 0);
