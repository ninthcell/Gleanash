// ------------------------------------------------------------------ importing an Eagle library (the desktop only)
// "Eagle 라이브러리 가져오기": the folder picked in the shell's dialog, a
// summary of what it holds with the two choices (deleted items, folders that
// had a password in Eagle), the import with its progress and a stop button,
// then what was done and what was not. The dispatcher does the work
// (`eagle_probe`, `eagle_import`, `eagle_cancel`, events `import`).
const EAG = { running: false, sheet: null, path: "", last: null };

/** The desktop shell only (its data source has `caps.eagle`); never the phone or the browser. */
function eagleOn() { return DESK() && !!(DS.caps && DS.caps.eagle); }

/** Pick an Eagle `.library` folder and show what an import would bring. */
async function eagleImportStart() {
  if (!eagleOn()) return;
  if (EAG.running) return eagleShowProgress();
  const path = await DS.pickFolder(t("Eagle 라이브러리 폴더 (.library)"));
  if (path) eagleProbe(path);
}

async function eagleProbe(path) {
  showProgress(t("Eagle 라이브러리를 살펴보는 중…"));
  let p;
  try { p = await DS.eagleProbe(path); } catch (e) { showProgress(""); return toast(e.message, "err"); } finally { showProgress(""); }
  EAG.path = path;
  const n = (x) => Number(x || 0).toLocaleString();
  const row = (label, value, id = "") => `<div class="row" ${id ? `id="${id}"` : ""}><span class="lbl">${esc(label)}</span><span class="v">${esc(value)}</span></div>`;
  const kinds = [[p.images, t("그림")], [p.videos, t("동영상")], [p.bookmarks, t("북마크")], [p.other, t("기타")]].filter(([c]) => c).map(([c, l]) => `${l} ${n(c)}`).join(" · ");
  const bad = (p.unreadable || 0) + (p.missing || 0);
  const sh = openSheet(`<div class="dialog eagle">
      <span class="dlg-ic">${ico("download")}</span><h3>${t("Eagle 라이브러리 가져오기")}</h3>
      <p class="body-text">${esc(t("'{0}'의 항목을 이 스크랩북에 암호화해서 추가합니다. Eagle 폴더는 읽기만 하고 바꾸지 않습니다", p.name))}</p>
      <div class="group" id="eg-sum">
        ${row(t("항목"), `${n(p.items)}${kinds ? " (" + kinds + ")" : ""}`)}
        ${row(t("폴더"), n(p.folders))}
        ${row(t("크기"), fmtSize(p.bytes || 0))}
        ${p.already ? row(t("이미 가져온 항목"), n(p.already), "eg-already") : ""}
        ${bad ? row(t("읽을 수 없는 항목"), n(bad), "eg-bad") : ""}
      </div>
      ${p.deleted ? `<label class="dlg-toggle"><input type="checkbox" id="eg-deleted"><span>${esc(t("휴지통 항목도 가져오기"))} (${n(p.deleted)})<br><small>${esc(t("Eagle의 휴지통에 있던 항목은 이 스크랩북의 휴지통으로 갑니다"))}</small></span></label>` : ""}
      ${p.protected.length ? `<p class="notice warn" id="eg-prot">${esc(t("Eagle에서 암호가 걸려 있던 폴더 {0}개: {1}", p.protected.length, p.protected.join(", ")))}<br><small>${esc(t("Eagle의 폴더 암호는 암호화가 아닙니다. 보통 폴더로 가져오니, 가져온 뒤 Gleanash에서 폴더 암호를 다시 설정하세요"))}</small></p>
        <label class="dlg-toggle"><input type="checkbox" id="eg-skipprot"><span>${esc(t("암호가 걸려 있던 폴더와 그 안의 항목은 가져오지 않기"))}</span></label>` : ""}
      <p class="body-text sub" id="eg-not">${esc(eagleNotImported(p.not_imported))}</p>
      <div class="actions"><button class="btn st" id="eg-no">${t("취소")}</button><button class="btn primary st" id="eg-go">${t("가져오기")}</button></div></div>`,
  () => { if (EAG.sheet === sh) EAG.sheet = null; }, { cls: "dlg", label: t("Eagle 라이브러리 가져오기") });
  sh.id = "eagle-sheet";
  EAG.sheet = sh;
  $("#eg-no", sh).onclick = () => closeTop();
  $("#eg-go", sh).onclick = () => {
    const opts = { include_deleted: !!($("#eg-deleted", sh) || {}).checked, skip_protected: !!($("#eg-skipprot", sh) || {}).checked };
    eagleRun(path, opts);
  };
  setTimeout(() => { const b = $("#eg-go", sh); if (b) b.focus({ preventScroll: true }); }, 50);
}

/** What an import leaves out, said in the summary and in the result. */
function eagleNotImported(ni = {}) {
  const parts = [[ni.smart_folders, t("스마트 폴더")], [ni.saved_filters, t("저장된 필터")], [ni.tag_groups, t("태그 그룹")], [ni.quick_access, t("빠른 접근")],
    [ni.folder_descriptions, t("폴더 설명")], [ni.folder_tags, t("폴더의 자동 태그")], [ni.comments, t("댓글과 영역 표시")]]
    .filter(([c]) => c).map(([c, l]) => `${l} ${Number(c).toLocaleString()}`);
  parts.push(t("색상 팔레트와 Eagle의 썸네일 (Gleanash가 새로 만듭니다)"));
  return t("가져오지 않는 것: {0}", parts.join(", "));
}

/** The sheet's body while importing. */
function eagleProgressHtml(ev) {
  const pct = ev && ev.total ? Math.round((100 * ev.done) / ev.total) : 0;
  const head = !ev || ev.phase === "folders" ? t("폴더를 만드는 중…") : t("가져오는 중… {0}/{1}", ev.done.toLocaleString(), ev.total.toLocaleString());
  const counts = ev ? t("추가 {0} · 이미 있음 {1} · 건너뜀 {2} · 실패 {3}", ev.added, ev.merged, ev.skipped, ev.failed) : "";
  return `<span class="dlg-ic">${ico("download")}</span><h3>${t("Eagle 라이브러리 가져오기")}</h3>
    <p class="body-text" id="eg-phase">${esc(head)}</p><div class="progress" aria-hidden="true"><div id="eg-bar" style="width:${pct}%"></div></div>
    <p class="body-text sub" id="eg-counts">${esc(counts)}</p>
    <p class="body-text sub">${esc(t("창을 닫아도 가져오기는 계속됩니다. 멈춘 뒤 다시 가져오면 멈춘 곳부터 이어집니다"))}</p>
    <div class="actions"><button class="btn st" id="eg-hide">${t("닫기")}</button><button class="btn danger st" id="eg-stop">${t("가져오기 멈추기")}</button></div>`;
}

function eagleBindProgress(sh) {
  $("#eg-hide", sh).onclick = () => closeTop();
  $("#eg-stop", sh).onclick = () => { $("#eg-stop", sh).disabled = true; DS.eagleCancel().catch((e) => toast(e.message, "err")); };
}

/** Show the running import again (from the menu while it runs). */
function eagleShowProgress() {
  if (EAG.sheet) return;
  const sh = openSheet(`<div class="dialog eagle" id="eg-body">${eagleProgressHtml(EAG.last)}</div>`, () => { if (EAG.sheet === sh) EAG.sheet = null; }, { cls: "dlg", label: t("Eagle 라이브러리 가져오기") });
  sh.id = "eagle-sheet";
  EAG.sheet = sh;
  eagleBindProgress(sh);
}

async function eagleRun(path, opts) {
  EAG.running = true;
  EAG.last = null;
  closeAll(); // the summary and the hub below are done: the progress dialog is the only layer, at depth 1
  EAG.sheet = null;
  eagleShowProgress();
  let out = null, err = null;
  try { out = await DS.eagleImport(path, opts); } catch (e) { err = e; }
  EAG.running = false;
  showProgress("");
  if (EAG.sheet) closeLayer(EAG.sheet);
  if (err) return toast(err.message, "err");
  setTimeout(() => eagleResult(out), 280);
}

/** An `import` event: the sheet if open, else the progress line at the bottom. */
function eagleEvent(ev) {
  EAG.last = ev;
  if (!EAG.running) return;
  const sh = EAG.sheet;
  if (sh && $("#eg-phase", sh)) {
    $("#eg-phase", sh).textContent = ev.phase === "folders" ? t("폴더를 만드는 중…") : t("가져오는 중… {0}/{1}", ev.done.toLocaleString(), ev.total.toLocaleString());
    $("#eg-bar", sh).style.width = (ev.total ? Math.round((100 * ev.done) / ev.total) : 0) + "%";
    $("#eg-counts", sh).textContent = t("추가 {0} · 이미 있음 {1} · 건너뜀 {2} · 실패 {3}", ev.added, ev.merged, ev.skipped, ev.failed);
    showProgress("");
  } else if (ev.phase !== "done") {
    showProgress(t("Eagle 가져오기 {0}/{1}", ev.done.toLocaleString(), ev.total.toLocaleString()));
  }
}

/** What was done, what was not, and what to do about protected folders. */
function eagleResult(o) {
  const n = (x) => Number(x || 0).toLocaleString();
  const row = (label, value, id = "") => `<div class="row" ${id ? `id="${id}"` : ""}><span class="lbl">${esc(label)}</span><span class="v">${esc(value)}</span></div>`;
  const title = o.stopped ? t("가져오기가 중단되었습니다") : o.cancelled ? t("가져오기를 멈췄습니다") : t("가져오기를 마쳤습니다");
  const extra = [o.bookmarks ? t("북마크 {0}", n(o.bookmarks)) : "", o.trashed ? t("휴지통 {0}", n(o.trashed)) : ""].filter(Boolean).join(" · ");
  const skipped = [o.skipped_deleted ? t("휴지통 항목 {0}", n(o.skipped_deleted)) : "", o.skipped_protected ? t("암호 폴더 안 {0}", n(o.skipped_protected)) : ""].filter(Boolean).join(" · ");
  const prot = (o.protected || []).map((f) => `<div class="row"><span class="lbl">${ico("folder")} ${esc(f.name)}</span><button class="btn sm st" data-eglock="${esc(f.id)}">${t("비밀번호 걸기…")}</button></div>`).join("");
  const sh = openSheet(`<div class="dialog eagle" id="eg-result">
      <span class="dlg-ic">${ico(o.stopped ? "alert" : "check")}</span><h3>${esc(title)}</h3>
      ${o.stopped ? `<p class="notice danger">${esc(o.stopped)}</p>` : ""}
      <div class="group">
        ${row(t("새로 추가"), n(o.added) + (extra ? ` (${extra})` : ""), "eg-added")}
        ${o.merged ? row(t("이미 있던 같은 파일에 정보만 합침"), n(o.merged), "eg-merged") : ""}
        ${o.unchanged ? row(t("이미 가져온 항목"), n(o.unchanged), "eg-unchanged") : ""}
        ${skipped ? row(t("건너뜀"), skipped, "eg-skipped") : ""}
        ${row(t("폴더"), t("새로 {0} · 있던 폴더 {1}", n(o.folders_created), n(o.folders_reused)))}
        ${o.failed ? row(t("가져오지 못한 항목"), n(o.failed), "eg-failed") : ""}
        ${row(t("걸린 시간"), t("{0}초", (o.seconds || 0).toFixed(1)))}
      </div>
      ${o.failed ? `<details class="body-text sub"><summary>${esc(t("Eagle 항목 id (메타데이터를 읽을 수 없거나 원본 파일이 없음)"))}</summary><p class="mono">${(o.failures || []).map((f) => esc(f.id)).join(" ")}${o.failed > (o.failures || []).length ? " …" : ""}</p></details>` : ""}
      ${prot ? `<p class="notice warn" id="eg-protwarn">${esc(t("Eagle에서 암호가 걸려 있던 폴더 {0}개: Gleanash에서 폴더 암호를 다시 설정하세요", (o.protected || []).length))}</p><div class="group">${prot}</div>` : ""}
      ${o.cancelled || o.stopped ? `<p class="body-text sub">${esc(t("다시 가져오면 멈춘 곳부터 이어서 가져옵니다"))}</p>` : ""}
      <p class="body-text sub">${esc(eagleNotImported(o.not_imported))}</p>
      <div class="actions"><button class="btn primary st" id="eg-done">${t("닫기")}</button></div></div>`, null, { cls: "dlg", label: title });
  sh.id = "eagle-result";
  $("#eg-done", sh).onclick = () => closeTop();
  sh.querySelectorAll("[data-eglock]").forEach((b) => (b.onclick = () => { const id = b.dataset.eglock; closeTop(); setTimeout(() => openLockFolder(id), 50); }));
}
