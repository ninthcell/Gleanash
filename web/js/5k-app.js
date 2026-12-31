// ------------------------------------------------------------------ the iPhone app (mobile-tauri/): what only it has on screen
// It runs the phone's screens on the native backend (1f-appsource.js). Here is the rest: its start, making a scrapbook on the
// device, what the device keeps (every original, or those it opened), what was shared to it, files out through the system's
// share sheet, and taking the scrapbook off a device that may hold the only originals.

/** `entered`: the scrapbook is on screen. `shared`: what the share extension brought before it was. */
const APPUI = { entered: false, shared: { ids: [], left: 0, errors: [] }, here: new Set() };

// ---------------------------------------------------- the start
/** This device's scrapbook, or the first screen (6-boot.js `start`). The backend may be opening it already. */
async function appStart() {
  await rebaseHistory();
  let st;
  try {
    await DS.listening(); // (nothing it says from here on is missed)
    // The language picked in the app: its backend writes notices in it too, and keeps it when the page's storage is gone.
    const { lang } = await DS.settings();
    if (lang && lang !== LANG && LANGS[lang] && !sessionStore.get("langSynced")) {
      sessionStore.set("langSynced", "1");
      return setLang(lang);
    }
    st = await DS.status();
  } catch (e) { return showFatal(e); }
  if (st.demo) await DS.endDemo(); // a page loaded anew: the demo it showed is over
  if (!st.exists) return showWelcome();
  try { await DS.open(); } catch (e) { return e.code === "password_needed" ? showAppUnlock() : showFatal(e); }
  enterLibrary();
}
/** The scrapbook is on screen (6-boot.js `enterLibrary`): the shell may bring in what was shared, and tells it now. */
function appEntered() {
  APPUI.entered = true;
  appSyncChanged();
  DS.shell("ready").catch(() => {});
  appShared({});
}

/** The key of the scrapbook is not at hand (the Keychain has none): its password. */
function showAppUnlock() {
  document.documentElement.classList.remove("in-lib");
  document.getElementById("app").innerHTML = `<div class="login"><form id="lf" data-mode="open"><div class="mark">${ico("unlock")}</div><h2>${t("스크랩북 열기")}</h2>
    <p class="lead">${t("이 기기에 있는 스크랩북의 비밀번호를 넣어 주세요")}</p>
    <input type="password" id="pw" placeholder="${t("스크랩북 비밀번호")}" aria-label="${t("스크랩북 비밀번호")}" autocomplete="current-password" required>
    <button class="btn primary st" type="submit" id="lb">${t("열기")}</button><div class="err" id="err" role="alert"></div>
    <button class="btn ghost st" type="button" id="unlock-forget">${t("이 기기의 데이터 지우기")}</button>${versionHtml()}</form></div>`;
  $("#unlock-forget").onclick = appForgetLocked;
  $("#lf").onsubmit = async (e) => {
    e.preventDefault();
    const b = $("#lb"), err = $("#err");
    b.disabled = true;
    err.textContent = "";
    try { await DS.open($("#pw").value); } catch (ex) {
      b.disabled = false;
      err.textContent = ex.code === "wrong_password" ? t("비밀번호가 틀렸습니다") : ex.message;
      return;
    }
    enterLibrary();
  };
}

/** The password is forgotten: the scrapbook goes off this device and the first screen comes back. It may be the only copy, so a word is typed first. */
async function appForgetLocked() {
  const word = t("지우기"), type = t("지우려면 «{0}»을(를) 입력하세요", word);
  const body = t("이 기기의 스크랩북과 그 원본, 키를 모두 지우고 처음부터 시작합니다. 다른 기기에 없는 것은 되찾을 수 없습니다.");
  if ((await askText({ title: t("이 기기의 데이터 지우기"), body: body + " " + type, placeholder: word, ok: word, icon: "trash", check: async (v) => (v.trim() === word ? "" : type) })) == null) return;
  try { await DS.wipe(); } catch (e) { return toast(e.message, "err"); }
  location.replace("/");
}

/** The first screen's choice (6-boot.js `showWelcome` draws and binds it). */
const appWelcomeHtml = () => `<h2>Gleanash</h2>
  <p class="lead">${t("나만의 프라이빗 레퍼런스 이미지 스크랩북")}</p>
  <div class="stack" style="margin-top:12px"><button class="btn primary st" type="button" id="w-create">${ico("plus")}${t("새 스크랩북 만들기")}</button>
  <button class="btn st" type="button" id="w-join">${ico("connect")}${t("다른 기기에서 연결하기")}</button>
  <button class="btn ghost st" type="button" id="w-demo">${ico("image")}${t("데모 스크랩북 둘러보기")}</button></div>`;

/** The form of a new scrapbook. This device is its first one, so it keeps every original. */
const appCreateHtml = () => `<div class="mark">${ico("lock")}</div><h2>${t("새 스크랩북 만들기")}</h2>
  <p class="lead">${t("사진과 정보는 이 비밀번호로 이 기기에서 암호화된 뒤 이 기기에 저장되고, 내 다른 기기와 직접 동기화됩니다")}</p>
  <div class="group"><input id="lib-name" placeholder="${t("스크랩북 이름")}" aria-label="${t("스크랩북 이름")}" autocomplete="off" value="${esc(t("내 스크랩북"))}">
  <input type="password" id="pw" placeholder="${t("새 스크랩북 비밀번호 (8자 이상)")}" aria-label="${t("새 스크랩북 비밀번호 (8자 이상)")}" autocomplete="new-password" required>
  <input type="password" id="pw2" placeholder="${t("비밀번호 한 번 더")}" aria-label="${t("비밀번호 한 번 더")}" autocomplete="new-password" required></div>
  <div class="notice warn join-note">${ico("alert")}<div>${t("이 비밀번호를 잊으면 아무도 스크랩북을 열 수 없습니다. 꼭 따로 적어 두세요.")}</div></div>
  <div class="notice join-note">${ico("info")}<div>${t("이 기기가 스크랩북의 보관 기기가 되어 모든 원본을 둡니다. 이 기기를 잃으면 원본도 잃으니, 만든 뒤에 컴퓨터의 Gleanash도 연결해 두세요.")}</div></div>
  <button class="btn primary st" type="submit" id="lb">${t("스크랩북 만들기")}</button><div class="err" id="err" role="alert"></div>
  <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
/** Its submit (`err`, `busy`: the screen's error line and button state). */
function bindAppCreate(err, busy) {
  const back = $("#w-back");
  $("#lf").onsubmit = async (e) => {
    e.preventDefault();
    const pw = $("#pw").value;
    err("");
    if (pw.length < 8) return err(t("비밀번호는 8자 이상으로 해 주세요"));
    if (pw !== $("#pw2").value) return err(t("두 비밀번호가 다릅니다"));
    back.disabled = true;
    busy(true, t("암호 키 만드는 중…"));
    try { await DS.createHere({ name: $("#lib-name").value.trim() || t("내 스크랩북"), password: pw }); } catch (ex) {
      back.disabled = false;
      busy(false, t("스크랩북 만들기"));
      return err(ex.message);
    }
    enterLibrary();
  };
}

// ---------------------------------------------------- what this device keeps
/** The two answers as radio buttons called `name`, `role` picked: at the join (6-boot.js) and in the device list. */
function appRoleChoiceHtml(name, role) {
  const one = (r, small) => `<label class="dlg-toggle role-pick"><input type="radio" name="${name}" value="${r}" ${r === role ? "checked" : ""}><span>${esc(deviceStateLabel(r))}<small>${esc(small)}</small></span></label>`;
  return one("cache", t("미리보기와 열어 본 원본만 이 기기에 둡니다. 공간을 적게 씁니다."))
    + one("archive", t("스크랩북의 모든 원본을 이 기기에 받아 둡니다. 그만큼 공간이 필요하고, Wi-Fi에서 하는 것이 좋습니다."));
}
const appRolePicked = (root) => (root.querySelector(".role-pick input:checked") || {}).value || "cache";

/** The device list's row: what this device keeps. A device the others disconnected has nothing to choose. */
const appRoleRowHtml = (role) => (DS.member().state === "removed" ? ""
  : `<div class="list" style="margin-top:8px"><button class="nav st" id="dev-role" data-role="${esc(role)}">${ico("image")}<span class="lbl">${t("이 기기에 둘 원본")}</span><span class="cnt">${esc(deviceStateLabel(role))}</span><span class="chev">${ico("chev")}</span></button></div>`);
function bindAppRole(c) {
  const b = $("#dev-role", c);
  if (b) b.onclick = () => openAppRole();
}
/** Whether the scrapbook has another archive than this device. (One that was disconnected is none any more.) */
const appOtherArchive = () => DS.devices().some((d) => d.role === "archive" && d.current && !d.this);

function openAppRole() {
  const was = DS.me().role;
  let busy = false, free = null;
  const sh = openSheet(`<h3>${t("이 기기에 둘 원본")}</h3>${appRoleChoiceHtml("app-role", was)}
    <div class="notice" id="role-note" role="status" style="margin-top:14px" hidden></div>
    <div class="err" id="role-err" role="alert"></div>
    <div class="actions"><button class="btn st" id="role-no">${t("취소")}</button><button class="btn primary st" id="role-ok">${t("바꾸기")}</button></div>`, null, { label: t("이 기기에 둘 원본"), swallow: () => busy });
  sh.id = "app-role";
  const ok = $("#role-ok", sh), no = $("#role-no", sh), note = $("#role-note", sh);
  // What the change costs, before it is made.
  const words = (role) => {
    if (role === was) return null;
    if (role === "archive") {
      const m = DS.originalsMissing();
      const room = free == null ? "" : " " + t("이 기기에 남은 공간: {0}.", fmtSize(free));
      return m.count ? { warn: free != null && m.bytes > free, text: t("원본 {0}개({1})를 더 받습니다.", m.count, fmtSize(m.bytes)) + room } : { text: t("없는 원본은 다른 기기와 연결될 때마다 받습니다.") + room };
    }
    const kept = t("이미 받은 원본은 지워지지 않고 이 기기에 남습니다. 앞으로는 열어 본 원본만 새로 받습니다.");
    return appOtherArchive() ? { text: kept } : { warn: true, text: t("이 기기가 유일한 보관 기기입니다. 바꾸면 다른 기기에서 추가한 사진의 원본은 그 기기에만 남습니다. 먼저 컴퓨터의 Gleanash를 연결하세요.") + " " + kept };
  };
  const paint = () => {
    const w = words(appRolePicked(sh));
    ok.disabled = !w;
    note.hidden = !w;
    if (!w) return;
    note.className = "notice" + (w.warn ? " warn" : "");
    note.innerHTML = `${ico(w.warn ? "alert" : "info")}<div>${esc(w.text)}</div>`;
  };
  sh.querySelectorAll(".role-pick input").forEach((i) => (i.onchange = paint));
  paint();
  DS.diskFree().then((n) => { free = n; if (sh.isConnected && !busy) paint(); }).catch(() => {});
  no.onclick = () => closeTop();
  ok.onclick = async () => {
    const role = appRolePicked(sh);
    busy = ok.disabled = no.disabled = true;
    try { await DS.setRole(role); } catch (e) {
      busy = ok.disabled = no.disabled = false;
      $("#role-err", sh).textContent = e.message;
      return;
    }
    busy = false;
    closeLayer(sh);
    toast(role === "archive" ? t("이제 이 기기에 모든 원본을 보관합니다") : t("이제 원본은 필요할 때 받습니다"), "ok");
  };
}

// ---------------------------------------------------- the backend's events
/** Events no other screen takes (2-main.js `onSourceEvent`). */
function appEvent(ev) {
  if (ev.t === "shell") { if (ev.kind === "inbox") appShared(ev); }
  else if (ev.t === "counts") renderDrawerIfOpen();
  else if (ev.t === "space") { const s = DS.space(); safetyOnStore({ t: "space", full: !!(s.full || s.read_only) }); }
  // The backend read the scrapbook again (a new key after a disconnect): so do the screens.
  else if (ev.t === "opened") { if (APPUI.entered) refresh(); }
}
/** The sync status: what is only on this device (a cache), the screen kept on while it goes, an open info sheet. */
function appSyncChanged() {
  if (!APPUI.entered) return;
  const lo = DS.localOnly(), here = DS.onlyHere(), before = APPUI.here;
  setLocalOnlyCount(lo.total, lo);
  APPUI.here = here;
  if (before.size !== here.size || [...here].some((id) => !before.has(id))) { if (S.view === "onlyhere") refresh(); else visibleSoon(); }
  syncWakeUpdate();
  infoOrigRefresh();
}
/**
 * What was shared to the app is in the scrapbook: its folder and tags were picked in the share sheet, so this only says so.
 * `left`: that many could not be added (`errors`: why). `adding`: that many are about to be.
 */
async function appShared({ ids = [], left = 0, errors = [], adding = 0 }) {
  if (adding) return void (APPUI.entered && toast(t("공유한 항목 {0}개를 추가하는 중…", adding)));
  const w = APPUI.shared;
  w.ids.push(...ids);
  if (ids.length || left) { w.left = left; w.errors = errors; } // (what is left waits: the last run knows)
  if (!APPUI.entered || !(w.ids.length || w.left)) return;
  APPUI.shared = { ids: [], left: 0, errors: [] };
  const n = new Set(w.ids).size, why = w.errors[0] || "";
  if (n) appAdded(w.ids);
  if (w.left) return toast(n ? t("공유한 항목 {0}개를 추가했지만 {1}개는 추가하지 못했습니다. 앱을 다시 열면 또 시도합니다: {2}", n, w.left, why) : t("공유한 항목 {0}개를 추가하지 못했습니다. 앱을 다시 열면 또 시도합니다: {1}", w.left, why), "err", 8000);
  toast(t("공유한 항목 {0}개를 추가했습니다", n), "ok", 5000, { label: t("보기"), fn: () => setView("recent") });
}

// ---------------------------------------------------- adding, and files out
/**
 * After an add: what only this device has is said, the first few times (an archive has everything anyway), and what will always
 * be only here (`confirmTooBigForAdd`: how large a video is that came from the photo picker or a share shows only now).
 */
function appAdded(ids = []) {
  const big = ids.filter((id) => tooBigToSend((DS.get(id) || {}).size)).length;
  if (big) toast(t("4GiB가 넘는 파일 {0}개는 다른 기기로 보낼 수 없어 이 기기에만 있습니다", big), "err", 8000);
  else if (DS.me().role !== "archive") noteOnlyHereAdded();
}

/** Photos and videos from the system's picker, as they are in the library. */
async function appPickPhotos() {
  try {
    const files = await DS.pickPhotos();
    if (files.length) await uploadFiles(files, uploadDefaults());
  } catch (e) { toast(String((e && e.message) || e), "err"); }
}

/** Web addresses: this device fetches what is behind them (a picture, a page's preview, a paper). Ends with the "saved" sheet. */
async function appAddAddresses(urls, meta = {}) {
  const pr = lateProgress({ title: "u-title", bar: "u-bar", name: "u-name" }, urls.length, (n) => t("가져오는 중… {0}/{1}", n, urls.length));
  const ids = [];
  let failed = 0, last = null;
  for (let i = 0; i < urls.length; i++) {
    pr.step(i, urls[i]);
    try { ids.push(await DS.addAddress(urls[i], meta)); } catch (e) { failed++; last = e; }
    pr.step(i + 1, urls[i]);
  }
  const shown = await pr.done();
  await DS.reload();
  if (failed) toast(`${t("{0}개는 올리지 못했습니다", failed)}: ${last.message}`, "err");
  if (!ids.length) return;
  appAdded();
  setTimeout(() => openSavedSheet([...new Set(ids)], urls.length === 1 ? { note: urls[0] } : {}), shown ? 300 : 0);
  return ids[0];
}

/** The original of `it` is on this device; a cache gets it from another device first. */
async function appHold(it) {
  const d = await DS.call("item", { id: it.id });
  if (d.original_here) return;
  toast(t("원본을 다른 기기에서 받는 중…"));
  await DS.fetchOriginal(it, (s, info) => { if (s === "direct") toast(t("원본이 커서 직접 연결을 기다리는 중입니다")); else if (s === "offline") toast((info && info.text) || DS.whereText()); });
}
/** The original of `it` in the system's share sheet: another app, AirDrop, Photos, Files. */
async function appShareOut(it) {
  try {
    await appHold(it);
    await DS.shareOut([it.id]);
  } catch (e) { toast(String((e && e.message) || e), "err"); }
}
/** The original of the picture `it` as a Blob (the clipboard). */
async function appPicture(it) {
  await appHold(it);
  const b = await DS.heldPicture(it);
  if (!b) throw new Error(t("이 파일은 아직 이 기기에 없습니다"));
  return b;
}

// ---------------------------------------------------- off this device
/**
 * "Log out" on a device that keeps every original (`logout`), or the wipe after the others disconnected it: what goes, and
 * what may be nowhere else. With no other archive to rely on, the scrapbook's name is typed first (as 5f-tabs.js
 * `memberWipeArchive`).
 */
async function appArchiveWipe(logout = false) {
  const c = DS.counts(), n = c.all + c.trash, only = DS.soleHere(), word = DS.name() || t("지우기");
  const alone = !logout || !appOtherArchive();
  const title = logout ? t("로그아웃") : t("이 기기의 데이터 지우기"), ok = logout ? t("지우고 로그아웃") : t("지우기");
  const body = [t("이 기기의 스크랩북(항목 {0}개)과 그 원본, 키를 모두 지웁니다.", n)];
  if (alone) body.push(t("다른 기기에는 연 것과 추가한 것만 있을 수 있습니다. 다른 보관 기기에 원본이 모두 있지 않으면 지운 원본은 되찾을 수 없습니다."));
  else if (only) body.push(t("그중 {0}개는 아직 다른 보관 기기로 넘어가지 않아 되찾을 수 없습니다.", only));
  if (logout) body.push(t("로그아웃해도 이 기기는 스크랩북의 구성원으로 남습니다. 다른 기기의 기기 목록에서 이 기기의 '연결 끊기'를 하세요."));
  const type = t("지우려면 «{0}»을(를) 입력하세요", word);
  if (alone) {
    if ((await askText({ title, body: [...body, type].join(" "), placeholder: word, ok, icon: "trash", check: async (v) => (v.trim() === word ? "" : type) })) == null) return;
  } else if (!(await askConfirm({ title, body: body.join("\n"), ok, danger: true }))) return;
  try { await DS.wipe(); } catch (e) { return toast(e.message, "err"); }
  location.replace("/");
}
