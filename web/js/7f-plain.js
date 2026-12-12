// ------------------------------------------------------------------ "풀어 둔 원본"
// Opening an original, copying and dragging out write the decrypted file to a temp folder for a while. The backend keeps
// the list and removes the copies by its rules; this file only says so: the first-time toast, the line at the
// bottom of the window ("풀어 둔 원본 n개") and its sheet, with the three choices for a file another app saved there.
// A path is never shown: the backend sends none, and the sheet points at a file by its id. Desktop only: the browser app
// has no such copies (`caps.plainCopies` is the Tauri source's).

const PC = {
  sheet: null, timer: 0, told: false, last: null, startShown: false,
  note: "", // what the last "지금 모두 지우기" left, shown in the sheet
};

/** The desktop shell only (its data source has `caps.plainCopies`). */
const plainOn = () => DESK() && !!(DS.caps && DS.caps.plainCopies);
const plainState = () => (plainOn() && DS.plainState ? DS.plainState() : { n: 0, pending: 0, foreign: 0 });

/** The library opened: what is there now is the baseline (no first-time toast for it), and a file an app saved last time is asked about. */
function plainOpened() {
  if (!plainOn()) return;
  PC.last = { ...plainState() };
  plainPaint();
  // The window was closed to the tray (its page is made again when it comes back) while another app had a copy open.
  if (PC.last.pending > 0) toast(plainLeftText(PC.last.pending), "", 6000);
  if (!PC.startShown && PC.last.foreign > 0) {
    PC.startShown = true;
    setTimeout(() => { if (DK.started) openPlain(); }, 600);
  }
}

/** A `plain` event: the copies changed. */
function plainChanged(ev) {
  if (!plainOn()) return;
  const before = PC.last ? PC.last.n : 0;
  PC.last = { n: ev.n, pending: ev.pending, foreign: ev.foreign };
  plainPaint();
  if (PC.sheet && PC.sheet.isConnected) renderPlain();
  // The first time in this run that a copy is made: say what happened and when it goes (§5 item 1).
  if (!PC.told && DK.started && ev.n > before) {
    PC.told = true;
    DS.plainCopies().then((r) => {
      const fresh = r.copies.filter((c) => !c.foreign && !c.prepared).sort((a, b) => b.created - a.created)[0];
      toast(fresh && fresh.purpose === "copy"
        ? t("원본을 이 PC에 임시로 풀었습니다. 다른 것을 복사하면 1분 뒤 지웁니다.")
        : t("원본을 이 PC에 임시로 풀었습니다. 15분 동안 쓰지 않거나 창을 닫으면 지웁니다."), "", 7000);
    }).catch(() => {});
  }
}

/** The line at the bottom: there while a copy (or a file an app saved) exists. */
function plainPaint() {
  const b = $("#d-plain");
  if (!b) return;
  const s = plainState(), n = s.n + s.foreign;
  b.hidden = !n || !DK.started;
  if (n) {
    b.innerHTML = `${ico("unlock")}<span>${esc(t("풀어 둔 원본 {0}개", n))}</span>`;
    b.setAttribute("aria-label", t("풀어 둔 원본 {0}개", n));
  }
}

/** "n copies another app has open stay" for the toast after locking a folder again or closing the window. */
const plainLeftText = (n) => t("다른 앱이 열고 있는 원본 {0}개는 그 앱을 닫은 뒤 지웁니다.", n);
/** After "다시 잠그기": the usual toast, and what could not be removed yet. `r` is the `relock` answer. */
function relockToast(r) {
  const left = (r && r.plain_left) || 0;
  toast(t("잠금 폴더를 다시 잠갔습니다") + (left > 0 ? " " + plainLeftText(left) : ""), "ok", left > 0 ? 6000 : 2800);
}
/**
 * The window's close button: to the tray, with the copies removed; `plain_left` (null when the app quits instead) is said.
 * The page is made again when the window comes back, and says it once more then (`plainOpened`).
 */
function closeWindow() {
  return DS.shell("close").then((r) => {
    const left = (r && r.plain_left) || 0;
    if (left > 0) toast(plainLeftText(left), "", 6000);
  }, (e) => toast(e.message, "err"));
}

// ---------------------------------------------------- the sheet
async function openPlain() {
  if (!plainOn()) return;
  if (PC.sheet && PC.sheet.isConnected) return;
  const sh = openSheet(`<h3>${t("풀어 둔 원본")}</h3><div id="pl-body"><div class="spinner"></div></div>`, () => { if (PC.sheet === sh) PC.sheet = null; clearInterval(PC.timer); PC.note = ""; }, { cls: "wide", label: t("풀어 둔 원본") });
  sh.id = "plain";
  PC.sheet = sh;
  // "In 12 minutes" is counted from the answer: asked again now and then while the sheet is open.
  clearInterval(PC.timer);
  PC.timer = setInterval(renderPlain, 20000);
  await renderPlain();
}

const PURPOSE = () => ({ open: t("열기"), copy: t("복사"), drag: t("끌어내기") });
/** When an unused copy goes (`when` = the answer's clock plus the time since). */
function plainWhen(c, when) {
  if (c.pending) return t("다른 앱이 열고 있음");
  if (c.purpose === "copy" || c.expires == null) return t("다른 것을 복사하면 지움");
  return t("쓰이지 않으면 {0}분 뒤", Math.max(1, Math.ceil((c.expires - when) / 60000)));
}

async function renderPlain() {
  const sh = PC.sheet;
  if (!sh || !sh.isConnected) return;
  let r;
  const asked = Date.now();
  try { r = await DS.plainCopies(); } catch (e) { const b = $("#pl-body", sh); if (b) b.innerHTML = `<p class="err">${esc(e.message)}</p>`; return; }
  const body = $("#pl-body", sh);
  if (!body) return;
  const foreign = r.copies.filter((c) => c.foreign), mine = r.copies.filter((c) => !c.foreign && !c.prepared); // (a copy only made ahead of a drag is not shown: the backend does not count it either)
  const purposes = PURPOSE();
  const when = r.now + (Date.now() - asked);
  const name = (c) => esc(c.name || t("이름 없는 파일"));
  const foreignHtml = foreign.length ? `<div class="caption"><span>${t("다른 앱이 저장한 파일")}</span></div>
    <div class="notice warn" id="pl-foreign-note" role="status">${ico("alert")}<div>${esc(t("다른 앱이 임시 폴더에 저장한 파일이라 지우지 않았습니다. 어떻게 할까요?"))}</div></div>
    <div class="pl-list" id="pl-foreign">${foreign.map((c) => `<div class="pl-row foreign" data-id="${esc(c.id)}">
      <div class="pl-name"><b>${name(c)}</b><small>${esc(deskBytes(c.size))}</small></div>
      <div class="pl-acts"><button class="btn sm st primary" data-act="add">${t("스크랩북에 추가")}</button><button class="btn sm st" data-act="export">${t("내보내기…")}</button><button class="btn sm st danger" data-act="discard">${t("버리기")}</button></div></div>`).join("")}</div>` : "";
  const mineHtml = mine.length ? `<div class="caption"><span>${t("임시로 풀어 둔 원본")}</span></div>
    <div class="pl-list" id="pl-copies">${mine.map((c) => `<div class="pl-row" data-id="${esc(c.id)}">
      <div class="pl-name"><b>${name(c)}</b><small>${esc(purposes[c.purpose] || "")} · ${esc(deskBytes(c.size))}</small></div>
      <div class="pl-when${c.pending ? " busy" : ""}">${esc(plainWhen(c, when))}</div></div>`).join("")}</div>` : "";
  const nothing = !foreign.length && !mine.length;
  body.innerHTML = `<p class="body-text" id="pl-lead">${esc(t("원본을 보거나 복사하려고 이 PC에 임시로 풀어 둔 파일입니다. 정해진 때가 되면 지웁니다."))}</p>
    ${foreignHtml}${mineHtml}
    ${nothing ? `<div class="notice ok" id="pl-none" role="status">${ico("check")}<div>${esc(t("풀어 둔 원본이 없습니다"))}</div></div>` : ""}
    ${PC.note ? `<div class="notice" id="pl-note" role="status">${ico("lock")}<div>${esc(PC.note)}</div></div>` : ""}
    <div class="actions pl-actions"><button class="btn st" id="pl-clear" ${mine.length ? "" : "disabled"}>${t("지금 모두 지우기")}</button></div>
    <details class="pl-more" id="pl-more"><summary>${t("자세히")}</summary><p>${esc(t("사본은 지우지만, 지운 파일의 흔적이 디스크에 한동안 남을 수 있습니다. 복사한 그림은 Windows 클립보드 기록(Win+V)에 남을 수 있습니다. 연 앱이 따로 남긴 기록과 Windows의 복원 지점·페이지 파일은 Gleanash가 지울 수 없습니다."))}</p></details>`;
  body.querySelectorAll("[data-act]").forEach((b) => (b.onclick = () => plainKeep(b.closest("[data-id]").dataset.id, b.dataset.act)));
  const clear = $("#pl-clear", body);
  if (clear) clear.onclick = plainClearNow;
}

/** "지금 모두 지우기": what another app has open stays, and the sheet says so. */
async function plainClearNow() {
  let r;
  try { r = await DS.plainClear(); } catch (e) { return toast(e.message, "err"); }
  PC.note = r.left > 0 ? t("다른 앱이 열고 있는 원본 {0}개는 남겨 두었습니다. 그 앱을 닫으면 지웁니다.", r.left) : "";
  if (!r.left && !r.foreign) { closeTop(); toast(t("풀어 둔 원본을 지웠습니다"), "ok"); return; }
  await renderPlain();
}

/** A file an app saved: add it to the library, move it to a folder the person picks, or throw it away. */
async function plainKeep(id, action) {
  try {
    let dir = "";
    if (action === "export") {
      dir = await DS.pickFolder(t("내보낼 폴더"));
      if (!dir) return;
    } else if (action === "discard") {
      const ok = await askConfirm({ title: t("이 파일을 버릴까요?"), body: t("임시 폴더에서 지웁니다. 되돌릴 수 없습니다."), ok: t("버리기"), danger: true });
      if (!ok) return;
    }
    toast(await DS.plainKeep(id, action, dir) || "", "ok");
  } catch (e) { toast(e.message, "err"); }
  if (PC.sheet && PC.sheet.isConnected) await renderPlain();
}
