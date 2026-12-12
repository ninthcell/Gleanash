// The text-selection policy (web/style.css §2): UI text
// is not selectable, values are. Two checks:
//   - all of it is in one place: every `user-select` declaration in style.css
//     sits inside §2, and no script sets one inline;
//   - the computed result in headless Edge matches the list: buttons, tabs,
//     chips, row labels, captions, notices, toasts and photo overlays are
//     `none`; text boxes, the code (all), the invite link, the item's file
//     line, info values, ids/builds and error text are selectable; a button
//     inside a `.copyable` block stays `none`.
//   node web/tests/selection.mjs [browser.exe]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400)));
  if (!ok) fails++;
};

const CSS = fs.readFileSync(path.join(ROOT, "web", "style.css"), "utf8");
const START = "/* ======================================================= 2. text selection";
const END = "/* ======================================================= 3. base */";
const start = CSS.indexOf(START), end = CSS.indexOf(END);
check(start >= 0 && end > start, "style.css has the one text-selection section");
const inside = start >= 0 && end > start ? CSS.slice(start, end) : "";
const outside = (start >= 0 && end > start ? CSS.slice(0, start) + CSS.slice(end) : CSS);
check(!/user-select\s*:/.test(outside), "every user-select declaration in style.css is inside §2", outside.match(/[^\n]*user-select\s*:[^\n]*/g));
check(/user-select:\s*none/.test(inside) && /user-select:\s*text/.test(inside) && /user-select:\s*all/.test(inside), "§2 has the base (none), the values (text) and a code (all)");
const js = fs.readdirSync(path.join(ROOT, "web", "js")).filter((f) => f.endsWith(".js"));
check(!js.some((f) => /user-?select/i.test(fs.readFileSync(path.join(ROOT, "web", "js", f), "utf8"))), "no script sets user-select inline", js.filter((f) => /user-?select/i.test(fs.readFileSync(path.join(ROOT, "web", "js", f), "utf8"))));

// A fixture with one of each kind, and the real stylesheet.
const FIXTURE = `<!doctype html><html lang="ko"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="/style.css"></head><body>
<button id="button">저장</button>
<button class="btn" id="btn">저장</button>
<button class="chip" id="chip">태그</button>
<div class="tab" id="tab"><span>사진</span></div>
<div class="nav" id="nav"><span class="lbl">최근 <small>12</small></span><span class="cnt">3</span></div>
<div class="row" id="row"><span class="lbl">크기</span><span class="v" id="value">1.2 MB</span></div>
<button class="row" id="btnrow"><span class="lbl">폴더</span><span class="v" id="btnrowv">Trips</span></button>
<h1 id="h1">제목</h1>
<div class="caption" id="caption">캡션</div>
<div class="notice" id="notice">안내문</div>
<div class="toast" id="toast">알림</div>
<div class="card" id="card"><span class="name" id="cardname">이름.jpg</span></div>
<div class="viewer" id="viewer"><div class="slide"><img id="photo" alt=""></div></div>
<input id="input" value="검색">
<textarea id="textarea">메모</textarea>
<div class="paste-box" id="paste" contenteditable="true">붙여넣기</div>
<div class="ih" id="ih"><div class="t"><input class="title" value="이름"><span class="file" id="file">JPEG · 100 × 100 · 1.2 MB</span></div></div>
<div class="build-id" id="build">Gleanash 1.2.3 <span id="digest">dev · #4 · 1a2b3c4d</span></div>
<div class="pair-link" id="pairlink">gl://pair/#abc</div>
<div class="code" id="code">ABCD-EFGH-JKLM</div>
<div class="err" id="err">오류문</div>
<div class="dialog eagle" id="eagle"><p class="mono" id="mono">item1 item2</p></div>
<div class="copyable" id="copyable">값 <button id="copybtn">값 복사</button></div>
<select id="select"><option>한국어</option></select>
</body></html>`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-sel-"));
fs.writeFileSync(path.join(tmp, "style.css"), CSS);
fs.writeFileSync(path.join(tmp, "index.html"), FIXTURE);
fs.writeFileSync(path.join(tmp, "_headers"), "");
let srv = null, br = null;
try {
  srv = await serveDist(tmp, 0);
  const profile = path.join(tmp, "profile");
  fs.mkdirSync(profile);
  br = await browser({ exe: EXE, profile, base: srv.base });
  const a = await br.tab();
  await a.go("/");
  const got = await a.js(`(() => {
    const u = (s) => { const e = document.querySelector(s); return e ? getComputedStyle(e).userSelect : "missing"; };
    const ids = ["button","btn","chip","tab","nav","row","value","btnrowv","h1","caption","notice","toast","card","cardname","photo","input","textarea","paste","file","build","digest","pairlink","code","err","mono","copyable","copybtn","select"];
    const out = {};
    for (const id of ids) out[id] = u("#" + id);
    return out;
  })()`);
  if (typeof got === "string") { console.log("  " + got); fails++; }
  else {
    for (const id of ["button", "btn", "chip", "tab", "nav", "h1", "caption", "notice", "toast", "card", "cardname", "photo", "btnrowv"]) {
      check(got[id] === "none", `${id}: UI text is not selectable`, got[id]);
    }
    for (const id of ["input", "textarea", "paste", "select", "value", "file", "build", "digest", "pairlink", "err", "mono", "copyable"]) {
      check(got[id] === "text", `${id}: a value is selectable`, got[id]);
    }
    check(got.code === "all", "code: a click takes the whole code", got.code);
    check(got.copybtn === "none", "a button inside a .copyable block stays unselectable", got.copybtn);
  }
} finally {
  if (br) await br.close();
  if (srv) srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "all ok");
process.exit(fails ? 1 : 0);
