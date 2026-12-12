// ------------------------------------------------------------------ the Windows app's own update: band, menu row, settings group, notes
// (The Mac app does not update itself: its backend says `off`, so there is no band, no menu row and no settings group.)
// docs/DESKTOP_UPDATE.md §4-3..4-6; the backend's contract is docs/DESKTOP_IPC.md "The app's own update". The backend fetches,
// checks and downloads by itself and shows nothing; this file draws what its status says. The band itself (`#update-bar`,
// `renderUpdateBar`) is the web app's, in 5c-install.js: it asks `updateBand()`, which asks `deskUpdateBand()` here.
// The status comes from `DS.update` (1g-tauri.js): asked once when the window opens, then `update` events.

const DUPD = {
  dismissed: 0, // the `seq` whose band the person closed (this window only; the menu row stays)
  notice: null, // the "updated" / "rolled back" notice being shown: {kind, version?, notes?}
};

const deskUpdateStatus = () => (DS.update && DS.update.status()) || null;
/** The text in the current language, then English, then the untagged one. */
function pickNotes(notes) {
  const n = notes || {};
  return String(n[LANG] || n.en || n.default || "").trim();
}

/**
 * Start: draw the band from what the backend says now, and again at every change. Called once per window. The status is asked once,
 * after `ready` was sent to the shell (`afterReady`: a promise; at most 1.5 s later, in case that frame never comes): the swapped-in
 * exe's "well" signal and the first paint come first.
 */
function deskUpdateStart(afterReady) {
  if (!DS.update) return;
  DS.on((ev) => { if (ev.t === "update") deskUpdateChanged(ev.status); });
  Promise.race([afterReady, new Promise((r) => setTimeout(r, 1500))]).then(() => DS.update.load()).catch(() => { /* an old backend: no update UI */ });
}
function deskUpdateChanged(st) {
  // A notice is kept by the page: the backend forgets it at `update_ack`, which comes as soon as it is drawn.
  if (st && !DUPD.notice) {
    if (st.updated) DUPD.notice = { kind: "updated", version: st.updated.to, notes: pickNotes(st.updated.notes) };
    else if (st.rolled_back) DUPD.notice = { kind: "rolled_back", version: st.rolled_back.version };
    if (DUPD.notice) setTimeout(() => DS.update.ack().catch(() => {}), 0);
  }
  document.documentElement.classList.toggle("upd-applying", !!st && st.state === "applying");
  renderUpdateBar();
}
/** While the swap runs the library closes under the page: the screen stays, it must not fall back to the start screen. */
const deskUpdateApplying = () => { const st = deskUpdateStatus(); return !!st && st.state === "applying"; };

async function deskUpdateApply(force) {
  try { await DS.update.apply(!!force); } catch (e) { toast(e.message, "err"); }
}
/** The download page: the Windows link of `APP_LINKS` when one is set, else the web app's first screen. */
async function deskDownloadUrl() {
  const set = await DS.settings().catch(() => ({}));
  return appLink("windows") || String(set.web_origin || "").replace(/\/+$/, "") + "/";
}
async function deskOpenDownloadPage() {
  try { await DS.shell("open_url", { url: await deskDownloadUrl() }); } catch (e) { toast(e.message, "err"); }
}

/** The notes of a release in a dialog ("what changed"). */
function openUpdateNotes(version, text) {
  const sh = openSheet(`<h3>${t("바뀐 점")}</h3><p class="caption"><span>${esc(version)}</span></p><div class="body-text upd-notes" id="upd-notes">${esc(text)}</div>
    <div class="actions"><button class="btn primary st" id="upd-notes-ok">${t("확인")}</button></div>`, null, { label: t("바뀐 점") });
  sh.id = "update-notes";
  $("#upd-notes-ok", sh).onclick = () => closeTop();
}

/**
 * The band for the status: `{key, text, small?, action?, more?, close?}` (5c-install.js), or null. What is under way (applying,
 * waiting) comes first, then a failed swap, then the notice of the last start, then the offer.
 */
function deskUpdateBand() {
  const st = deskUpdateStatus();
  if (!st || st.state === "off") return null;
  const nv = st.new, ver = nv ? nv.version : "";
  const closing = (seq) => (nv && nv.urgent ? undefined : () => { DUPD.dismissed = seq; renderUpdateBar(); });
  const noticeClose = () => { DUPD.notice = null; renderUpdateBar(); };
  if (st.state === "applying") return { key: "applying", text: t("업데이트하는 중…"), small: t("창이 잠깐 닫혔다가 다시 열립니다") };
  if (st.state === "waiting") {
    return st.waiting && st.waiting.cancellable
      ? { key: "waiting-c", text: t("작업이 끝나면 업데이트합니다"), action: { label: t("지금 업데이트"), run: () => deskUpdateApply(true), id: "update-force" } }
      : { key: "waiting", text: t("백업이나 복원이 끝나면 업데이트합니다") };
  }
  if (st.state === "error" && st.error === "swap_failed" && nv) {
    return { key: "swap_failed", text: t("업데이트하지 못했습니다"), small: ver, action: { label: t("다시 시도"), run: () => deskUpdateApply(false), id: "update-go" }, close: closing(nv.seq) };
  }
  const n = DUPD.notice;
  if (n && n.kind === "updated") {
    return { key: "updated", text: t("{0} 버전으로 업데이트했습니다", n.version), more: n.notes ? { label: t("바뀐 점"), run: () => openUpdateNotes(n.version, n.notes), id: "update-notes-open" } : undefined, close: noticeClose };
  }
  if (n && n.kind === "rolled_back") return { key: "rolled_back", text: t("업데이트하지 못해 이전 버전으로 돌아왔습니다"), small: n.version, close: noticeClose };
  const o = deskUpdateOffer();
  if (o && !(nv && DUPD.dismissed === nv.seq && !nv.urgent)) return o;
  return null;
}
/** A new version the person can take now: downloaded (`ready`), or only on the download page. Shown by the band and the menu row. */
function deskUpdateOffer() {
  const st = deskUpdateStatus();
  if (!st || !st.new) return null;
  const nv = st.new, close = nv.urgent ? undefined : () => { DUPD.dismissed = nv.seq; renderUpdateBar(); };
  if (st.state === "ready") return { key: "ready", text: t("새 버전이 있습니다"), small: nv.version, action: { label: t("업데이트"), run: () => deskUpdateApply(false), id: "update-go" }, close };
  if (st.state === "download_page") return { key: "download_page", text: t("새 버전이 있습니다"), small: nv.version, action: { label: t("내려받기 페이지 열기"), run: deskOpenDownloadPage, id: "update-page" }, close };
  return null;
}

// ---------------------------------------------------- settings
/** "MM-DD HH:MM" of a Unix time, local. */
function updateStamp(ts) {
  const d = new Date(ts * 1000), p = (n) => String(n).padStart(2, "0");
  return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}
/** What the settings' status line says for a failure code (a signature or format problem is one sentence, never a code). */
function updateErrorLine(st) {
  switch (st.error) {
    case "network": return t("마지막 확인: 실패 ({0})", st.last_check ? updateStamp(st.last_check) : "–");
    case "hash_mismatch": case "download_failed": return t("새 버전을 받지 못했습니다");
    case "io": case "state_io": return t("업데이트 파일을 저장하지 못했습니다");
    case "swap_failed": return t("업데이트하지 못했습니다");
    default: return t("업데이트 정보를 확인하지 못했습니다"); // malformed, unsupported_format, bad_signature, key_revoked, wrong_platform, wrong_channel, host_not_allowed, stale_replay
  }
}
/** The settings' status line (one line, plus "update information is old" under it when the last valid manifest is). */
function updateStatusLine(st) {
  let line;
  switch (st.state) {
    case "checking": line = t("확인 중…"); break;
    case "downloading": {
      const p = st.progress;
      line = p && p.total > 0 ? t("받는 중 {0}%", Math.min(100, Math.floor((100 * p.done) / p.total))) : t("받는 중…");
      break;
    }
    case "ready": case "download_page": line = `${t("새 버전이 있습니다")} ${st.new ? st.new.version : ""}`.trim(); break;
    case "waiting": line = st.waiting && st.waiting.cancellable ? t("작업이 끝나면 업데이트합니다") : t("백업이나 복원이 끝나면 업데이트합니다"); break;
    case "applying": line = t("업데이트하는 중…"); break;
    case "up_to_date": line = t("최신 버전입니다 · 마지막 확인 {0}", updateStamp(st.last_ok || st.last_check || 0)); break;
    case "error": line = updateErrorLine(st); break;
    default: line = t("아직 확인하지 않았습니다");
  }
  return line;
}
/** The settings' update group: a caption and a list. An `off` build says so in one line and has nothing to switch. */
function deskUpdateGroupHtml() {
  if (MAC) return ""; // the Mac App Store updates the app: no update setting at all; the build line below the settings stays
  const st = deskUpdateStatus();
  if (!st) return "";
  const head = `<div class="caption"><span>${t("업데이트")}</span></div>`;
  if (st.state === "off") return `${head}<div class="list" id="s-upd"><p class="note-line" id="s-upd-off">${t("이 빌드는 자동 업데이트를 쓰지 않습니다")}</p></div>`;
  return `${head}<div class="list" id="s-upd">
      <label class="row d-switch"><span class="lbl">${t("새 버전 자동 확인")}</span><input type="checkbox" id="s-upd-auto" ${st.auto ? "checked" : ""}></label>
      <div class="row"><span class="lbl" id="s-upd-line"></span><button class="btn st" id="s-upd-check">${t("지금 확인")}</button><button class="btn st" id="s-upd-go" disabled>${t("업데이트")}</button></div>
    </div>`;
}
/**
 * What the button beside [Check now] does for this status: `{label, run}`, or null (it stays off). The band's offer, so a
 * release only on the download page opens that page; after a failed swap it tries again.
 */
function deskUpdateButton(st) {
  const o = deskUpdateOffer();
  if (o) return o.action;
  if (st.state === "error" && st.error === "swap_failed" && st.new) return { label: t("업데이트"), run: () => deskUpdateApply(false) };
  return null;
}
/** Wire the group inside the settings dialog `sh`; returns what ends the subscription (the dialog's onClose calls it). */
function deskUpdateBindGroup(sh) {
  const paint = () => {
    const st = deskUpdateStatus(), line = $("#s-upd-line", sh);
    if (!st || !line) return;
    line.innerHTML = `${esc(updateStatusLine(st))}${st.frozen ? `<br><small>${esc(t("업데이트 정보가 오래되었습니다"))}</small>` : ""}`;
    const auto = $("#s-upd-auto", sh);
    if (auto && auto !== document.activeElement) auto.checked = !!st.auto;
    $("#s-upd-check", sh).disabled = ["checking", "downloading", "waiting", "applying"].includes(st.state);
    const go = $("#s-upd-go", sh), act = deskUpdateButton(st);
    go.textContent = act ? act.label : t("업데이트");
    go.disabled = !act;
    go.classList.toggle("primary", !!act);
    go.onclick = act ? act.run : null;
  };
  paint();
  const auto = $("#s-upd-auto", sh), check = $("#s-upd-check", sh);
  if (auto) auto.onchange = () => DS.update.setAuto(auto.checked).catch((e) => { auto.checked = !auto.checked; toast(e.message, "err"); });
  if (check) check.onclick = () => DS.update.check().catch((e) => toast(e.message, "err"));
  return DS.on((ev) => { if (ev.t === "update") paint(); });
}
/** "Gleanash 0.2.0 (12) · Web 0.2.0-ab12cd34ef56": the program, its release number and the web build it carries. */
function deskVersionLine() {
  const st = deskUpdateStatus(), cur = (st && st.current) || {};
  const prog = cur.version ? `Gleanash ${cur.version}${cur.seq ? ` (${cur.seq})` : ""}` : "Gleanash";
  return `${esc(prog)} · ${esc(t("웹 {0}", window.GLEANASH_VERSION || ""))}`;
}
