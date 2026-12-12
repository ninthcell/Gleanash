// ------------------------------------------------------------------ backup and restore on the desktop
// "백업": where to (a folder picked in the shell's dialog), how often (off /
// daily / weekly while the app runs), the last result, "지금 백업", a
// missing backup drive, the items whose original is not here. "백업에서
// 복원" (start screen, 7-desktop.js) makes a new scrapbook from a backup
// (`new_library_from_backup`). The
// guidance after a restore below is for an archive opened as a new device. The dispatcher does the
// work (`backup`, `set_backup`, `backup_now`, `missing_originals`,
// `new_library_from_backup`); everything goes through DS (caps.backup: the desktop's
// data source only).
const BK = { running: false, sheet: null };
P.backup = '<rect x="4" y="5" width="16" height="4.5" rx="1.5"/><path d="M5.5 9.5v9h13v-9M10 13.5h4"/>';

/** The desktop shell only (its data source has `caps.backup`). */
function backupOn() { return DESK() && !!(DS.caps && DS.caps.backup); }

const EVERY = () => [["off", t("직접 할 때만")], ["daily", t("매일")], ["weekly", t("매주")]];
/** The folder the backup goes into: a folder of its own inside the one picked (a drive's root stays tidy). */
function backupDest(picked) {
  const p = picked.replace(/[\\/]+$/, "");
  const leaf = p.split(/[\\/]/).pop() || "";
  if (/^Gleanash /.test(leaf)) return p; // the backup folder itself was picked (set up again)
  const name = (DS.name() || "").replace(/[<>:"/\\|?*\u0000-\u001f]/g, "").trim().slice(0, 60);
  return `${p}\\${name ? `Gleanash ${t("백업")} - ${name}` : `Gleanash ${t("백업")}`}`;
}

/** One short line for the settings row and the device list: never / when / failed. */
function backupStatusShort() {
  const b = DS.backupState && DS.backupState();
  if (!b || !b.dest) return t("설정 안 됨");
  if (!b.last) return t("아직 안 함");
  return b.last.ok ? fmtDate(b.last.at) : t("실패");
}

// ---------------------------------------------------- the grid's banner: a scheduled backup that failed (a missing drive …)
const backupFailed = () => { const b = DS.backupState && DS.backupState(); return b && b.dest && b.every !== "off" && b.last && !b.last.ok ? b.last : null; };
function backupBannerKey() { const f = backupOn() ? backupFailed() : null; return f ? f.at : 0; }
function backupDeskBanner() {
  const f = backupOn() ? backupFailed() : null;
  if (!f) return "";
  return `<div class="notice warn d-banner" role="status" id="d-backup-fail">${ico("alert")}<div>${esc(f.text)}<br><small>${esc(t("마지막으로 시도한 때: {0}", fmtDate(f.at)))}</small></div><button class="btn sm st" id="d-backup-open">${t("백업…")}</button></div>`;
}

// ---------------------------------------------------- the device list's rows (devicesBodyHtml in 5f-tabs.js)
function backupDevicesHtml() {
  return `<div class="caption"><span>${t("이 컴퓨터의 데이터")}</span></div>
    <div class="list"><button class="nav st" id="dev-backup">${ico("backup")}<span class="lbl">${t("백업")}</span><span class="cnt">${esc(backupStatusShort())}</span>${ico("chev")}</button>
    <button class="nav st" id="dev-recent">${ico("restore")}<span class="lbl">${t("최근 삭제")}</span>${ico("chev")}</button></div>`;
}
function bindBackupDevices(c) {
  const on = (s, fn) => { const b = $(s, c); if (b) b.onclick = fn; };
  on("#dev-backup", () => openBackup());
  on("#dev-recent", () => openRecentlyDeleted());
}

// ---------------------------------------------------- the backup screen
async function openBackup() {
  if (!backupOn()) return;
  if (BK.sheet && BK.sheet.isConnected) return;
  const sh = openSheet(`<h3>${t("백업")}</h3><div id="bk-body"><div class="spinner"></div></div>`, () => { if (BK.sheet === sh) BK.sheet = null; }, { cls: "wide", label: t("백업") });
  sh.id = "backup";
  BK.sheet = sh;
  await renderBackup();
}

async function renderBackup() {
  const sh = BK.sheet;
  if (!sh || !sh.isConnected) return;
  let b, missing = [], gens = [];
  try { [b, missing, gens] = await Promise.all([DS.backup(), DS.missingOriginals(), DS.backupGenerations().catch(() => [])]); } catch (e) { $("#bk-body", sh).innerHTML = `<p class="err">${esc(e.message)}</p>`; return; }
  const body = $("#bk-body", sh);
  if (!body) return;
  const l = b.last;
  // The state first: running, not set up, the last result (a missing drive is a failed one, with its reason).
  let state;
  if (BK.running) state = `<div class="notice" id="bk-running" role="status"><span class="spinner sm"></span><div>${esc(t("백업하는 중… 처음에는 몇 분 걸릴 수 있습니다. 창을 닫아도 계속됩니다"))}</div></div>`;
  // macOS: the folder's bookmark does not resolve (the disk is out): the scheduled backup is skipped and this says why.
  else if (b.dest_missing) state = `<div class="notice danger" id="bk-dest-missing" role="alert">${ico("alert")}<div>${esc(t("백업 폴더를 찾을 수 없습니다. 디스크를 연결하거나 폴더를 다시 고르세요"))}<div class="actions"><button class="btn sm st" id="bk-repick">${t("다시 고르기")}</button></div></div></div>`;
  else if (!b.dest) state = `<div class="notice warn" id="bk-none" role="status">${ico("alert")}<div>${esc(t("아직 백업을 설정하지 않았습니다. 다른 디스크나 드라이브의 폴더를 고르세요"))}</div></div>`;
  else if (!l) state = `<div class="notice" id="bk-never" role="status">${ico("backup")}<div>${esc(t("아직 백업한 적이 없습니다"))}</div></div>`;
  else if (!l.ok) state = `<div class="notice danger" id="bk-failed" role="alert">${ico("alert")}<div><b>${esc(t("{0}의 백업이 실패했습니다", fmtDate(l.at)))}</b><br>${esc(l.text)}</div></div>`;
  else state = `<div class="notice ok" id="bk-ok" role="status">${ico("check")}<div><b>${esc(t("마지막 백업: {0}", fmtDate(l.at)))}</b><br>${esc(l.text)}</div></div>`;
  const warn = b.archive_warning ? `<div class="notice warn" id="bk-archive" role="status">${ico("alert")}<div>${esc(b.archive_warning)}</div></div>` : "";
  const n = (x) => Number(x || 0).toLocaleString();
  const detail = l && l.ok ? `
      <div class="row"><span class="lbl">${t("새로 복사한 원본")}</span><span class="v" id="bk-copied">${n(l.copied)}</span></div>
      <div class="row"><span class="lbl">${t("확인한 원본")}</span><span class="v">${n(l.checked)}</span></div>
      ${l.kept_deleted ? `<div class="row"><span class="lbl">${t("스크랩북에서 지운 원본 (백업에 30일 더 보관)")}</span><span class="v">${n(l.kept_deleted)}</span></div>` : ""}
      ${(l.bad || []).length ? `<div class="row danger"><span class="lbl">${t("손상된 파일 (다음 백업에서 다시 복사)")}</span><span class="v">${n(l.bad.length)}</span></div>` : ""}` : "";
  const every = b.every || "off";
  // The backup key is under no password yet (the person gave none): the folder opens only on a PC of this scrapbook until they do (§1.2a).
  const pwNeed = b.dest && l && l.ok && l.password_needed
    ? `<div class="notice warn" id="bk-pw-need" role="status">${ico("lock")}<div>${esc(t("이 백업은 아직 스크랩북 비밀번호로 열 수 없습니다. 이 PC의 기기를 모두 잃으면 열 수 없습니다"))}<div class="actions"><button class="btn sm st" id="bk-pw-give" ${BK.running ? "disabled" : ""}>${t("비밀번호 넣기…")}</button></div></div></div><div style="height:10px"></div>` : "";
  // The first time a folder is chosen the password may be given with it (it may stay empty: "비밀번호 넣기…" is there later).
  const pwFirst = !b.dest || b.dest_missing
    ? `<div class="group d-fields" id="bk-pw-group"><label class="row"><span class="lbl">${t("스크랩북 비밀번호")}</span><input type="password" id="bk-pw" placeholder="${t("비워 둘 수 있습니다")}" aria-label="${t("스크랩북 비밀번호")}" autocomplete="current-password"></label></div>
      <p class="note-line" style="padding:6px 4px 10px">${esc(t("비밀번호를 넣으면 이 백업 폴더를 스크랩북 비밀번호로 열 수 있습니다. 나중에 넣어도 됩니다"))}</p>` : "";
  const genRows = (gens || []).map((g) => {
    const pin = g.pinned ? `${t("고정됨")}${g.until ? ` · ${t("{0}까지", fmtDate(g.until))}` : ""}` : "";
    return `<div class="row gen" data-gen="${esc(g.day)}"><span class="lbl">${esc(g.day)}<br><small>${esc([t("기록 {0}개", n(g.docs)), pin].filter(Boolean).join(" · "))}</small></span>
      <span class="acts"><button class="btn sm st" data-pin="${esc(g.day)}" data-on="${g.pinned ? 0 : 1}" ${BK.running ? "disabled" : ""}>${g.pinned ? t("고정 풀기") : t("고정")}</button>
      <button class="btn sm st" data-restore="${esc(g.day)}" ${BK.running ? "disabled" : ""}>${ico("restore")}${t("이 날짜로 되돌리기…")}</button></span></div>`;
  }).join("");
  body.innerHTML = `${pwNeed}${state}<div style="height:10px"></div>${warn}${warn ? `<div style="height:10px"></div>` : ""}${pwFirst}
    <div class="group">
      <div class="row"><span class="lbl">${t("백업 폴더")}</span><span class="v"><span id="bk-dest" title="${esc(b.dest)}">${esc(b.dest || t("없음"))}</span></span><button class="btn sm st" id="bk-pick">${b.dest ? t("바꾸기…") : t("폴더 고르기…")}</button></div>
      <div class="row"><span class="lbl">${t("자동 백업")}</span><span class="chips" role="group" aria-label="${t("자동 백업")}" id="bk-every">${EVERY().map(([k, lbl]) => `<button class="chip st ${every === k ? "on" : ""}" data-every="${k}" aria-pressed="${every === k}" ${b.dest ? "" : "disabled"}>${esc(lbl)}</button>`).join("")}</span></div>
      ${detail}
    </div>
    <p class="note-line" style="padding:8px 4px 0">${esc(every === "off" ? t("'지금 백업'을 누를 때만 백업합니다.") : (every === "daily" ? t("앱이 켜져 있는 동안(트레이 포함) 하루에 한 번 백업합니다.") : t("앱이 켜져 있는 동안(트레이 포함) 일주일에 한 번 백업합니다.")) + " " + t("백업 드라이브가 없으면 연결된 뒤 다시 시도합니다."))}</p>
    <div class="actions"><button class="btn primary st" id="bk-now" ${b.dest && !BK.running ? "" : "disabled"}>${ico("backup")}${t("지금 백업")}</button></div>
    ${genRows ? `<div class="caption"><span>${t("날짜별 사본")}</span></div>
      <div class="group" id="bk-gens">${genRows}</div>
      <p class="note-line" style="padding:8px 4px 0">${esc(t("날짜마다 그날의 스크랩북 내용을 하나씩 남깁니다(최근 7일은 날마다, 그 앞 4주는 주마다). 고정한 사본은 지우지 않습니다."))}</p>` : ""}
    ${missing.length ? `<div class="caption"><span>${t("원본")}</span></div>
      <div class="notice warn" id="bk-missing" role="status">${ico("alert")}<div>${esc(t("원본이 이 기기에 없는 항목 {0}개", missing.length.toLocaleString()))}<br><small>${esc(t("연결된 기기에 있으면 받아 옵니다. 어느 기기에도 없을 수 있습니다(지금 아는 범위에서)."))} ${esc(t("그 사진을 추가한 기기에 아직 있으면 다시 추가하세요. 같은 파일이면 빈 원본을 채웁니다."))}</small>
        <div class="actions"><button class="btn sm st" id="bk-missing-list">${t("목록 보기")}</button></div></div></div>` : ""}
    <p class="note-line" style="padding:12px 4px 0">${esc(t("백업은 그 순간의 스크랩북을 그대로 복사하고, 끝나면 백업을 열어 확인합니다. 두 번째부터는 새 원본만 복사합니다. 백업도 스크랩북 비밀번호로만 열립니다."))}</p>
    <p class="note-line" id="bk-why" style="padding:8px 4px 0">${esc(t("보관 기기가 여럿이어도 같은 덮어쓰기를 함께 받으므로, 되돌리려면 백업이 필요합니다"))}</p>`;
  const on = (s, fn) => { const x = $(s, body); if (x) x.onclick = fn; };
  const pickBackup = async () => {
    const p = await DS.pickFolder(t("백업 폴더"));
    if (!p) return;
    const pw = ($("#bk-pw", body) || {}).value || "";
    try { await DS.setBackup(backupDest(p), b.dest ? every : every === "off" ? "weekly" : every, pw); } catch (e) { return toast(e.message, "err"); }
    renderBackup();
  };
  on("#bk-pick", pickBackup);
  on("#bk-repick", pickBackup);
  body.querySelectorAll("[data-every]").forEach((x) => (x.onclick = async () => {
    try { await DS.setBackup(b.dest, x.dataset.every); } catch (e) { return toast(e.message, "err"); }
    renderBackup();
  }));
  on("#bk-now", () => backupNow());
  on("#bk-pw-give", () => backupGivePassword());
  on("#bk-missing-list", () => openMissing(missing));
  // The dated copies: pin or release one, restore to one.
  body.querySelectorAll("[data-pin]").forEach((x) => (x.onclick = async () => {
    x.disabled = true;
    try { await DS.backupPin(x.dataset.pin, x.dataset.on === "1"); } catch (e) { toast(e.message, "err"); }
    renderBackup();
  }));
  body.querySelectorAll("[data-restore]").forEach((x) => (x.onclick = () => openRestoreDialog(x.dataset.restore)));
}

/** "비밀번호 넣기…": the scrapbook password once, so the backup folder opens with it; a backup is made with it at once. */
function backupGivePassword() {
  const sh = openSheet(`<div class="dialog" id="bk-pw-dialog"><span class="dlg-ic">${ico("lock")}</span><h3>${t("스크랩북 비밀번호")}</h3>
    <p class="body-text">${esc(t("이 비밀번호로 백업 폴더를 열 수 있게 하고, 곧바로 백업합니다. 비밀번호는 저장하지 않습니다"))}</p>
    <input type="password" id="bk-pw-in" placeholder="${t("스크랩북 비밀번호")}" aria-label="${t("스크랩북 비밀번호")}" autocomplete="current-password">
    <div class="err" id="bk-pw-err" role="alert"></div>
    <div class="actions"><button class="btn st" id="bk-pw-no">${t("취소")}</button><button class="btn primary st" id="bk-pw-ok">${t("백업")}</button></div></div>`, null, { cls: "dlg", label: t("스크랩북 비밀번호") });
  const go = () => {
    const v = $("#bk-pw-in", sh).value;
    if (!v) return $("#bk-pw-in", sh).focus();
    closeLayer(sh);
    backupNow(v);
  };
  $("#bk-pw-no", sh).onclick = () => closeTop();
  $("#bk-pw-ok", sh).onclick = go;
  $("#bk-pw-in", sh).onkeydown = (e) => { if (e.key === "Enter" && !e.isComposing) go(); };
  setTimeout(() => { const f = $("#bk-pw-in", sh); if (f) f.focus(); }, 50);
}

/** "지금 백업": blocks the dispatcher's worker for seconds to minutes; the screen says so meanwhile. `password`: the scrapbook password, given once. */
async function backupNow(password) {
  if (BK.running) return;
  BK.running = true;
  renderBackup();
  showProgress(t("백업하는 중…"));
  let last = null, err = null;
  try { last = await DS.backupNow(password); } catch (e) { err = e; }
  BK.running = false;
  showProgress("");
  if (err) toast(err.message, "err");
  else toast(last.text, last.ok ? "ok" : "err");
  if (BK.sheet && BK.sheet.isConnected) renderBackup();
  refreshBanners();
}

/** The items whose original is not on this device (A15): by name; one opens in the grid. */
function openMissing(ids) {
  const rows = ids.map((id) => ({ id, it: entryOf(id) }));
  const sh = openSheet(`<h3>${t("원본이 이 기기에 없는 항목")}</h3>
    <p class="gate-body">${t("연결된 기기에 있으면 받아 옵니다. 어느 기기에도 없다고 나오는 것은 지금 아는 범위에서이고, 꺼져 있는 기기가 켜지면 돌아올 수 있습니다.")} ${t("그 사진을 추가한 기기에 아직 있으면 다시 추가하세요. 같은 파일이면 빈 원본을 채웁니다.")}</p>
    <div class="list" id="ms-list">${rows.slice(0, 500).map(({ id, it }) => `<button class="nav st ms-row" data-id="${esc(id)}">${ico("image")}<span class="lbl">${esc(it ? it.name || id : id)}</span>${ico("chev")}</button>`).join("")}</div>
    ${rows.length > 500 ? `<p class="note-line">${esc(t("{0}개 더", (rows.length - 500).toLocaleString()))}</p>` : ""}`, null, { cls: "wide", label: t("원본이 이 기기에 없는 항목") });
  sh.id = "missing-originals";
  sh.querySelectorAll("[data-id]").forEach((b) => (b.onclick = () => {
    const id = b.dataset.id;
    closeAll();
    if (S.view === "trash" || S.view.startsWith("tag") || S.view.startsWith("folder:")) setView("all");
    setTimeout(() => { if (window.HMUI) HMUI.select([id]); if (!DK.inspector) toggleInspector(); }, 300);
  }));
}

// ---------------------------------------------------- after "백업에서 복원"
/**
 * The restored PC is a new device and, until a member admits it, a new member-to-be
 *: the steps, with their buttons.
 */
/** After a restore, or (`kind` "archive") a library opened from an archive. */
async function openRestored(kind) {
  if (kind === "newlib") return openNewLibraryDone(); // a new scrapbook made from a backup or moved (7c-restore.js)
  let missing = [];
  try { missing = await DS.missingOriginals(); } catch (_) { /* answered as 0 */ }
  const title = kind === "archive" ? t("아카이브에서 열었습니다") : t("백업에서 복원했습니다");
  const sh = openSheet(`<div class="dialog restored"><span class="dlg-ic">${ico("restore")}</span><h3>${esc(title)}</h3>
    <p class="body-text">${esc(kind === "archive" ? t("이 PC는 새 기기로 열렸습니다. 다른 기기와의 동기화는 바로 되고, 아카이브를 만든 뒤의 변경은 다른 기기에서 돌아옵니다.") : t("이 PC는 새 기기로 열렸습니다. 다른 기기와의 동기화는 바로 되고, 백업 뒤의 변경은 다른 기기에서 돌아옵니다."))}</p>
    <ol class="steps" id="rs-steps">
      <li id="rs-1"><b>${t("1. 이 PC를 다시 연결하기")}</b><br><small>${esc(t("폰(또는 다른 기기)의 기기 목록에서 '기기 추가'를 누르고, 그 코드를 여기의 '다시 연결'에 넣으세요. 그래야 이 PC가 기기를 추가하거나 연결을 끊을 수 있습니다."))} ${esc(t("연결을 끊은 적이 있으면 코드를 보여 주는 화면에서 '처음 보는 기기 연결'을 켜세요."))}</small>
        <div class="actions"><button class="btn sm st" id="rs-repair">${ico("devices")}${t("다시 연결")}</button></div></li>
      <li id="rs-2"><b>${t("2. 잃어버린 PC의 연결 끊기")}</b><br><small>${esc(t("다시 연결한 뒤 기기 목록에서 잃어버린 PC의 '연결 끊기'를 하세요. 그 PC의 디스크를 누가 주워도 그 뒤의 것은 읽지 못합니다."))}</small>
        <div class="actions"><button class="btn sm st" id="rs-devices">${t("기기 목록")}</button></div></li>
      <li id="rs-3"><b>${t("3. 이 PC에서 백업 다시 설정하기")}</b><br><small>${esc(t("백업 설정은 백업에 들어 있지 않습니다."))}</small>
        <div class="actions"><button class="btn sm st" id="rs-backup">${ico("backup")}${t("백업 설정")}</button></div></li>
    </ol>
    ${missing.length ? `<p class="notice warn" id="rs-missing">${esc(t("원본이 이 기기에 없는 항목 {0}개: 다른 기기가 켜지면 받아 옵니다. 어느 기기에도 없을 수 있습니다(지금 아는 범위에서).", missing.length.toLocaleString()))}</p>` : ""}
    <div class="actions"><button class="btn primary st" id="rs-done">${t("닫기")}</button></div></div>`, null, { cls: "dlg", label: title });
  sh.id = "restored";
  // The steps are followed in turn: each opens over this one and this one is there again after it.
  $("#rs-repair", sh).onclick = () => memberRepairAsk();
  $("#rs-devices", sh).onclick = () => openDevices();
  $("#rs-backup", sh).onclick = () => openBackup();
  $("#rs-done", sh).onclick = () => closeTop();
}
