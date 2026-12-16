// ------------------------------------------------------------------ restoring to a dated copy, a new scrapbook from a backup, moving to a new scrapbook
// (The backup screen is 7c-backup.js, the start screen 7-desktop.js.)
// "이 날짜로 되돌리기": the preview of `restore_plan`, the job `restore_to` (events `restore`) and the originals step `fill_originals`;
// "백업으로 새 스크랩북 만들기": `backup_probe` (the backup folder opened with its password, no scrapbook open), then
// `new_library_from_backup` (events `import`); "새 스크랩북으로 옮기기": `move_to_new_library_probe` and `move_to_new_library`.
// The dispatcher does the work; everything goes through DS (caps.backup: the desktop's data source only).
const RS = {
  sheet: null,
  /** A restore, a fill or a move is running: its dialog stays until it ends. */
  running: false,
  /** `backup_probe` of the backup folder and password on the start screen; null until they open. */
  probe: null,
  /** What the new scrapbook was made of, for the sheet that follows (a promise of the dispatcher's answer). */
  pending: null,
};

const rsN = (x) => Number(x || 0).toLocaleString();
const rsRow = (label, value, id = "") => `<div class="row" ${id ? `id="${id}"` : ""}><span class="lbl">${esc(label)}</span><span class="v">${esc(value)}</span></div>`;
/** The desktop shell only (its data source has `caps.backup`). */
const newLibOn = () => DESK() && !!(DS.caps && DS.caps.backup);

// ---------------------------------------------------- "이 날짜로 되돌리기" (from the dated copies of the backup screen)
/** What the progress line of a restore says, by the phase of its `restore` event. */
function restorePhaseText(ev) {
  const x = ev || {};
  switch (x.phase) {
    case "backup": return t("먼저 지금 상태를 백업하는 중…");
    case "records": return t("항목을 되돌리는 중… {0}/{1}", rsN(x.done), rsN(x.total));
    case "originals": return t("원본을 채우는 중… {0}/{1}", rsN(x.done), rsN(x.total));
    case "previews": return t("미리보기를 채우는 중… {0}/{1}", rsN(x.done), rsN(x.total));
    default: return t("되돌리는 중…");
  }
}

/**
 * The dialog of one dated copy: the plan (what would change), the password when this device does not hold the copy's key,
 * the device that has to be disconnected first, then the run with its progress and the result. `백업에서 원본 채우기` is in
 * the same dialog: it puts back the originals this device lacks and writes no record.
 */
async function openRestoreDialog(day) {
  if (!newLibOn() || (RS.sheet && RS.sheet.isConnected)) return;
  let pw = "", stage = "loading", off = null;
  const sh = openSheet(`<div class="dialog restore" id="rt-body"><div class="spinner"></div></div>`,
    () => { if (off) off(); if (RS.sheet === sh) RS.sheet = null; },
    { cls: "dlg", label: t("이 날짜로 되돌리기"), swallow: () => RS.running,
      // Back from the device list: the plan again (the device may be disconnected now).
      onTop: () => { if ((stage === "plan" || stage === "blocked") && !RS.running) plan(); } });
  sh.id = "restore-dialog";
  RS.sheet = sh;
  const put = (html) => { const b = $("#rt-body", sh); if (b) b.innerHTML = html; };
  const live = () => sh.isConnected;
  const head = (icon, title) => `<span class="dlg-ic">${ico(icon)}</span><h3>${esc(title)}</h3>`;
  const closeBtn = `<button class="btn st" id="rt-close">${t("닫기")}</button>`;
  const bindClose = () => { const b = $("#rt-close", sh); if (b) b.onclick = () => closeTop(); };

  const fail = (msg) => {
    stage = "fail";
    put(`${head("alert", t("되돌릴 수 없습니다"))}<p class="notice danger" id="rt-fail" role="alert">${esc(msg)}</p><div class="actions">${closeBtn}</div>`);
    bindClose();
  };
  const askPassword = (wrong) => {
    stage = "password";
    put(`${head("key", t("스크랩북 비밀번호"))}
      <p class="body-text">${esc(t("이 날짜의 사본을 열려면 스크랩북 비밀번호가 필요합니다"))}</p>
      <input type="password" id="rt-pw" placeholder="${t("스크랩북 비밀번호")}" aria-label="${t("스크랩북 비밀번호")}" autocomplete="current-password">
      <div class="err" id="rt-err" role="alert">${wrong ? esc(t("비밀번호가 틀렸습니다")) : ""}</div>
      <div class="actions">${closeBtn}<button class="btn primary st" id="rt-pw-ok">${t("열기")}</button></div>`);
    bindClose();
    const go = () => { const v = $("#rt-pw", sh).value; if (!v) return $("#rt-pw", sh).focus(); pw = v; plan(); };
    $("#rt-pw-ok", sh).onclick = go;
    $("#rt-pw", sh).onkeydown = (e) => { if (e.key === "Enter" && !e.isComposing) go(); };
    setTimeout(() => { const f = $("#rt-pw", sh); if (f) f.focus(); }, 50);
  };

  const plan = async () => {
    stage = "loading";
    put(`<div class="spinner"></div>`);
    let p;
    try { p = await DS.restorePlan(day, pw); } catch (e) {
      if (!live()) return;
      if (e.code === "password_needed" || e.code === "wrong_password") return askPassword(e.code === "wrong_password");
      return fail(e.message);
    }
    if (live()) drawPlan(p);
  };

  const drawPlan = (p) => {
    const todo = (p.revert || 0) + (p.revive || 0), b = p.blocked;
    stage = b ? "blocked" : "plan";
    const rows = [rsRow(t("되돌릴 항목"), rsN(p.revert), "rt-revert"), rsRow(t("다시 살릴 항목"), rsN(p.revive), "rt-revive"), rsRow(t("그대로 둘 항목 (그 날짜 뒤 새로 생김)"), rsN(p.newer_kept), "rt-kept")];
    if (p.originals_missing) rows.push(rsRow(t("원본을 찾지 못한 항목"), rsN(p.originals_missing), "rt-omiss"));
    if (p.locked_skipped) rows.push(rsRow(t("잠겨서 건너뛸 항목"), rsN(p.locked_skipped), "rt-locked"));
    if (p.unreadable) rows.push(rsRow(t("열 수 없는 항목"), rsN(p.unreadable), "rt-unread"));
    let note;
    if (b) {
      const names = (b.devices || []).map((d) => d.name || t("다른 기기")).join(", ");
      note = `<div class="notice danger" id="rt-blocked" role="alert">${ico("alert")}<div>${esc(b.text)}${names ? `<br><small>${esc(t("먼저 연결을 끊을 기기: {0}", names))}</small>` : ""}
        ${b.reason === "member" ? `<div class="actions"><button class="btn sm st" id="rt-devices">${ico("devices")}${t("기기 목록")}</button></div>` : ""}</div></div>`;
    } else if (todo > 0) {
      note = `<div class="notice warn" id="rt-warn" role="status">${ico("alert")}<div><b>${esc(t("그 날짜 뒤 이 항목들에 한 편집도 사라집니다"))}</b><br><small>${esc(t("되돌리기 직전의 상태는 먼저 백업해 두므로, 내일부터 그 사본으로 다시 되돌릴 수 있습니다"))}</small></div></div>`;
    } else {
      note = `<div class="notice ok" id="rt-same" role="status">${ico("check")}<div>${esc(t("이 날짜의 사본과 다른 항목이 없습니다"))}</div></div>`;
    }
    put(`${head("restore", t("이 날짜로 되돌리기"))}
      <p class="body-text" id="rt-day">${esc(t("{0}의 사본 내용으로 스크랩북을 되돌립니다. 다른 기기에도 동기화로 전해집니다", day))}</p>
      <div class="group" id="rt-sum">${rows.join("")}</div>
      ${note}
      <div class="rt-fill"><button class="btn sm st" id="rt-fill">${ico("download")}${t("백업에서 원본 채우기")}</button>
        <small>${esc(t("이 기기에 없는 원본만 백업 폴더에서 채웁니다. 항목은 바꾸지 않습니다"))}</small></div>
      <div class="actions">${closeBtn}<button class="btn danger st" id="rt-go" ${b || !todo ? "disabled" : ""}>${t("되돌리기")}</button></div>`);
    bindClose();
    const dv = $("#rt-devices", sh);
    if (dv) dv.onclick = () => openDevices();
    $("#rt-fill", sh).onclick = () => run("fill");
    $("#rt-go", sh).onclick = () => run("restore");
  };

  // The run: the progress dialog (it cannot be closed; 멈추기 stops between two batches), then the result.
  const run = async (what) => {
    RS.running = true;
    stage = "running";
    const title = what === "fill" ? t("원본을 채우는 중") : t("되돌리는 중");
    put(`${head("restore", title)}<p class="body-text" id="rt-phase">${esc(what === "fill" ? t("원본을 채우는 중…") : restorePhaseText(null))}</p>
      <div class="progress" aria-hidden="true"><div id="rt-bar" style="width:0"></div></div>
      <p class="body-text sub">${esc(t("끝날 때까지 이 창을 닫을 수 없습니다. 멈추면 쓴 것은 남고, 같은 날짜로 다시 하면 이어서 합니다"))}</p>
      <div class="actions"><button class="btn danger st" id="rt-stop">${t("멈추기")}</button></div>`);
    $("#rt-stop", sh).onclick = () => { $("#rt-stop", sh).disabled = true; DS.importCancel().catch((e) => toast(e.message, "err")); };
    off = DS.on((ev) => {
      if (ev.t !== "restore" || !live() || !$("#rt-phase", sh)) return;
      $("#rt-phase", sh).textContent = restorePhaseText(ev);
      $("#rt-bar", sh).style.width = (ev.total ? Math.round((100 * ev.done) / ev.total) : 0) + "%";
    });
    let res = null, err = null;
    try { res = what === "fill" ? await DS.fillOriginals() : await DS.restoreTo(day, pw); } catch (e) { err = e; }
    RS.running = false;
    if (off) { off(); off = null; }
    if (BK.sheet && BK.sheet.isConnected) renderBackup();
    if (!live()) return err ? toast(err.message, "err") : toast(res.text, "ok");
    if (err) {
      // Blocked after the state before was saved, or a failed step: say it, and let the person look again.
      stage = "fail";
      put(`${head("alert", t("되돌리지 못했습니다"))}<p class="notice danger" id="rt-fail" role="alert">${esc(err.message)}</p>
        <div class="actions">${closeBtn}<button class="btn st" id="rt-again">${t("다시 확인")}</button></div>`);
      bindClose();
      $("#rt-again", sh).onclick = () => plan();
      return;
    }
    what === "fill" ? drawFilled(res) : drawDone(res);
  };

  const drawDone = (r) => {
    stage = "done";
    const rows = [rsRow(t("되돌린 항목"), rsN(r.reverted), "rt-r-reverted"), rsRow(t("다시 살린 항목"), rsN(r.revived), "rt-r-revived"), rsRow(t("채운 원본"), rsN(r.originals_filled), "rt-r-filled")];
    if (r.originals_missing) rows.push(rsRow(t("원본을 찾지 못한 항목"), rsN(r.originals_missing), "rt-r-omiss"));
    if (r.locked_skipped) rows.push(rsRow(t("잠겨서 건너뛴 항목"), rsN(r.locked_skipped)));
    if (r.unreadable) rows.push(rsRow(t("열 수 없는 항목"), rsN(r.unreadable)));
    put(`${head(r.cancelled ? "alert" : "check", r.cancelled ? t("되돌리기를 멈췄습니다") : t("되돌렸습니다"))}
      <p class="body-text" id="rt-text">${esc(r.text)}</p>
      <div class="group" id="rt-result">${rows.join("")}</div>
      ${r.cancelled ? `<p class="body-text sub">${esc(t("쓴 것은 남아 있습니다. 같은 날짜로 다시 되돌리면 이어서 합니다"))}</p>` : ""}
      ${r.before ? `<p class="body-text sub" id="rt-before">${esc(t("되돌리기 직전의 상태는 {0}의 사본으로 90일 동안 남겨 두었습니다. 내일부터 그 사본으로 되돌릴 수 있습니다", r.before))}</p>` : ""}
      ${!r.cancelled && (r.reverted || r.revived) ? `<p class="body-text sub">${esc(t("다른 기기가 동기화를 마친 뒤 이 날짜로 되돌리기를 한 번 더 열어, 남은 항목이 없는지 확인하세요"))}</p>` : ""}
      <div class="actions"><button class="btn primary st" id="rt-close">${t("닫기")}</button></div>`);
    bindClose();
  };

  const drawFilled = (r) => {
    stage = "done";
    put(`${head(r.cancelled ? "alert" : "check", r.cancelled ? t("원본 채우기를 멈췄습니다") : t("원본을 채웠습니다"))}
      <p class="body-text" id="rt-text">${esc(r.text)}</p>
      <div class="group" id="rt-result">${rsRow(t("채운 원본"), rsN(r.filled), "rt-r-filled")}${rsRow(t("백업에도 없는 원본"), rsN(r.missing), "rt-r-omiss")}</div>
      <div class="actions"><button class="btn primary st" id="rt-close">${t("닫기")}</button></div>`);
    bindClose();
  };

  plan();
}

// ---------------------------------------------------- "백업으로 새 스크랩북 만들기" (the start screen's `restore` mode, 7-desktop.js)
/** The step after the backup opened: what it holds, the day to start from, the empty folder and the new password (hidden until then). */
function restoreStartHtml(folderRow, remember) {
  return `<div id="rs-st2" hidden>
      <div class="group" id="rs-sum"></div>
      <label class="d-day" id="rs-dayrow" hidden><span>${t("만들 때 쓸 날짜의 사본")}</span><select id="rs-day" class="field-select"></select></label>
      <p class="note-line" id="rs-legacy" hidden>${t("이전 형식의 백업이라 날짜별 사본이 없습니다. 백업한 때의 내용으로 만듭니다")}</p>
      ${folderRow(t("새 스크랩북을 둘 빈 폴더…"))}
      <p class="note-line d-free" id="d-free" hidden></p>
      <div class="group"><input type="password" id="rs-npw" placeholder="${t("새 스크랩북 비밀번호 (비우면 같은 비밀번호)")}" aria-label="${t("새 스크랩북 비밀번호 (비우면 같은 비밀번호)")}" autocomplete="new-password"></div>${remember}
      <p class="note-line" id="rs-note">${t("다른 기기는 새 스크랩북에 기기 추가로 다시 연결하세요. 옛 스크랩북의 기기는 새 스크랩북을 보지 못합니다")}</p>
    </div>`;
}

/** The backup folder or its password changed: the step after them is asked for again. */
function rsReset() {
  RS.probe = null;
  const st2 = $("#rs-st2");
  if (st2) st2.hidden = true;
  const lb = $("#lb");
  if (lb && !lb.disabled) lb.textContent = t("백업 열기");
}

/** What the chosen copy holds: all of it for the copy the password opened, the count of documents for another one. */
function rsSummary(p, day) {
  const pr = p.probe || {};
  const g = (p.gens || []).find((x) => x.day === day);
  const rows = [rsRow(t("스크랩북 이름"), p.name || "", "rs-name")];
  if (p.legacy || day === p.opened) {
    rows.push(rsRow(t("항목"), rsN(pr.items), "rs-items"), rsRow(t("폴더"), rsN(pr.folders)));
    if (pr.originals) rows.push(rsRow(t("원본"), `${rsN(pr.originals_here)}/${rsN(pr.originals)}`, "rs-orig"));
    if (pr.originals_missing) rows.push(rsRow(t("원본이 백업에 없는 항목"), rsN(pr.originals_missing), "rs-omiss"));
    if (pr.bytes) rows.push(rsRow(t("필요한 공간"), fmtSize(pr.bytes)));
    if (pr.skipped) rows.push(rsRow(t("열 수 없는 항목"), rsN(pr.skipped)));
  } else if (g) rows.push(rsRow(t("기록"), rsN(g.docs), "rs-items"));
  return rows.join("");
}

/** Open the backup (step 1): the folder and the password it opens with; then the rest of the form is shown. */
async function rsOpen(pw, busy, err) {
  const label = t("백업 열기");
  busy(true, t("백업을 여는 중…"));
  let p;
  const folder = DK.pickBk;
  try { p = await DS.backupProbe(folder, pw); } catch (ex) {
    busy(false, label);
    return err(ex.code === "wrong_password" ? t("비밀번호가 틀렸습니다") : ex.message);
  }
  if (folder !== DK.pickBk || !$("#rs-st2")) return busy(false, label); // another folder was chosen meanwhile
  RS.probe = p;
  const sel = $("#rs-day");
  sel.innerHTML = (p.gens || []).map((g) => `<option value="${esc(g.day)}">${esc(`${g.day} · ${t("기록 {0}개", rsN(g.docs))}${g.day === p.opened ? ` · ${t("가장 새것")}` : ""}`)}</option>`).join("");
  sel.value = p.opened || "";
  $("#rs-dayrow").hidden = p.legacy || !(p.gens || []).length;
  $("#rs-legacy").hidden = !p.legacy;
  $("#rs-sum").innerHTML = rsSummary(p, sel.value);
  sel.onchange = () => { $("#rs-sum").innerHTML = rsSummary(p, sel.value); };
  $("#rs-st2").hidden = false;
  busy(false, t("새 스크랩북 만들기"));
  const f = $("#rs-npw");
  if (f) setTimeout(() => f.focus(), 50);
}

/** Make the new scrapbook (step 2): `dir`, the day chosen, the new password (empty: the same). The caller opens the window when this answers. */
async function rsCreate(dir, pw, busy) {
  const day = RS.probe && !RS.probe.legacy ? $("#rs-day").value : "";
  const npw = $("#rs-npw").value;
  busy(true, t("스크랩북을 만드는 중…"));
  const off = DS.on((ev) => {
    const lb = $("#lb");
    if (ev.t === "import" && ev.total && lb) lb.textContent = t("스크랩북을 만드는 중… {0}/{1}", rsN(ev.done), rsN(ev.total));
  });
  // The window's own `opened` event may come before the answer: the steps that follow (`openNewLibraryDone`) wait for it.
  DK.afterRestore = "newlib";
  RS.pending = DS.newLibraryFromBackup({ backup: DK.pickBk, dir, password: pw, day, newPassword: npw });
  try { await RS.pending; } finally { off(); }
  RS.probe = null;
}

/** What follows a new scrapbook (from a backup, or the one an old one was moved into): what it holds and how the other devices come over. */
async function openNewLibraryDone() {
  let made = null;
  try { const r = await RS.pending; made = r && r.made; } catch (_) { /* the screen already said */ }
  RS.pending = null;
  const m = made || {};
  const sh = openSheet(`<div class="dialog restored" id="newlib-done"><span class="dlg-ic">${ico("check")}</span><h3>${t("새 스크랩북을 만들었습니다")}</h3>
    ${made ? `<p class="body-text" id="nl-made">${esc(t("'{0}': 항목 {1}개, 원본 {2}개", m.name || DS.name(), rsN(m.items), rsN(m.originals)))}</p>` : ""}
    ${m.originals_missing ? `<p class="notice warn" id="nl-omiss">${esc(t("원본이 없는 항목 {0}개: 그 원본은 옮겨 온 곳에도 없었습니다. 어느 기기에 있으면 다시 추가하세요", rsN(m.originals_missing)))}</p>` : ""}
    <p class="notice" id="nl-note">${esc(t("다른 기기는 새 스크랩북에 기기 추가로 다시 연결하세요. 옛 스크랩북의 기기는 새 스크랩북을 보지 못합니다"))}</p>
    <ol class="steps">
      <li id="nl-1"><b>${t("1. 다른 기기 연결하기")}</b><br><small>${esc(t("기기 목록에서 '기기 추가'를 눌러 코드를 만들고, 다른 기기에서 그 코드를 넣으세요."))}</small>
        <div class="actions"><button class="btn sm st" id="nl-devices">${ico("devices")}${t("기기 목록")}</button></div></li>
      <li id="nl-2"><b>${t("2. 이 PC에서 백업 다시 설정하기")}</b><br><small>${esc(t("백업 설정은 새 스크랩북으로 옮겨지지 않습니다."))}</small>
        <div class="actions"><button class="btn sm st" id="nl-backup">${ico("backup")}${t("백업 설정")}</button></div></li>
    </ol>
    <div class="actions"><button class="btn primary st" id="nl-done">${t("닫기")}</button></div></div>`, null, { cls: "dlg", label: t("새 스크랩북을 만들었습니다") });
  sh.id = "newlib-sheet";
  $("#nl-devices", sh).onclick = () => openDevices();
  $("#nl-backup", sh).onclick = () => openBackup();
  $("#nl-done", sh).onclick = () => closeTop();
}

// ---------------------------------------------------- "새 스크랩북으로 옮기기" (the settings)
/** What the move would carry, the warning about originals only other devices hold, the folder, the new password twice. */
async function openMoveToNew() {
  if (!newLibOn()) return;
  showProgress(t("옮길 내용을 살펴보는 중…"));
  let p;
  try { p = await DS.moveToNewLibraryProbe(); } catch (e) { showProgress(""); return toast(e.message, "err"); } finally { showProgress(""); }
  let dir = "", running = false;
  const rows = [rsRow(t("항목"), rsN(p.items), "mv-items"), rsRow(t("폴더"), rsN(p.folders))];
  if (p.originals) rows.push(rsRow(t("원본"), `${rsN(p.originals_here)}/${rsN(p.originals)}`, "mv-orig"));
  if (p.bytes) rows.push(rsRow(t("필요한 공간"), fmtSize(p.bytes)));
  const sh = openSheet(`<div class="dialog moveto" id="mv-body"><span class="dlg-ic">${ico("upload")}</span><h3>${t("새 스크랩북으로 옮기기")}</h3>
      <p class="body-text" id="mv-lead">${esc(t("키가 샜거나 끊을 기기가 없을 때. 모든 기기를 새로 연결해야 합니다"))}</p>
      <div class="group" id="mv-sum">${rows.join("")}</div>
      ${p.originals_missing ? `<p class="notice warn" id="mv-missing" role="status">${esc(t("다른 기기에만 있는 원본 {0}개는 옮겨지지 않습니다. 먼저 그 기기를 켜 동기화하세요", rsN(p.originals_missing)))}</p>` : ""}
      <div class="d-pick"><button class="btn st" type="button" id="mv-pick">${ico("folder")}${t("새 스크랩북을 둘 빈 폴더…")}</button><span class="d-path" id="mv-dir"></span></div>
      <p class="note-line d-free" id="mv-free" hidden></p>
      <input type="password" id="mv-pw" placeholder="${t("새 스크랩북 비밀번호 (8자 이상)")}" aria-label="${t("새 스크랩북 비밀번호 (8자 이상)")}" autocomplete="new-password">
      <input type="password" id="mv-pw2" placeholder="${t("비밀번호 한 번 더")}" aria-label="${t("비밀번호 한 번 더")}" autocomplete="new-password">
      <div class="notice warn">${ico("alert")}<div>${esc(t("이 비밀번호를 잊으면 아무도 스크랩북을 열 수 없습니다. 꼭 따로 적어 두세요."))}</div></div>
      <p class="body-text sub">${esc(t("옮기면 이 PC에는 새 스크랩북이 열리고, 옛 스크랩북은 지우지 않고 그대로 둡니다. 다른 기기는 새 스크랩북에 기기 추가로 다시 연결해야 합니다"))}</p>
      <div class="err" id="mv-err" role="alert"></div>
      <div class="actions"><button class="btn st" id="mv-no">${t("취소")}</button><button class="btn primary st" id="mv-go">${t("옮기기")}</button></div></div>`,
    null, { cls: "dlg", label: t("새 스크랩북으로 옮기기"), swallow: () => running });
  sh.id = "move-sheet";
  const err = (m) => { const e = $("#mv-err", sh); if (e) e.textContent = m || ""; };
  $("#mv-no", sh).onclick = () => closeTop();
  $("#mv-pick", sh).onclick = async () => {
    const f = await DS.pickFolder(t("새 스크랩북을 둘 빈 폴더"));
    if (!f) return;
    dir = f;
    $("#mv-dir", sh).textContent = f;
    let free = null;
    try { free = await DS.diskFree(f); } catch (_) { /* not shown */ }
    const el = $("#mv-free", sh);
    if (el && dir === f) { el.hidden = free == null; el.textContent = free == null ? "" : t("이 드라이브의 남은 공간: {0}", deskBytes(free)); }
  };
  $("#mv-go", sh).onclick = async () => {
    err("");
    const pw = $("#mv-pw", sh).value;
    if (!dir) return err(t("스크랩북 폴더를 골라 주세요"));
    if (pw.length < 8) return err(t("비밀번호는 8자 이상으로 해 주세요"));
    if (pw !== $("#mv-pw2", sh).value) return err(t("두 비밀번호가 다릅니다"));
    running = true;
    const go = $("#mv-go", sh);
    go.disabled = true;
    $("#mv-no", sh).disabled = true;
    go.textContent = t("스크랩북을 만드는 중…");
    const off = DS.on((ev) => { const g = $("#mv-go", sh); if (ev.t === "import" && ev.total && g) g.textContent = t("스크랩북을 만드는 중… {0}/{1}", rsN(ev.done), rsN(ev.total)); });
    // The window's `opened` event may come before the answer: the sheet that follows waits for it (DK.afterRestore).
    DK.afterRestore = "newlib";
    RS.pending = DS.moveToNewLibrary({ dir, newPassword: pw });
    try { await RS.pending; } catch (ex) {
      DK.afterRestore = false;
      RS.pending = null;
      running = false;
      off();
      const g = $("#mv-go", sh);
      if (g) { g.disabled = false; g.textContent = t("옮기기"); }
      const n = $("#mv-no", sh);
      if (n) n.disabled = false;
      return err(ex.message);
    }
    off();
    running = false;
  };
}
