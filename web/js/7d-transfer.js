// ------------------------------------------------------------------ export and import of other formats (the desktop only)
// "스크랩북 내보내기": Eagle library / media folder (plaintext: a warning to
// confirm) / Gleanash archive (encrypted under a password chosen here, twice, or plain:
// a warning to confirm, as the other plain ones), a summary
// of what goes, the folder picked in the shell's dialog, progress with a stop
// button, the result. "미디어 폴더 가져오기" and "Gleanash 아카이브 가져오기":
// as the Eagle import (7b-eagle.js): a summary with the choices, progress,
// what was done. An archive also opens as a new library from the start
// screen (7-desktop.js, mode "archive"). The dispatcher does the work
// (`export_probe`, `export_library`, `folder_probe`, `folder_import`,
// `archive_head`, `archive_probe`, `archive_import`, `archive_open`, `import_cancel`,
// events `export` and `import`).
const XF = { running: "", sheet: null, last: null, label: "" };

/** The desktop shell only (its data source has `caps.transfer`). */
function transferOn() { return DESK() && !!(DS.caps && DS.caps.transfer); }

const xfN = (x) => Number(x || 0).toLocaleString();
const xfRow = (label, value, id = "") => `<div class="row" ${id ? `id="${id}"` : ""}><span class="lbl">${esc(label)}</span><span class="v">${esc(value)}</span></div>`;

/** The formats: [key, title, one line, icon, plaintext?]. */
function xfFormats() {
  return [
    ["archive", t("암호화 아카이브 (비밀번호)"), t("내보낼 때 정하는 비밀번호로만 열리는 파일 하나. 새 스크랩북으로 열거나 다른 스크랩북에 가져올 수 있습니다"), "lock", false],
    ["archive_plain", t("평문 아카이브"), t("비밀번호 없이 열리는 파일 하나. 모든 정보와 원본이 암호화되지 않은 채 들어갑니다"), "unlock", true],
    ["eagle", t("Eagle 라이브러리"), t("태그, 폴더, 메모, 별점, 주소를 Eagle 형식으로"), "image", true],
    ["folder", t("미디어 폴더"), t("폴더 나무와 원본 파일만. 태그, 메모, 별점은 남지 않습니다"), "folder", true],
  ];
}

/** An archive format (encrypted or plain). */
const xfIsArchive = (format) => format === "archive" || format === "archive_plain";

/** The radio rows of a format choice (export and import share them): [key, title, one line, icon]. */
function xfFormatRows(formats, selected) {
  return `<div class="group" role="radiogroup" aria-label="${t("형식")}">${formats.map(([k, title, sub, icon]) => `<label class="row xf-fmt"><input type="radio" name="xf-fmt" value="${k}" ${k === selected ? "checked" : ""}><span class="lbl"><span class="xf-t">${ico(icon)}${esc(title)}</span><small>${esc(sub)}</small></span></label>`).join("")}</div>`;
}

// ---------------------------------------------------- import: the choice of what to import
/** The import formats, the ones this shell can do: [key, title, one line, icon, start]. */
function xfImportFormats() {
  return [
    transferOn() ? ["archive", t("Gleanash 아카이브"), t("암호화 아카이브와 평문 아카이브의 항목을 이 스크랩북에 넣거나, 새 스크랩북으로 엽니다"), "lock", archiveImportStart] : null,
    eagleOn() ? ["eagle", t("Eagle 라이브러리"), t("항목과 태그, 폴더, 메모, 별점을 암호화해서 가져옵니다"), "image", eagleImportStart] : null,
    transferOn() ? ["folder", t("미디어 폴더"), t("폴더 나무와 파일을 가져옵니다. 폴더 모양이 그대로 폴더가 됩니다"), "folder", folderImportStart] : null,
  ].filter(Boolean);
}

/** "스크랩북 가져오기": pick the kind here, then that import's own steps (as the export does). */
function openImport() {
  const fmts = xfImportFormats();
  if (!fmts.length) return;
  if (XF.running) return xfShowProgress();
  if (EAG.running) return eagleShowProgress();
  const sh = openSheet(`<div class="dialog xf" id="xf-import">
      <span class="dlg-ic">${ico("download")}</span><h3>${t("스크랩북 가져오기")}</h3>
      ${xfFormatRows(fmts, fmts[0][0])}
      <div class="actions"><button class="btn st" id="xf-in-no">${t("취소")}</button><button class="btn primary st" id="xf-in-go">${t("다음")}</button></div></div>`,
  null, { cls: "dlg", label: t("스크랩북 가져오기") });
  sh.id = "import-sheet";
  $("#xf-in-no", sh).onclick = () => closeTop();
  $("#xf-in-go", sh).onclick = () => {
    const f = fmts.find((x) => x[0] === ($("input[name=xf-fmt]:checked", sh) || {}).value) || fmts[0];
    closeTop();
    setTimeout(f[4], 50);
  };
}

// ---------------------------------------------------- export
async function openExport(format = "archive") {
  if (!transferOn()) return;
  if (XF.running) return xfShowProgress();
  const f = xfFormats().find((x) => x[0] === format) || xfFormats()[0];
  const sh = openSheet(`<div class="dialog xf" id="xf-export">
      <span class="dlg-ic">${ico("upload")}</span><h3>${t("스크랩북 내보내기")}</h3>
      ${xfFormatRows(xfFormats(), f[0])}
      <div id="xf-body"><div class="spinner"></div></div></div>`,
  () => { if (XF.sheet === sh) XF.sheet = null; }, { cls: "dlg", label: t("스크랩북 내보내기") });
  sh.id = "export-sheet";
  XF.sheet = sh;
  sh.querySelectorAll("input[name=xf-fmt]").forEach((r) => (r.onchange = () => xfExportBody(sh, r.value)));
  xfExportBody(sh, f[0]);
}

/** The export's locked-folder choice as typed so far (kept when the body is drawn again). */
function xfLockState(sh) {
  const on = $("#xf-withlocked", sh);
  const pws = {};
  sh.querySelectorAll("[data-xflock]").forEach((i) => { if (i.value) pws[i.dataset.xflock] = i.value; });
  return { on: !!(on && on.checked), pws };
}

async function xfExportBody(sh, format, includeDeleted = false, lockState = { on: false, pws: {} }, arState = { pw1: "", pw2: "" }) {
  const body = $("#xf-body", sh);
  if (!body) return;
  body.innerHTML = `<div class="spinner"></div>`;
  let p;
  try { p = await DS.exportProbe({ format, include_deleted: includeDeleted }); } catch (e) { body.innerHTML = `<p class="err">${esc(e.message)}</p>`; return; }
  if (!sh.isConnected || ($("input[name=xf-fmt]:checked", sh) || {}).value !== format) return;
  const plain = format !== "archive";
  const arch = xfIsArchive(format);
  const notice = plain
    ? `<div class="notice danger" id="xf-plain" role="alert">${ico("alert")}<div><b>${esc(t("내보낸 파일은 암호화가 풀린 채 디스크에 저장됩니다"))}</b><br>${esc(t("그 폴더에 접근할 수 있는 사람과 프로그램은 누구나 볼 수 있습니다. 다 쓴 뒤에는 직접 지우거나 안전한 곳으로 옮기세요."))}</div></div>
       <label class="dlg-toggle"><input type="checkbox" id="xf-ack"><span>${esc(t("암호화가 풀린 파일이 디스크에 남는다는 것을 알고 내보냅니다"))}</span></label>`
    : `<div class="notice" id="xf-enc" role="status">${ico("lock")}<div><b>${esc(t("이 아카이브는 지금 정한 비밀번호로만 열립니다."))}</b><br>${esc(t("잊으면 아무도 열 수 없습니다. 스크랩북 비밀번호를 바꿔도 이 파일에는 영향이 없습니다."))}</div></div>
       <div class="group d-fields" id="xf-arpw"><input type="password" id="xf-arpw1" value="${esc(arState.pw1)}" placeholder="${esc(t("아카이브 비밀번호 (8자 이상)"))}" aria-label="${esc(t("아카이브 비밀번호"))}" autocomplete="new-password"><input type="password" id="xf-arpw2" value="${esc(arState.pw2)}" placeholder="${esc(t("비밀번호 한 번 더"))}" aria-label="${esc(t("비밀번호 한 번 더"))}" autocomplete="new-password"></div><div class="err" id="xf-arpw-err" role="alert"></div>`;
  const rows = [
    xfRow(t("항목"), xfN(p.items), "xf-items"),
    xfRow(t("크기"), fmtSize(p.bytes || 0)),
    xfRow(t("폴더"), xfN(p.folders)),
    p.locked_closed ? xfRow(format === "archive_plain" ? t("닫힌 잠긴 폴더의 항목 (잠긴 채로 내보냄)") : plain && lockState.on ? t("닫힌 잠긴 폴더의 항목 (비밀번호를 넣은 폴더만 내보냄)") : t("닫힌 잠긴 폴더의 항목 (내보내지 않음)"), xfN(p.locked_closed), "xf-locked") : "",
    p.clips ? xfRow(t("클립 (내보내지 않음, 원본은 내보냄)"), xfN(p.clips), "xf-clips") : "",
    p.boards ? xfRow(t("보드 (내보내지 않음)"), xfN(p.boards), "xf-boards") : "",
    p.missing ? xfRow(arch ? t("원본이 이 기기에 없는 항목 (아카이브에 들어가지 않음)") : t("원본이 이 기기에 없는 항목 (다른 기기에서 받아 옴)"), xfN(p.missing), "xf-missing") : "",
    p.multi_folder ? xfRow(t("여러 폴더에 든 항목 (폴더마다 복사)"), `${xfN(p.multi_folder)} (+${fmtSize(p.multi_extra_bytes || 0)})`, "xf-multi") : "",
  ].join("");
  // Closed locked folders go out too when the person gives their passwords.
  const closed = plain && !arch ? p.locked || [] : [];
  const lockRows = closed.map((f) => `<label class="row"><span class="lbl">${ico("lock")} ${esc(f.name)}</span><input type="password" data-xflock="${esc(f.id)}" value="${esc(lockState.pws[f.id] || "")}" placeholder="${t("폴더 비밀번호 (모르면 비워 두기)")}" aria-label="${esc(t("'{0}' 폴더의 비밀번호", f.name))}" autocomplete="off"></label>`).join("");
  const lockChoice = closed.length ? `<label class="dlg-toggle"><input type="checkbox" id="xf-withlocked" ${lockState.on ? "checked" : ""}><span>${esc(t("잠긴 폴더도 내보내기"))} (${xfN(closed.length)})<br><small>${esc(t("비밀번호를 넣은 폴더만 보통 폴더로 내보냅니다. 내보내는 동안만 열고, 끝나면 다시 잠급니다"))}</small></span></label>
    <div class="group d-fields" id="xf-lockpw" ${lockState.on ? "" : "hidden"}>${lockRows}</div><div class="err" id="xf-lock-err" role="alert"></div>` : "";
  body.innerHTML = `<div class="group" id="xf-sum">${rows}</div>
    ${lockChoice}
    ${format === "eagle" && p.trashed ? `<label class="dlg-toggle"><input type="checkbox" id="xf-deleted" ${includeDeleted ? "checked" : ""}><span>${esc(t("휴지통 항목도 내보내기"))} (${xfN(p.trashed)})<br><small>${esc(t("Eagle의 휴지통 항목이 됩니다"))}</small></span></label>` : ""}
    ${plain && (p.unlocked || []).length ? `<p class="notice warn" id="xf-unlocked">${esc(t("열려 있는 잠긴 폴더는 보통 폴더로 내보냅니다: {0}", p.unlocked.join(", ")))}</p>` : ""}
    ${notice}
    <div class="actions"><button class="btn st" id="xf-no">${t("취소")}</button><button class="btn primary st" id="xf-go" ${plain ? "disabled" : ""}>${t("폴더 고르고 내보내기…")}</button></div>`;
  const arState2 = () => ({ pw1: ($("#xf-arpw1", sh) || {}).value || "", pw2: ($("#xf-arpw2", sh) || {}).value || "" });
  const ack = $("#xf-ack", sh), go = $("#xf-go", sh);
  if (ack) ack.onchange = () => (go.disabled = !ack.checked);
  const del = $("#xf-deleted", sh);
  if (del) del.onchange = () => xfExportBody(sh, format, del.checked, xfLockState(sh), arState2());
  const withLocked = $("#xf-withlocked", sh);
  if (withLocked) withLocked.onchange = () => {
    $("#xf-lockpw", sh).hidden = !withLocked.checked;
    const row = $("#xf-locked .lbl", sh);
    if (row) row.textContent = withLocked.checked ? t("닫힌 잠긴 폴더의 항목 (비밀번호를 넣은 폴더만 내보냄)") : t("닫힌 잠긴 폴더의 항목 (내보내지 않음)");
    if (withLocked.checked) { const first = $("[data-xflock]", sh); if (first) first.focus(); }
  };
  $("#xf-no", sh).onclick = () => closeTop();
  go.onclick = async () => {
    if (plain && !(ack && ack.checked)) return;
    const opts = { include_deleted: !!(del && del.checked) };
    if (format === "archive") {
      // The archive's own password: new, twice (the scrapbook's is never offered).
      const { pw1, pw2 } = arState2(), err = $("#xf-arpw-err", sh);
      err.textContent = "";
      if (pw1.length < 8) { err.textContent = t("비밀번호는 8자 이상으로 해 주세요"); return $("#xf-arpw1", sh).focus(); }
      if (pw1 !== pw2) { err.textContent = t("두 비밀번호가 다릅니다"); return $("#xf-arpw2", sh).focus(); }
      opts.archive_password = pw1;
      opts.archive_password2 = pw2;
    }
    const ls = xfLockState(sh);
    if (ls.on && Object.keys(ls.pws).length) {
      // Check the passwords before a folder is picked: a wrong one is fixed here, not found in the result.
      const err = $("#xf-lock-err", sh), label = go.textContent;
      sh.querySelectorAll("[data-xflock]").forEach((i) => i.removeAttribute("aria-invalid"));
      err.textContent = "";
      go.disabled = true;
      go.textContent = t("비밀번호 확인 중…");
      let chk;
      try { chk = await DS.exportProbe({ format, ...opts, passwords: ls.pws }); } catch (e) { chk = { error: e.message }; }
      go.disabled = false;
      go.textContent = label;
      if (!sh.isConnected) return;
      if (chk.error) { err.textContent = chk.error; return; }
      const wrong = chk.wrong_password || [];
      if (wrong.length) {
        const names = closed.filter((f) => wrong.includes(f.id)).map((f) => f.name);
        sh.querySelectorAll("[data-xflock]").forEach((i) => { if (wrong.includes(i.dataset.xflock)) i.setAttribute("aria-invalid", "true"); });
        err.textContent = t("폴더 비밀번호가 맞지 않습니다: {0}", names.join(", "));
        const bad = sh.querySelector("[data-xflock][aria-invalid]");
        if (bad) bad.focus();
        return;
      }
      opts.passwords = ls.pws;
    }
    const dir = await DS.pickFolder(t("내보낼 폴더"));
    if (!dir) return;
    xfExportRun(format, dir, opts);
  };
}

function xfProgressHtml(kind, ev) {
  const pct = ev && ev.total ? Math.round((100 * ev.done) / ev.total) : 0;
  return `<span class="dlg-ic">${ico(kind === "export" ? "upload" : "download")}</span><h3>${esc(XF.label)}</h3>
    <p class="body-text" id="xf-phase">${esc(xfPhaseText(kind, ev))}</p><div class="progress" aria-hidden="true"><div id="xf-bar" style="width:${pct}%"></div></div>
    <p class="body-text sub" id="xf-counts">${esc(xfCountsText(kind, ev))}</p>
    <p class="body-text sub">${esc(kind === "export" ? t("창을 닫아도 내보내기는 계속됩니다. 멈추면 쓰던 것은 지웁니다") : t("창을 닫아도 가져오기는 계속됩니다. 멈춘 뒤 다시 가져오면 멈춘 곳부터 이어집니다"))}</p>
    <div class="actions"><button class="btn st" id="xf-hide">${t("닫기")}</button><button class="btn danger st" id="xf-stop">${kind === "export" ? t("내보내기 멈추기") : t("가져오기 멈추기")}</button></div>`;
}

function xfPhaseText(kind, ev) {
  if (!ev) return kind === "export" ? t("내보내는 중…") : t("준비하는 중…");
  if (ev.phase === "verify") return t("내보낸 아카이브를 확인하는 중…");
  if (ev.phase === "extract") return t("아카이브를 여는 중… {0}", xfN(ev.done));
  if (ev.phase === "folders") return t("폴더를 만드는 중…");
  return kind === "export" ? t("내보내는 중… {0}/{1}", xfN(ev.done), xfN(ev.total)) : t("가져오는 중… {0}/{1}", xfN(ev.done), xfN(ev.total));
}

function xfCountsText(kind, ev) {
  if (!ev) return "";
  if (kind === "export") return fmtSize(ev.bytes || 0);
  return ev.phase === "items" || ev.phase === "done" ? t("추가 {0} · 이미 있음 {1} · 건너뜀 {2} · 실패 {3}", ev.added, ev.merged, ev.skipped, ev.failed) : "";
}

function xfBindProgress(sh) {
  $("#xf-hide", sh).onclick = () => closeTop();
  $("#xf-stop", sh).onclick = () => { $("#xf-stop", sh).disabled = true; DS.importCancel().catch((e) => toast(e.message, "err")); };
}

/** Show the running job again (from a menu while it runs). */
function xfShowProgress() {
  if (XF.sheet && XF.sheet.isConnected) return;
  const sh = openSheet(`<div class="dialog xf" id="xf-run">${xfProgressHtml(XF.running, XF.last)}</div>`, () => { if (XF.sheet === sh) XF.sheet = null; }, { cls: "dlg", label: XF.label });
  sh.id = "transfer-progress";
  XF.sheet = sh;
  xfBindProgress(sh);
}

/** Put the progress into the sheet that is open (or open one). */
function xfStart(kind, label) {
  XF.running = kind;
  XF.last = null;
  XF.label = label;
  closeAll(); // the choices and the hub below are done: the progress dialog is the only layer, at depth 1
  XF.sheet = null;
  setTimeout(() => { if (XF.running) xfShowProgress(); }, 30);
}

function xfEnd() {
  XF.running = "";
  showProgress("");
  if (XF.sheet && XF.sheet.isConnected) closeLayer(XF.sheet);
}

async function xfExportRun(format, dir, opts) {
  xfStart("export", t("스크랩북 내보내기"));
  let out = null, err = null;
  try { out = await DS.exportLibrary(format, dir, opts); } catch (e) { err = e; }
  xfEnd();
  if (err) return toast(err.message, "err");
  setTimeout(() => xfExportResult(out), 280);
}

/** An `export` or `import` event: the sheet if open, else the progress line at the bottom. */
function xfEvent(kind, ev) {
  if (XF.running !== kind && !(kind === "import" && XF.running === "archive-open")) return;
  XF.last = ev;
  const sh = XF.sheet;
  if (sh && $("#xf-phase", sh)) {
    $("#xf-phase", sh).textContent = xfPhaseText(kind, ev);
    $("#xf-bar", sh).style.width = (ev.total ? Math.round((100 * ev.done) / ev.total) : 0) + "%";
    $("#xf-counts", sh).textContent = xfCountsText(kind, ev);
    showProgress("");
  } else if (ev.phase !== "done") {
    showProgress(`${XF.label} · ${xfPhaseText(kind, ev)}`);
  }
}

function xfExportResult(o) {
  const title = o.stopped ? t("내보내기가 중단되었습니다") : o.cancelled ? t("내보내기를 멈췄습니다") : t("내보내기를 마쳤습니다");
  const skipped = [o.skipped_locked ? t("닫힌 잠긴 폴더 안 {0}", xfN(o.skipped_locked)) : "", o.skipped_clips ? t("클립 {0}개 (원본은 내보냄)", xfN(o.skipped_clips)) : "", o.skipped_boards ? t("보드 {0}개", xfN(o.skipped_boards)) : "", o.skipped_missing ? t("원본 없음 {0}", xfN(o.skipped_missing)) : "", o.failed ? t("읽을 수 없음 {0}", xfN(o.failed)) : ""].filter(Boolean).join(" · ");
  const sh = openSheet(`<div class="dialog xf" id="xf-result">
      <span class="dlg-ic">${ico(o.stopped ? "alert" : "check")}</span><h3>${esc(title)}</h3>
      ${o.stopped ? `<p class="notice danger">${esc(o.stopped)}</p>` : ""}
      ${o.cancelled ? `<p class="body-text sub">${esc(t("쓰던 파일은 지웠습니다"))}</p>` : ""}
      ${o.path ? `<div class="d-pick"><span class="d-path" id="xf-path">${esc(o.path)}</span></div>` : ""}
      <div class="group">
        ${o.path ? xfRow(t("항목"), xfN(o.items), "xf-r-items") : ""}
        ${o.path && o.format === "folder" ? xfRow(t("파일"), xfN(o.files)) : ""}
        ${o.path ? xfRow(t("크기"), fmtSize(o.bytes || 0)) : ""}
        ${skipped ? xfRow(t("내보내지 않음"), skipped, "xf-r-skipped") : ""}
        ${xfRow(t("걸린 시간"), t("{0}초", (o.seconds || 0).toFixed(1)))}
      </div>
      ${(o.wrong_password || []).length ? `<p class="notice warn" id="xf-r-wrongpw">${esc(t("비밀번호가 맞지 않아 내보내지 않은 잠긴 폴더: {0}", o.wrong_password.join(", ")))}</p>` : ""}
      ${o.path && !xfIsArchive(o.format) ? `<p class="notice warn">${esc(t("이 폴더의 파일은 암호화되어 있지 않습니다"))}</p>` : ""}
      ${o.path && o.format === "archive_plain" ? `<p class="notice warn" id="xf-r-plain">${esc(t("이 파일은 암호화되어 있지 않습니다"))}</p>` : ""}
      ${(o.unlocked || []).length && o.format === "archive_plain" ? `<p class="body-text sub" id="xf-r-unlocked">${esc(t("열려 있는 잠긴 폴더는 보통 폴더로 내보냅니다: {0}", o.unlocked.join(", ")))}</p>` : ""}
      ${o.path && o.format === "archive" ? `<p class="body-text sub">${esc(t("이 아카이브는 내보낼 때 정한 비밀번호로만 열립니다"))}</p>` : ""}
      <div class="actions">${o.path ? `<button class="btn st" id="xf-reveal">${ico("folder")}${t("폴더에서 보기")}</button>` : ""}<button class="btn primary st" id="xf-done">${t("닫기")}</button></div></div>`, null, { cls: "dlg", label: title });
  sh.id = "export-result";
  $("#xf-done", sh).onclick = () => closeTop();
  const rv = $("#xf-reveal", sh);
  if (rv) rv.onclick = () => DS.shell("reveal_path", { path: o.path }).catch((e) => toast(e.message, "err"));
}

// ---------------------------------------------------- import: a media folder
async function folderImportStart() {
  if (!transferOn()) return;
  if (XF.running) return xfShowProgress();
  const path = await DS.pickFolder(t("가져올 폴더"));
  if (!path) return;
  showProgress(t("폴더를 살펴보는 중…"));
  let p;
  try { p = await DS.folderProbe(path); } catch (e) { showProgress(""); return toast(e.message, "err"); } finally { showProgress(""); }
  const exts = Object.entries(p.exts || {}).map(([e, c]) => `${e || "?"} ${xfN(c)}`).join(" · ");
  const other = Object.entries(p.other || {}).sort((a, b) => b[1] - a[1]).slice(0, 8).map(([e, c]) => `${e ? "." + e : t("확장자 없음")} ${xfN(c)}`).join(", ");
  const sh = openSheet(`<div class="dialog xf" id="fi-sheet">
      <span class="dlg-ic">${ico("folder")}</span><h3>${t("미디어 폴더 가져오기")}</h3>
      <p class="body-text">${esc(t("'{0}' 폴더가 스크랩북 맨 위의 폴더가 되고, 하위 폴더도 같은 모양으로 만들어집니다. 파일은 암호화해서 추가하고, 고른 폴더는 읽기만 합니다", p.name))}</p>
      <div class="group" id="fi-sum">
        ${xfRow(t("그림·동영상·PDF·링크"), `${xfN(p.files)}${exts ? " (" + exts + ")" : ""}`, "fi-files")}
        ${xfRow(t("크기"), fmtSize(p.bytes || 0))}
        ${xfRow(t("하위 폴더"), xfN(p.folders))}
        ${p.already ? xfRow(t("이미 가져온 파일"), xfN(p.already), "fi-already") : ""}
        ${p.hidden || p.links ? xfRow(t("가져오지 않음 (숨김·시스템 파일, 링크)"), xfN((p.hidden || 0) + (p.links || 0)), "fi-hidden") : ""}
      </div>
      ${p.other_files ? `<label class="dlg-toggle"><input type="checkbox" id="fi-all"><span>${esc(t("다른 파일도 가져오기"))} (${xfN(p.other_files)}, ${fmtSize(p.other_bytes || 0)})<br><small>${esc(other)}</small></span></label>` : ""}
      <p class="body-text sub">${esc(t("이름은 파일 이름, 추가한 날짜는 파일을 고친 날짜가 됩니다. 같은 파일이 이미 있으면 새로 넣지 않고 폴더만 더합니다"))}</p>
      <div class="actions"><button class="btn st" id="fi-no">${t("취소")}</button><button class="btn primary st" id="fi-go" ${p.files || p.other_files ? "" : "disabled"}>${t("가져오기")}</button></div></div>`,
  () => { if (XF.sheet === sh) XF.sheet = null; }, { cls: "dlg", label: t("미디어 폴더 가져오기") });
  sh.id = "folder-import";
  XF.sheet = sh;
  $("#fi-no", sh).onclick = () => closeTop();
  $("#fi-go", sh).onclick = () => xfImportRun("import", t("미디어 폴더 가져오기"), () => DS.folderImport(path, { all_files: !!($("#fi-all", sh) || {}).checked }));
}

async function xfImportRun(kind, label, run) {
  xfStart(kind, label);
  let out = null, err = null;
  try { out = await run(); } catch (e) { err = e; }
  xfEnd();
  if (err) return toast(err.message, "err");
  setTimeout(() => xfImportResult(label, out), 280);
}

/** What an import did (the shape of the Eagle import's result). */
function xfImportResult(label, o) {
  const title = o.stopped ? t("가져오기가 중단되었습니다") : o.cancelled ? t("가져오기를 멈췄습니다") : t("가져오기를 마쳤습니다");
  const extra = [o.bookmarks ? t("북마크 {0}", xfN(o.bookmarks)) : "", o.trashed ? t("휴지통 {0}", xfN(o.trashed)) : ""].filter(Boolean).join(" · ");
  const skipped = [o.skipped_deleted ? t("휴지통 항목 {0}", xfN(o.skipped_deleted)) : "", o.skipped_protected ? t("잠긴 폴더 안 {0}", xfN(o.skipped_protected)) : ""].filter(Boolean).join(" · ");
  const prot = (o.protected || []).map((f) => `<div class="row"><span class="lbl">${ico("folder")} ${esc(f.name)}</span><button class="btn sm st" data-xflock="${esc(f.id)}">${t("비밀번호 걸기…")}</button></div>`).join("");
  const sh = openSheet(`<div class="dialog xf" id="xf-iresult">
      <span class="dlg-ic">${ico(o.stopped ? "alert" : "check")}</span><h3>${esc(title)}</h3>
      ${o.stopped ? `<p class="notice danger">${esc(o.stopped)}</p>` : ""}
      <div class="group">
        ${xfRow(t("새로 추가"), xfN(o.added) + (extra ? ` (${extra})` : ""), "xf-added")}
        ${o.merged ? xfRow(t("이미 있던 같은 파일에 정보만 합침"), xfN(o.merged), "xf-merged") : ""}
        ${o.unchanged ? xfRow(t("이미 가져온 항목"), xfN(o.unchanged), "xf-unchanged") : ""}
        ${skipped ? xfRow(t("건너뜀"), skipped, "xf-skipped") : ""}
        ${xfRow(t("폴더"), t("새로 {0} · 있던 폴더 {1}", xfN(o.folders_created), xfN(o.folders_reused)))}
        ${o.failed ? xfRow(t("가져오지 못한 항목"), xfN(o.failed), "xf-failed") : ""}
        ${xfRow(t("걸린 시간"), t("{0}초", (o.seconds || 0).toFixed(1)))}
      </div>
      ${o.failed ? `<details class="body-text sub"><summary>${esc(t("가져오지 못한 것"))}</summary><p class="mono">${(o.failures || []).map((f) => esc(f.id)).join(" ")}${o.failed > (o.failures || []).length ? " …" : ""}</p></details>` : ""}
      ${(o.wrong_password || []).length ? `<p class="notice warn" id="xf-wrongpw">${esc(t("비밀번호가 맞지 않아 넣지 않은 잠긴 폴더: {0}", o.wrong_password.join(", ")))}</p>` : ""}
      ${(o.locked_closed || []).length > (o.wrong_password || []).length ? `<p class="body-text sub" id="xf-closed">${esc(t("비밀번호를 넣지 않은 잠긴 폴더의 항목은 넣지 않았습니다. 모두 필요하면 '새 스크랩북으로 열기'를 쓰세요"))}</p>` : ""}
      ${prot ? `<p class="notice warn" id="xf-protwarn">${esc(t("잠금이 풀린 채 들어온 폴더 {0}개: 이 스크랩북에서 폴더 비밀번호를 다시 거세요", (o.protected || []).length))}</p><div class="group">${prot}</div>` : ""}
      ${o.cancelled || o.stopped ? `<p class="body-text sub">${esc(t("다시 가져오면 멈춘 곳부터 이어서 가져옵니다"))}</p>` : ""}
      <div class="actions"><button class="btn primary st" id="xf-done">${t("닫기")}</button></div></div>`, null, { cls: "dlg", label: title });
  sh.id = "import-result";
  $("#xf-done", sh).onclick = () => closeTop();
  sh.querySelectorAll("[data-xflock]").forEach((b) => (b.onclick = () => { const id = b.dataset.xflock; closeTop(); setTimeout(() => openLockFolder(id), 50); }));
}

// ---------------------------------------------------- import: a Gleanash archive
/** Pick a `.gleanash` file. */
async function xfPickArchive() {
  const files = await DS.pickFiles(t("Gleanash 아카이브"), { name: t("Gleanash 아카이브"), exts: ["gleanash"] });
  return files[0] || "";
}

async function archiveImportStart() {
  if (!transferOn()) return;
  if (XF.running) return xfShowProgress();
  const path = await xfPickArchive();
  if (!path) return;
  let probe = null, password = "", head;
  try { head = await DS.archiveHead(path); } catch (e) { return toast(e.message, "err"); }
  if (head.kind === "plain") {
    // No password: the file is read as it is.
    try { probe = await DS.archiveProbe(path, ""); } catch (e) { return toast(e.message, "err"); }
    return archiveImportSheet(path, "", probe);
  }
  const pw = await askText({
    title: t("아카이브 비밀번호"), body: head.kind === "legacy" ? t("아카이브를 내보낸 때의 스크랩북 비밀번호를 넣으세요") : t("이 아카이브를 내보낼 때 정한 비밀번호를 넣으세요"), password: true, autocomplete: "current-password", icon: "key", ok: t("열기"), busy: t("암호 키 만드는 중…"),
    check: async (v) => {
      try { probe = await DS.archiveProbe(path, v); password = v; return ""; } catch (e) { return e.code === "wrong_password" ? t("비밀번호가 틀렸습니다") : e.message; }
    },
  });
  if (!pw || !probe) return;
  archiveImportSheet(path, password, probe);
}

function archiveImportSheet(path, password, p) {
  const locked = (p.locked || []).map((f) => `<label class="row"><span class="lbl">${ico("lock")} ${esc(f.name)}</span><input type="password" data-xfpw="${esc(f.id)}" placeholder="${t("폴더 비밀번호 (모르면 비워 두기)")}" aria-label="${esc(t("'{0}' 폴더의 비밀번호", f.name))}" autocomplete="off"></label>`).join("");
  const sh = openSheet(`<div class="dialog xf" id="ai-sheet">
      <span class="dlg-ic">${ico("lock")}</span><h3>${t("Gleanash 아카이브 가져오기")}</h3>
      <p class="body-text">${esc(t("'{0}' 아카이브", p.name || ""))}</p>
      <div class="group" id="ai-sum">
        ${xfRow(t("항목"), xfN(p.items), "ai-items")}
        ${xfRow(t("폴더"), xfN(p.folders))}
        ${xfRow(t("크기"), fmtSize(p.bytes || 0))}
        ${p.already ? xfRow(t("이미 가져온 항목"), xfN(p.already), "ai-already") : ""}
        ${p.same_library ? `<div class="row" id="ai-same"><span class="lbl">${esc(t("이 스크랩북의 아카이브입니다. 이미 있는 항목은 새로 넣지 않습니다"))}</span></div>` : ""}
      </div>
      ${p.trashed ? `<label class="dlg-toggle"><input type="checkbox" id="ai-deleted"><span>${esc(t("휴지통 항목도 넣기"))} (${xfN(p.trashed)})<br><small>${esc(t("아카이브의 휴지통 항목은 이 스크랩북의 휴지통으로 갑니다"))}</small></span></label>` : ""}
      ${locked ? `<p class="notice warn" id="ai-locked">${esc(t("잠긴 폴더 {0}개 (항목 {1}개): 비밀번호를 넣은 폴더만 보통 폴더로 들어옵니다. 들어온 뒤 다시 잠그세요", (p.locked || []).length, xfN(p.locked_items)))}</p><div class="group d-fields">${locked}</div>` : ""}
      <p class="body-text sub">${esc(t("항목은 이 스크랩북의 비밀번호로 다시 암호화되어 새 항목으로 들어옵니다. 아카이브를 통째로 새 스크랩북으로 열려면 '새 스크랩북으로 열기'를 고르세요"))}</p>
      <div class="actions"><button class="btn st" id="ai-new">${t("새 스크랩북으로 열기…")}</button><button class="btn st" id="ai-no">${t("취소")}</button><button class="btn primary st" id="ai-go">${t("이 스크랩북에 넣기")}</button></div></div>`,
  () => { if (XF.sheet === sh) XF.sheet = null; }, { cls: "dlg", label: t("Gleanash 아카이브 가져오기") });
  sh.id = "archive-import";
  XF.sheet = sh;
  $("#ai-no", sh).onclick = () => closeTop();
  $("#ai-new", sh).onclick = async () => {
    closeAll(); // a new library: the settings below it goes too
    try { await DS.closeLib(); } catch (e) { return toast(e.message, "err"); }
    DK.pickAr = path;
    DK.arKind = p.kind || "";
    DK.pick = "";
    setTimeout(() => showDeskStart({ mode: "archive" }), 50);
  };
  $("#ai-go", sh).onclick = () => {
    const passwords = {};
    sh.querySelectorAll("[data-xfpw]").forEach((i) => { if (i.value) passwords[i.dataset.xfpw] = i.value; });
    const opts = { include_deleted: !!($("#ai-deleted", sh) || {}).checked, passwords };
    xfImportRun("import", t("Gleanash 아카이브 가져오기"), () => DS.archiveImport(path, password, opts));
  };
}
