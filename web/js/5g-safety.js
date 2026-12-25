// ------------------------------------------------------------------ data safety
// §1.4 out of space (the banner once), §2 recently deleted (최근 삭제: list, restore, delete now),
// §5.1 one archive only and §4.3 an archive not seen for a week (devices tab + a notice every 30 days),
// §5.3 moving to a new phone.

const SAFE = { told: false, archiveShown: false, kept: 0 };
const DAY_MS = 24 * 3600 * 1000;

// ---------------------------------------------------- §1.4 out of space
/** The store ran out of space or has room again: tell the person once, keep a banner while full. */
function safetyOnStore(e) {
  if (e.t !== "space") return;
  if (e.full && !SAFE.told) { SAFE.told = true; toast(DS.space().text, "err"); }
  if (!e.full && SAFE.told) { SAFE.told = false; toast(t("공간이 생겨 저장과 받기를 이어 갑니다"), "ok"); }
  const b = document.getElementById("space-banner");
  if (b) b.outerHTML = spaceBannerHtml(); // (its text says how much is needed)
}
function spaceText() {
  return t("이 브라우저에 저장 공간이 모자라 저장과 받기를 멈췄습니다. 다른 사이트 데이터나 이 앱의 캐시 원본을 비우면 이어 갑니다");
}
/** The out-of-space banner (the 기기 page): DS.space() — this page's store on the phone, the dispatcher's `space` on the desktop. */
function spaceBannerHtml() {
  const sp = DS.space();
  const unsaved = sp.unsaved ? `<br><small>${esc(t("변경 하나가 아직 저장되지 않았습니다. 공간이 생기면 저장됩니다"))}</small>` : "";
  return `<div class="notice danger" id="space-banner" role="alert" ${sp.full || sp.read_only ? "" : "hidden"}>${ico("alert")}<div>${esc(sp.text)}${unsaved}</div></div>`;
}

// ---------------------------------------------------- what this device stores, and clearing cached originals
// The web app, and the iPhone app while it is no archive: an archive keeps every original and has no cache to clear.
const STORAGE_UI = { data: null, at: 0, busy: false };
const storageShown = () => typeof DS.storageUsage === "function" && (!NATIVE() || DS.me().role !== "archive");
/**
 * Whether the browser keeps this app's data when space runs short (`L.persist`, 5c-install.js): a line only for "yes" and "no".
 * "unknown" (no API, or WebKit, whose false cannot be trusted) shows nothing. "no" in a Chromium tab points to installing the app.
 */
function persistLineHtml() {
  if (L.persist !== "yes" && L.persist !== "no") return "";
  const yes = L.persist === "yes";
  const text = yes ? t("브라우저가 이 앱 데이터를 공간 부족 때 지우지 않도록 보호됨") : t("브라우저가 이 앱 데이터를 공간 부족 때 지우지 않도록 보호되지 않음");
  const install = !yes && ENV.chromium && !ENV.standalone ? `<span class="note-btn"><button class="btn sm st" id="dev-persist-install">${ico("download")}${t("앱으로 설치")}</button></span>` : "";
  return `<p class="note-line" id="dev-persist-line" data-persist="${L.persist}" style="padding:4px 4px 0">${esc(text)}${install}</p>`;
}
function storageInnerHtml() {
  const d = STORAGE_UI.data;
  if (!d) return `<div class="spinner"></div>`;
  let h = `<p class="note-line" id="dev-storage-line" style="padding:4px 4px 0">${esc(t("이 기기에 저장됨: 미리보기 {0}, 원본 {1} (이 기기에만 있음 {2})", fmtSize(d.thumb), fmtSize(d.original), fmtSize(d.onlyHere)))}</p>${persistLineHtml()}`;
  if (d.quota) {
    const pct = (d.used / d.quota) * 100;
    h += `<p class="note-line" id="dev-storage-quota" style="padding:4px 4px 0">${esc(t("브라우저 할당량: {1} 중 {0} 사용 ({2}%)", fmtSize(d.used), fmtSize(d.quota), pct < 10 ? pct.toFixed(1) : Math.round(pct)))}</p>`;
  }
  return h + `<div class="actions"><button class="btn st" id="dev-clear-cache">${ico("trash")}${t("캐시된 원본 비우기")}</button></div>`;
}
/** The "저장 공간" part of the 기기 page (drawn from the last answer; bindStorage asks again when it is old). */
function storageHtml() {
  if (!storageShown()) return "";
  return `<div class="caption"><span>${t("이 기기의 저장 공간")}</span></div><div id="dev-storage">${storageInnerHtml()}</div>`;
}
async function storageRefresh() {
  if (STORAGE_UI.busy || !storageShown()) return;
  STORAGE_UI.busy = true;
  try { STORAGE_UI.data = await DS.storageUsage(); STORAGE_UI.at = Date.now(); } catch (_) { /* store closing */ } finally { STORAGE_UI.busy = false; }
  if (!NATIVE()) await readPersist(); // it can have changed since the start (installed, granted in the browser's settings)
  const box = document.getElementById("dev-storage");
  if (box) box.innerHTML = storageInnerHtml();
}
function bindStorage(c) {
  const box = $("#dev-storage", c);
  if (!box) return;
  box.onclick = (e) => {
    if (e.target.closest("#dev-clear-cache")) clearCacheUi();
    else if (e.target.closest("#dev-persist-install")) installApp();
  };
  if (Date.now() - STORAGE_UI.at > 5000) storageRefresh();
}
const clearNotReadyText = () => (NATIVE() ? t("동기화가 아직 준비되지 않아 비우지 못했습니다. 잠시 뒤 다시 시도해 주세요") : t("다른 탭이나 동기화가 아직 준비되지 않아 비우지 못했습니다. 잠시 뒤 다시 시도해 주세요"));
/** Ask what would go, confirm, drop, say how much. */
async function clearCacheUi() {
  const b = document.getElementById("dev-clear-cache");
  if (b) b.disabled = true;
  try {
    let plan;
    try { plan = await DS.cachedOriginals(); } catch (_) { return toast(clearNotReadyText(), "err"); }
    if (!plan.count) return toast(DS.caps.roles ? t("비울 수 있는 원본이 없습니다. 이 기기에만 있거나, 보관 기기가 아직 확인하지 않았거나, 이 기기가 '원본 전체 보관'일 때 받은 원본은 지우지 않습니다") : t("비울 수 있는 원본이 없습니다. 이 기기에만 있거나 보관 기기가 아직 확인하지 않은 원본은 지우지 않습니다"));
    if (!(await askConfirm({
      title: t("캐시된 원본을 비울까요?"),
      body: t("보관 기기가 확인한 원본 {0}개({1})를 이 기기에서 지웁니다. 다시 열면 보관 기기에서 받아 옵니다. 이 기기에만 있는 원본과 아직 확인되지 않은 원본은 지우지 않습니다.", plan.count, fmtSize(plan.bytes)),
      ok: t("비우기"), danger: true,
    }))) return;
    const r = await DS.clearCachedOriginals();
    toast(t("원본 {0}개({1})를 비웠습니다", r.count, fmtSize(r.bytes)), "ok");
  } catch (e) {
    toast(e && e.message === "NotReady" ? clearNotReadyText() : (e && e.message) || String(e), "err");
  } finally { await storageRefresh(); }
}

// ---------------------------------------------------- §2 recently deleted
/** Open the kept versions of each entry (library key of their epoch, or the folder key if open). */
async function keptOpened(entries) {
  return Promise.all(entries.map(async (e) => ({
    id: e.id, kind: e.kind, vers: e.vers, at: e.at,
    plains: await Promise.all(e.vers.map(async (v) => {
      const key = v.k ? K.vaults.get(v.k) : epochKey(v.e || 0);
      return key ? HCrypto.openRecord(key, e.kind, e.id, v.v) : null;
    })),
  })));
}
/** Rows of 최근 삭제: id, kind, name ("" when locked), locked, at, days left. */
async function recentlyDeletedRows() {
  if (!L.store) return [];
  const list = await keptOpened(L.store.recentlyDeleted());
  const docs = list.length ? HCore.call("merge.kept", { h: libH(), items: list.map(({ id, kind, vers, plains }) => ({ id, kind, vers, plains })) }) : [];
  const now = Date.now();
  return list.map((e, i) => {
    const d = docs[i] && docs[i].doc;
    return { id: e.id, kind: e.kind === "f" ? "folder" : "item", name: d ? d.name || "" : "", locked: !d, at: e.at, days_left: Math.max(1, Math.ceil((e.at + 30 * DAY_MS - now) / DAY_MS)) };
  });
}
/** Bring them back: one commit of new versions (a put after the delete), out of the trash. */
async function restoreDeleted(ids) {
  const kept = L.store.recentlyDeleted().filter((e) => ids.includes(e.id));
  if (!kept.length) return [];
  const items = (await keptOpened(kept)).map(({ id, kind, vers, plains }) => ({ id, kind, vers, plains }));
  const r = await writeOps(() => HCore.call("merge.kept", { h: libH(), clock: L.clock, now: Date.now(), items }).ops);
  await refreshLib();
  return r.ops.map((o) => o.id);
}
async function forgetDeleted(ids) {
  const n = await L.store.write(() => L.store.forgetDeleted(ids));
  return n;
}

/** 최근 삭제 (both platforms, through DS: this page's store on the phone, the dispatcher on the desktop). */
function openRecentlyDeleted() {
  const sh = openSheet(`<h3>${t("최근 삭제")}</h3>
    <p class="gate-body">${t("영구 삭제와 휴지통 비우기로 지운 것을 30일 동안 되살릴 수 있습니다. 이 목록은 이 기기의 것입니다. 지운 것을 받은 다른 기기에도 각자의 목록이 있습니다.")}</p>
    <div class="list" id="rd-list"><div class="spinner"></div></div>
    <div class="actions"><button class="btn st" id="rd-all">${ico("restore")}${t("모두 되살리기")}</button><button class="btn danger st" id="rd-forget-all">${ico("trash")}${t("모두 지금 지우기")}</button></div>`, null, { label: t("최근 삭제") });
  sh.id = "recently-deleted";
  const fill = async () => {
    let rows = [];
    try { rows = await DS.recentlyDeleted(); } catch (e) { toast(e.message, "err"); }
    const box = $("#rd-list", sh);
    if (!box) return;
    box.innerHTML = rows.length ? rows.map((r) => `<div class="nav rd-row" data-id="${esc(r.id)}" data-kind="${r.kind}" data-locked="${r.locked ? 1 : 0}">${ico(r.kind === "folder" ? "folder" : r.locked ? "lock" : "image")}
      <span class="lbl">${esc(r.locked ? t("잠긴 폴더의 항목") : r.name || r.id)}<br><small>${esc(fmtDate(r.at))} · ${esc(t("{0}일 남음", r.days_left))}</small></span>
      <button class="btn sm st" data-restore="${esc(r.id)}">${t("되살리기")}</button><button class="btn sm danger st" data-forget="${esc(r.id)}">${t("지금 지우기")}</button></div>`).join("")
      : `<p class="note-line" id="rd-empty">${t("최근 30일 동안 지운 것이 없습니다")}</p>`;
    $("#rd-all", sh).hidden = !rows.length;
    $("#rd-forget-all", sh).hidden = !rows.length;
    box.querySelectorAll("[data-restore]").forEach((b) => (b.onclick = async () => {
      try {
        const done = await DS.restoreDeleted([b.dataset.restore]);
        toast(done.length ? t("되살렸습니다") : t("이미 되살아 있습니다"), "ok");
      } catch (e) { toast(e.code === "Locked" || /Locked/.test(e.message) ? t("잠긴 폴더의 항목입니다. 그 폴더를 먼저 열어 주세요") : e.message, "err"); }
      fill();
    }));
    box.querySelectorAll("[data-forget]").forEach((b) => (b.onclick = async () => {
      if (!(await askConfirm({ title: t("지금 지우기"), body: t("이 기기에서는 더 이상 되살릴 수 없습니다. 다른 기기의 최근 삭제에는 남아 있을 수 있습니다."), ok: t("지금 지우기"), danger: true }))) return;
      try { await DS.forgetDeleted([b.dataset.forget]); } catch (e) { toast(e.message, "err"); }
      fill();
    }));
    $("#rd-all", sh).onclick = async () => {
      try { await DS.restoreDeleted(rows.filter((r) => !r.locked).map((r) => r.id)); toast(t("되살렸습니다"), "ok"); } catch (e) { toast(e.message, "err"); }
      fill();
    };
    // Every row, locked ones too (forgetting needs no key), in one call: hundreds of entries are one journal unit.
    $("#rd-forget-all", sh).onclick = async () => {
      const ids = rows.map((r) => r.id);
      if (!ids.length) return;
      if (!(await askConfirm({ title: t("모두 지금 지우기"), body: t("최근 삭제의 {0}개를 모두 이 기기에서 지웁니다. 더 이상 되살릴 수 없습니다. 다른 기기의 최근 삭제에는 남아 있을 수 있습니다.", ids.length), ok: t("모두 지금 지우기"), danger: true }))) return;
      try { const n = await DS.forgetDeleted(ids); toast(t("{0}개를 지웠습니다", n), "ok"); } catch (e) { toast(e.message, "err"); }
      fill();
    };
  };
  fill();
}

// ---------------------------------------------------- §5.1 one archive only
/** Devices with the archive role (from the device records). */
function archiveDevices() {
  return Object.entries((L.view && L.view.devices) || {}).filter(([, d]) => d.role === "archive");
}
/**
 * Archives this cache has not connected to for 7 days or more (the engine's `archives_unseen`,
 * docs): their word alone no longer lets it drop an original, so those
 * originals stay here. [{name, days}].
 */
function unseenArchives() {
  const u = (SYNC.st && SYNC.st.archives_unseen) || [];
  const devs = (L.view && L.view.devices) || {};
  return u.map((x) => ({
    name: (devs[x.device] && devs[x.device].name) || (x.who.startsWith("m:") && typeof memberName === "function" ? memberName(x.who.slice(2)) : "") || t("다른 기기"),
    days: x.days,
  }));
}
/**
 * The ordinary reason first (the PC was off), what this device does about it, and only then losing the computer (the 연결 끊기 of an archive that was only switched off makes it offer to delete its folder). When it is the only archive,
 * say that a 연결 끊기 does not bring the originals back.
 */
function unseenArchiveText(u) {
  const sole = DS.archives().length <= 1;
  return [
    t("보관 기기 '{0}'에 {1}일 동안 연결되지 않았습니다. 그 기기가 꺼져 있었을 뿐이라면 정상입니다. 켜면 저절로 따라잡습니다.", u.name, u.days),
    t("그동안 그 기기만 확인한 원본은 이 기기에서 지우지 않고 남겨 둡니다."),
    sole ? t("그 기기가 유일한 보관 기기입니다. 정말 잃어버렸을 때만 '연결 끊기'를 하세요. 연결을 끊어도 원본은 돌아오지 않습니다.") : t("정말 잃어버렸을 때만 기기 목록에서 그 기기의 '연결 끊기'를 하세요."),
  ].join(" ");
}
/**
 * A library none of whose devices has the archive role (every connected desktop
 * was removed, or the library was made in a browser): each original is only on the device that added it.
 */
function noArchiveBodyText() {
  const install = t("컴퓨터에 Gleanash를 설치하고 이 스크랩북에 연결하면 모든 원본이 그 컴퓨터로 복사됩니다.");
  if (DS.caps.roles) return `${t("사진 원본은 그 사진을 추가한 기기에만 있고, 그 기기를 잃으면 함께 잃습니다.")} ${install} ${t("이 기기를 '원본 전체 보관'으로 바꿔도 됩니다.")}`;
  return t("사진 원본은 그 사진을 추가한 기기에만 있고, 그 기기의 브라우저 데이터가 지워지면 잃습니다.") + " " + install;
}
function noArchiveHtml() {
  const get = DS.caps.roles ? "" : windowsGetHtml();
  return `<div class="notice warn" id="no-archive" role="status">${ico("alert")}<div><b>${esc(t("이 스크랩북에는 보관 기기가 없습니다."))}</b><br>${esc(noArchiveBodyText())}${get ? `<div class="actions">${get}</div>` : ""}</div></div>`;
}
/** What the loss of the only archive `a` ({name, kind}) costs. */
const oneArchiveText = (a) => t("원본은 보관 기기 '{0}'에만 있습니다. 그 기기를 잃으면 원본도 잃습니다.", a.name);
/** What to do about it: a phone or tablet has no backup of its own to set up, a computer has. */
const oneArchiveHelp = (a) => (a.kind === "ios" ? t("컴퓨터에 Gleanash를 설치하고 이 스크랩북에 연결하면 모든 원본이 그 컴퓨터로 복사됩니다.") : t("다른 컴퓨터에도 Gleanash를 설치해 연결하거나, 그 컴퓨터에서 백업을 설정하세요."));
/** The 기기 tab's notices: no archive at all; one archive holds every original; an archive not seen for a week. */
function safetyDevicesHtml() {
  const a = DS.archives();
  let h = spaceBannerHtml();
  if (!DESK() && !a.length) h += noArchiveHtml(); // the desktop is always an archive itself
  const unseen = DS.unseenArchives();
  for (const u of unseen) h += `<div class="notice warn archive-unseen" role="status">${ico("alert")}<div>${esc(unseenArchiveText(u))}</div></div>`;
  // One notice per archive: the one above already says it is the only one.
  if (a.length === 1 && !unseen.some((u) => u.name === a[0].name)) {
    const phone = a[0].kind === "ios"; // (what helps is said here: there is no backup to set up on it)
    h += `<div class="notice warn" id="one-archive" role="status">${ico("alert")}<div>${esc(oneArchiveText(a[0]))}${phone ? " " + esc(oneArchiveHelp(a[0]))
      : `<div class="actions"><button class="btn sm st" id="oa-backup">${t("백업 설정")}</button></div>`}</div></div>`;
  }
  return h ? h + `<div style="height:10px"></div>` : "";
}
function bindSafetyDevices(c) {
  const on = (sel, fn) => { const b = $(sel, c); if (b) b.onclick = fn; };
  bindStorage(c);
  on("#dev-storage-mode", () => openWebkitNotice()); // 5c-install.js
  // The desktop has the backup screen (7c-backup.js); the phone says where it is.
  on("#oa-backup", () => (DS.caps.backup ? openBackup() : askConfirm({ title: t("백업 설정"), body: t("백업은 원본을 가진 컴퓨터에서 설정합니다: 데스크톱 앱의 기기 목록 → 백업. 다른 디스크나 드라이브에 스크랩북 폴더를 매일 또는 매주 복사합니다."), ok: t("확인"), no: t("닫기") })));
}
/**
 * Once every 30 days (dismissable): an archive not seen for a week (originals kept here, §4.3);
 * else no archive at all; else one archive only, and no recent backup known on it.
 */
async function safetyArchiveNotice() {
  if (SAFE.archiveShown || !L.store || !L.view) return;
  const un = unseenArchives();
  if (un.length) {
    const s = await L.store.settings();
    if ((s.archiveNoticeUntil || 0) > Date.now()) return;
    SAFE.archiveShown = true;
    const ok = await askConfirm({ title: t("보관 기기에 오래 연결되지 않았습니다"), body: unseenArchiveText(un[0]), ok: t("기기 목록으로"), no: t("30일 동안 다시 묻지 않기") });
    if (!ok) { await L.store.setMeta("settings", { ...s, archiveNoticeUntil: Date.now() + 30 * DAY_MS }); return; }
    openDevices();
    return;
  }
  const a = archiveDevices();
  // No archive at all. Only once this device knows of another device: right after joining, the archive's
  // record may not have arrived yet.
  if (!a.length && Object.keys((L.view && L.view.devices) || {}).length > 1) {
    const s = await L.store.settings();
    if ((s.archiveNoticeUntil || 0) > Date.now()) return;
    SAFE.archiveShown = true;
    const ok = await askConfirm({ title: t("이 스크랩북에는 보관 기기가 없습니다."), body: noArchiveBodyText(), ok: t("기기 목록으로"), no: t("30일 동안 다시 묻지 않기") });
    if (!ok) { await L.store.setMeta("settings", { ...s, archiveNoticeUntil: Date.now() + 30 * DAY_MS }); return; }
    openDevices();
    return;
  }
  if (a.length !== 1) return;
  const meta = (L.view.meta || {})[a[0][0]] || {};
  const b = meta.backup;
  if (b && b.ok && Date.now() - (b.at || 0) < 7 * DAY_MS) return; // backed up this week
  const s = await L.store.settings();
  if ((s.archiveNoticeUntil || 0) > Date.now()) return;
  SAFE.archiveShown = true;
  const one = { name: a[0][1].name || a[0][0], kind: a[0][1].kind };
  const ok = await askConfirm({ title: t("보관 기기가 하나뿐입니다"), body: oneArchiveText(one) + "\n" + oneArchiveHelp(one), ok: t("기기 목록으로"), no: t("30일 동안 다시 묻지 않기") });
  if (!ok) { await L.store.setMeta("settings", { ...s, archiveNoticeUntil: Date.now() + 30 * DAY_MS }); return; }
  openDevices();
}

// ---------------------------------------------------- §5.3 moving to a new phone
/** Not yet on any other device: pictures, edits, every own write (F2; the engine's local_writes). */
function notYetElsewhere() {
  // The engine has not met any device since this page opened: unknown (-1), never "0, safe".
  if (!SYNC.st) return -1;
  const lo = syncLocalOnly();
  return Math.max(lo.total + (lo.writes || 0), (SYNC.st && SYNC.st.local_writes) || 0);
}
function openMovePhone() {
  let timer = 0;
  const sh = openSheet(`<h3>${t("새 폰으로 옮기기")}</h3>
    <ol class="steps" id="mv-steps">
      <li id="mv-1"><b>${t("1. 이 폰의 것을 다른 기기로 넘기기")}</b><br><small id="mv-count"></small></li>
      <li id="mv-2"><b>${t("2. 새 폰 추가")}</b><br><small>${t("새 폰에서 Gleanash Go를 열고 '스크랩북에 연결하기'로 이 코드를 넣습니다.")}</small></li>
      <li id="mv-3"><b>${t("3. 이 폰의 연결 끊기")}</b><br><small>${t("새 폰이 첫 동기화를 마치면, 이 폰을 로그아웃합니다(PC나 새 폰의 기기 목록에서 이 폰의 '연결 끊기'도 됩니다).")}</small></li>
    </ol>
    <div class="actions"><button class="btn st" id="mv-add" disabled>${ico("plus")}${t("새 폰 추가")}</button><button class="btn danger st" id="mv-out" disabled>${ico("logout")}${t("이 폰 로그아웃")}</button></div>
    <p class="note-line"><button class="btn sm st" id="mv-skip">${t("기다리지 않고 진행 (위험)")}</button></p>`, () => clearInterval(timer), { label: t("새 폰으로 옮기기") });
  sh.id = "move-phone";
  const upd = () => {
    const n = notYetElsewhere();
    const el = $("#mv-count", sh);
    if (!el) return;
    el.textContent = n < 0 ? t("아직 다른 기기와 연결되지 않아 알 수 없습니다. 보관 기기를 켜 두고 이 화면을 열어 두세요.") : n && syncRecheck() ? recheckText() : n ? t("아직 이 폰에만 있는 것 {0}개. 보관 기기를 켜 두고 이 화면을 열어 두세요.", n) : t("이 폰에만 있는 것이 없습니다. 이 폰을 잃어도 잃는 것이 없습니다.");
    el.dataset.n = String(n);
    $("#mv-add", sh).disabled = n !== 0 && !sh.dataset.skip;
    $("#mv-out", sh).disabled = n !== 0 && !sh.dataset.skip;
  };
  upd();
  timer = setInterval(upd, 1000);
  $("#mv-skip", sh).onclick = async () => {
    if (!(await askConfirm({ title: t("기다리지 않고 진행 (위험)"), body: notYetElsewhere() < 0 ? t("아직 다른 기기와 연결되지 않아 알 수 없습니다. 보관 기기를 켜 두고 이 화면을 열어 두세요.") : t("이 폰에만 있는 {0}개는 이 폰을 잃으면 함께 잃습니다.", notYetElsewhere()), ok: t("진행"), danger: true }))) return;
    sh.dataset.skip = "1";
    upd();
  };
  $("#mv-add", sh).onclick = () => openAddDevice();
  $("#mv-out", sh).onclick = () => logout();
}

// ---------------------------------------------------- the "more" sheet entries
/** How many deleted entries can be restored. The iPhone app's backend is asked when the sheet opens (`bindSafetyMore`). */
const recentlyDeletedCount = () => (NATIVE() ? SAFE.kept : L.store ? L.store.recentlyDeleted().length : 0) || "";
async function askRecentlyDeleted(sh) {
  try { SAFE.kept = (await DS.recentlyDeleted()).length; } catch (_) { return; }
  redrawSafetyMore(sh);
}
function safetyMoreHtml() {
  return `<button class="nav st" id="d-recent-deleted">${ico("history")}<span class="lbl">${t("최근 삭제")}</span><span class="cnt">${recentlyDeletedCount()}</span></button>
    ${publicPc() || NATIVE() || L.demo ? "" : `<button class="nav st" id="d-move-phone">${ico("devices")}<span class="lbl">${t("새 폰으로 옮기기")}</span></button>`}`;
}
/** Both open over the "more" sheet: closing them returns to it. */
function bindSafetyMore(sh) {
  const a = $("#d-recent-deleted", sh), b = $("#d-move-phone", sh);
  if (a) a.onclick = () => openRecentlyDeleted();
  if (b) b.onclick = () => openMovePhone();
  if (NATIVE()) askRecentlyDeleted(sh);
}
/** The "more" sheet's count of what can be restored, drawn again when it is the top again. */
function redrawSafetyMore(sh) {
  const c = $("#d-recent-deleted .cnt", sh);
  if (c) c.textContent = recentlyDeletedCount();
}
