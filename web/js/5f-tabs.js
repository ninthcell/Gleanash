// ------------------------------------------------------------------ the folder drawer, the "more" sheet, the status line
// The phone's navigation is a drawer from the left:
// the views (all, unsorted, untagged, recent, random, trash), the folder tree
// and the tags — the phone's version of the desktop sidebar. The device list
// (connection state, the devices, add device, this device's name and role,
// "compare again") is the sheet openDevices opens (5d-devices.js); the "more"
// sheet (⋯ by the title) carries view options and app settings, with 기기 at
// the top of its 설정 section.

/** Called by renderSyncIndicator (5e-sync.js) on every status change. */
let devTabSoon = 0;
function onSyncShown(o) {
  contestSeen(); // 5i-contest.js: when each device was last connected
  const tx = document.getElementById("sync-text");
  const ms = memberStatusText();
  if (tx) tx.textContent = ms || o.text;
  refreshDevSheetSoon();
  paintTempNotices(); // a temporary device connected or went
}
/** The device list sheet, if open, follows a sync or membership change. */
let devSheetFresh = false;
function refreshDevSheetSoon(force) {
  if (!devSheet) return;
  if (force) devSheetFresh = true; // a member left: redraw even while its button has the focus
  if (devTabSoon) return;
  devTabSoon = requestAnimationFrame(() => {
    devTabSoon = 0;
    const f = devSheetFresh;
    devSheetFresh = false;
    renderDevSheet(f);
  });
}

/** The "original being fetched" pill in the viewer: "원본 받는 중 · PC에서  1.1 / 1.8 MB" and a bar. */
function viewerFetchHtml(it, info) {
  let from = null;
  for (const p of DS.sync().peers) for (const x of p.transfers || []) if (x.id === it.id && x.kind === "original" && !x.out) from = p;
  const title = from ? t("원본 받는 중 · {0}에서", peerName(from)) : t("원본을 다른 기기에서 받는 중…");
  const pct = info.total ? Math.floor((100 * info.done) / info.total) : 0;
  const mb = (n) => (n / 1048576).toFixed(1);
  return `<div class="vs-row"><b>${esc(title)}</b><span>${info.total ? `${mb(info.done)} / ${mb(info.total)} MB` : ""}</span></div>
    <div class="bar" role="progressbar" aria-label="${esc(t("원본 받는 중"))}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct}"><i style="width:${pct}%"></i></div>`;
}

// ---------------------------------------------------- folder drawer (the phone's navigation)
/** The drawer's body: views, the folder tree, old folder keys and the tags. */
function foldersNavHtml() {
  const cn = DS.counts(), fl = DS.folders().filter((f) => !f.parent || !isClosed(f.parent)); // not the folders inside a closed locked folder
  const nav = (v, icon, label, count) => `<button class="nav st ${S.view === v ? "on" : ""}" data-v="${esc(v)}" ${S.view === v ? 'aria-current="true"' : ""}>${ico(icon)}<span class="lbl">${esc(label)}</span><span class="cnt">${count ?? ""}</span></button>`;
  const tree = (pid, depth) => childrenOf(pid).map((f) => {
    const kids = childrenOf(f.id).length > 0, open = S.openFolders.has(f.id), closed = f.locked && !f.open;
    const color = folderColorStyle(f.color);
    return `<button class="nav st ${S.view === "folder:" + f.id ? "on" : ""}" data-folder="${esc(f.id)}" ${closed ? `data-locked="${esc(f.id)}"` : `data-v="folder:${esc(f.id)}"`} style="padding-left:${14 + depth * 20}px">
        <span class="tw ${open ? "open" : ""}" data-tw="${esc(f.id)}" role="button" aria-label="${esc(f.name)}" aria-expanded="${open}" style="visibility:${kids ? "visible" : "hidden"}">${ico("chev")}</span>
        <span class="fi" ${color}>${ico(f.locked ? (closed ? "lock" : "unlock") : "folder")}</span><span class="lbl">${esc(f.name)}</span><span class="cnt">${closed ? t("잠김") : folderCount(f.id)}</span></button>` +
      (kids && open ? tree(f.id, depth + 1) : "");
  }).join("");
  const tags = tagCounts();
  const olds = DS.oldKeys();
  return `<div class="list">
      ${nav("all", "all", viewName("all"), cn.all)}
      ${nav("uncat", "uncat", t("분류되지 않음"), cn.uncat)}
      ${nav("untagged", "untag", t("태그 없음"), cn.untagged)}
      ${nav("recent", "clock", t("최근 추가"), "")}
      ${nav("random", "shuffle", t("무작위"), "")}
      ${nav("trash", "trash", t("휴지통"), cn.trash)}
    </div>
    <div class="caption with-btn"><span>${t("폴더 ({0})", fl.length)}</span><button class="rbtn sm st" id="d-newfolder" aria-label="${t("새 폴더")}" title="${t("새 폴더")}">${ico("folderPlus")}</button></div>
    <div class="list">${tree(null, 0) || `<div class="row" style="color:var(--muted)">${t("폴더가 없습니다")}</div>`}</div>
    ${olds.length || DS.openVaults() ? `<div class="list" style="margin-top:10px">
      ${olds.map((o) => `<button class="nav st" data-oldkey="${esc(o.kid)}">${ico("key")}<span class="lbl">${esc(t("그림 {0}개가 '{1}' 폴더의 예전 비밀번호로 암호화되어 있습니다", o.items, o.name))}<br><small>${t("예전 비밀번호 입력…")}</small></span></button>`).join("")}
      ${DS.openVaults() ? `<button class="nav st" id="d-relock">${ico("lock")}<span class="lbl">${t("열어 둔 잠금 폴더 다시 잠그기")}</span></button>` : ""}</div>` : ""}
    <div class="caption"><span>${t("모든 태그")} (${tags.length})</span></div>
    <div class="list">${tags.length ? tags.map(([tg, n]) => `<button class="nav st ${S.view === "tag:" + tg ? "on" : ""}" data-v="tag:${esc(tg)}">${ico("tag")}<span class="lbl">${esc(tg)}</span><span class="cnt">${n}</span></button>`).join("")
      : `<div class="row" style="color:var(--muted)">${t("아직 태그가 없습니다")}</div>`}</div>`;
}
/** Bind the drawer's rows; `redraw` draws the drawer again (its place, not the library's). */
function bindFoldersNav(c, redraw) {
  c.querySelectorAll("[data-tw]").forEach((tw) => (tw.onclick = (e) => {
    e.stopPropagation();
    const id = tw.dataset.tw;
    if (S.openFolders.has(id)) S.openFolders.delete(id); else S.openFolders.add(id);
    localStorage.setItem("openFolders", JSON.stringify([...S.openFolders]));
    redraw();
  }));
  c.querySelectorAll("[data-v]").forEach((b) => (b.onclick = () => setView(b.dataset.v)));
  c.querySelectorAll("[data-locked]").forEach((b) => (b.onclick = () => unlockFolder(b.dataset.locked)));
  $("#d-newfolder", c).onclick = () => newFolderAsk();
  c.querySelectorAll("[data-oldkey]").forEach((b) => (b.onclick = () => oldKeyAsk(b.dataset.oldkey)));
  const rl = $("#d-relock", c);
  if (rl) rl.onclick = () => relockAllNow();
  bindRowMenus(c);
}

// ---------------------------------------------------- the drawer rows' menus
// A long press on a folder, a tag or the trash in the drawer opens, as a sheet, the menu a right-click opens on
// the same row of the desktop sidebar (folderMenuItems, tagMenuItems, trashMenuItems in 7-desktop.js).
/** How long a press is held before the menu opens, and how far the finger may wander meanwhile (the grid's numbers). */
const ROW_PRESS_MS = 450, ROW_PRESS_SLOP = 10;
/** The menu of a drawer row: {title, items}, or null when the row has none. */
function drawerRowMenu(row) {
  const fid = row.dataset.folder, v = row.dataset.v || "";
  if (fid) { const f = folderOf(fid), items = folderMenuItems(fid); return f && items ? { title: f.name, items } : null; }
  if (v.startsWith("tag:")) return { title: "#" + v.slice(4), items: tagMenuItems(v.slice(4)) };
  if (v === "trash") return { title: t("휴지통"), items: trashMenuItems() };
  return null;
}
/**
 * Long press and the context menu (a mouse's right button, Android's own long press, the keyboard's menu key) on the rows
 * of `c` open the row's menu. Bound once per container: the drawer draws its rows again on every sync.
 */
function bindRowMenus(c) {
  if (c._rowMenus) return;
  c._rowMenus = true;
  let timer = 0, press = null, fired = false;
  const rowAt = (el) => { const r = el && el.closest && el.closest("[data-folder], [data-v]"); return r && c.contains(r) && drawerRowMenu(r) ? r : null; };
  const stop = () => { clearTimeout(timer); timer = 0; press = null; };
  // The release that ends a long press raises a click where the finger is: on the row (it would choose the folder) or
  // on the new sheet's scrim (it would close the menu at once). Swallow that one click, wherever it lands. Only a
  // trusted click can be that release (a script's click() is not one), and a new gesture or a cancelled touch ends
  // the window, so a later tap is never swallowed.
  let swallowClick = null, swallowUp = null, swallowTimer = 0;
  const unswallow = () => {
    if (swallowClick) window.removeEventListener("click", swallowClick, true);
    if (swallowUp) window.removeEventListener("pointerup", swallowUp, true);
    window.removeEventListener("pointerdown", unswallow, true);
    window.removeEventListener("pointercancel", unswallow, true);
    clearTimeout(swallowTimer);
    swallowClick = swallowUp = null; swallowTimer = 0;
  };
  const armSwallow = () => {
    unswallow();
    swallowClick = (e) => { if (!e.isTrusted) return; e.preventDefault(); e.stopPropagation(); unswallow(); };
    swallowUp = () => { swallowTimer = setTimeout(unswallow, 400); };
    window.addEventListener("click", swallowClick, true);
    window.addEventListener("pointerup", swallowUp, true);
    window.addEventListener("pointerdown", unswallow, true);
    window.addEventListener("pointercancel", unswallow, true);
  };
  const open = (row, held) => {
    stop();
    const m = drawerRowMenu(row);
    if (!m) return;
    fired = true;
    if (held) armSwallow();
    if (navigator.vibrate) navigator.vibrate(15);
    menuSheet(m.title, m.items);
  };
  c.addEventListener("pointerdown", (e) => {
    stop();
    unswallow();
    fired = false;
    if (e.pointerType === "mouse" && e.button !== 0) return;
    const row = rowAt(e.target);
    if (!row) return;
    press = { x: e.clientX, y: e.clientY, row };
    timer = setTimeout(() => open(row, true), ROW_PRESS_MS);
  });
  c.addEventListener("pointermove", (e) => { if (press && Math.hypot(e.clientX - press.x, e.clientY - press.y) > ROW_PRESS_SLOP) stop(); });
  c.addEventListener("pointerup", () => { if (timer) stop(); });
  c.addEventListener("pointercancel", stop); // the list scrolls, or the drawer is being swiped closed
  c.addEventListener("contextmenu", (e) => {
    const row = rowAt(e.target);
    if (!row) return;
    e.preventDefault(); // no browser menu over a row
    if (!fired) open(row, !!press); // Android raises it about when our timer fires: one menu
  });
}
/**
 * showMenu's items (7-desktop.js) as a phone sheet: one list per group between "-", a row of colours for {colors}.
 * A choice closes the sheet first; its action runs once the sheet is gone (it may open a sheet of its own).
 */
function menuSheet(title, items) {
  const groups = [[]];
  items.forEach((it, i) => { if (it === "-") groups.push([]); else groups[groups.length - 1].push([it, i]); });
  const row = ([it, i]) => {
    if (it.colors) return `<div class="mrow colors" role="group" aria-label="${t("색")}">${FOLDER_COLORS.map((c) => `<button class="st ${it.current === c ? "on" : ""}" data-color="${c}" aria-label="${c || t("없음")}" style="--c:${c || "transparent"}"></button>`).join("")}</div>`;
    if (it.stars !== undefined) return ""; // only an item's menu has stars; the drawer's rows are not items
    const [label, icon, , o = {}] = it;
    return `<button class="nav st ${o.danger ? "danger" : ""}" data-i="${i}" ${o.disabled ? "disabled" : ""}>${icon ? ico(icon) : '<span class="ic"></span>'}<span class="lbl">${esc(label)}</span></button>`;
  };
  const sh = openSheet(`<h3>${esc(title)}</h3>${groups.filter((g) => g.length).map((g) => `<div class="list">${g.map(row).join("")}</div>`).join("")}`, null, { cls: "menu-sheet", label: title });
  sh.id = "row-menu";
  const run = (fn) => { closeLayer(sh); whenSettled(fn); };
  sh.querySelectorAll("[data-i]").forEach((b) => (b.onclick = () => run(items[+b.dataset.i][2])));
  const co = items.find((x) => x && x.colors);
  sh.querySelectorAll("[data-color]").forEach((b) => (b.onclick = () => run(() => co.onColor(b.dataset.color))));
  return sh;
}

/** The drawer is open (from mount until its close animation ends). */
let drawerOpen = false;
/** Put the drawer and its scrim in the document; commitDrawer then makes it a layer. */
function mountDrawer() {
  if (DESK() || drawerOpen) return null;
  drawerOpen = true;
  const scrim = document.createElement("div");
  scrim.className = "scrim drawer-scrim";
  const d = document.createElement("aside");
  d.className = "drawer";
  d.id = "drawer";
  d.tabIndex = -1;
  d.setAttribute("role", "dialog");
  d.setAttribute("aria-modal", "true");
  d.setAttribute("aria-label", t("메뉴"));
  d.innerHTML = `<div class="drawer-in" id="drawer-in"></div>`;
  document.body.append(scrim, d);
  document.documentElement.classList.add("drawer-shown"); // locks the page (style.css)
  renderDrawer();
  scrim.onclick = () => closeTop();
  bindDrawerWipe(d, d); bindDrawerWipe(d, scrim); // the drawer follows a left swipe on itself or on the scrim beside it
  const h = { scrim, d, toggle: $("#b-drawer"), closed: false };
  requestAnimationFrame(() => {
    if (h.closed) return;
    scrim.classList.add("open");
    d.classList.add("open");
  });
  return h;
}
/** The drawer is open now: back closes it. */
function commitDrawer(h) {
  if (!h || h.closed) return;
  if (h.toggle) h.toggle.setAttribute("aria-expanded", "true");
  pushLayer(() => unmountDrawer(h), { el: h.d });
  setTimeout(() => { if (!h.closed && h.d.isConnected) h.d.focus({ preventScroll: true }); }, 60);
}
/**
 * Whether the last input was a key press. Focus goes back to the menu button when the drawer closes; that
 * programmatic focus shows the focus ring only after a key press, never after a touch or mouse gesture
 * (a swipe left a black ring on the round button on Android).
 */
let lastInputWasKey = false;
document.addEventListener("keydown", () => { lastInputWasKey = true; }, true);
document.addEventListener("pointerdown", () => { lastInputWasKey = false; }, true);

/** Closing: the drawer slides out. */
function unmountDrawer(h) {
  if (!h || h.closed) return;
  h.closed = true;
  const byKey = lastInputWasKey;
  h.scrim.classList.remove("open");
  h.d.classList.remove("open");
  setTimeout(() => {
    document.documentElement.classList.remove("drawer-shown");
    h.scrim.remove();
    h.d.remove();
    drawerOpen = false;
    if (h.toggle) h.toggle.setAttribute("aria-expanded", "false");
    if (h.toggle && h.toggle.isConnected) h.toggle.focus({ preventScroll: true, focusVisible: byKey });
  }, 260);
}
/** Open the folder drawer: a right swipe on the library, or the toolbar's toggle. */
function openDrawer() {
  if (DESK() || drawerOpen) return;
  const h = mountDrawer();
  if (h) commitDrawer(h);
}
/** Draw the open drawer's body (a folder or tag changed). */
function renderDrawer() {
  const c = $("#drawer-in");
  if (!c) return;
  const top = c.scrollTop; // a sync's redraw keeps the place being looked at
  c.innerHTML = `<div class="drawer-head"><h2>${esc(DS.name() || t("스크랩북"))}</h2></div>${foldersNavHtml()}`;
  bindFoldersNav(c, renderDrawer);
  c.scrollTop = top;
}
function renderDrawerIfOpen() { if (drawerOpen) renderDrawer(); }
/**
 * A left swipe closes the drawer (the other way the library's swipe opens it). `el` is where the touch
 * lands: the drawer itself or the scrim beside it (the empty page, where a tap already closes it).
 * The drawer follows the finger in both cases.
 */
function bindDrawerWipe(d, el) {
  let drag = null, moved = false, swallowTimer = 0;
  // A swipe that ends over a row still raises a click there: swallow it.
  const swallowClick = (e) => {
    e.preventDefault(); e.stopPropagation();
    clearTimeout(swallowTimer);
    window.removeEventListener("click", swallowClick, true);
  };
  const arm = () => {
    clearTimeout(swallowTimer);
    window.addEventListener("click", swallowClick, true);
    swallowTimer = setTimeout(() => window.removeEventListener("click", swallowClick, true), 500);
  };
  const reset = () => { d.classList.remove("dragging"); d.style.transform = ""; };
  const begin = (e) => {
    if (e.pointerType === "mouse" || e.button > 0) return;
    drag = { x: e.clientX, y: e.clientY, id: e.pointerId, dx: 0, samples: [] };
    moved = false;
  };
  const move = (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
    drag.dx = dx;
    if (!moved) {
      if (Math.hypot(dx, dy) < 8) return;
      if (dx > 0 || Math.abs(dx) <= Math.abs(dy)) { drag = null; return; } // only a leftward swipe
      moved = true;
      el.setPointerCapture(e.pointerId);
      d.classList.add("dragging");
    }
    drag.samples.push({ t: performance.now(), pos: e.clientX });
    if (drag.samples.length > 8) drag.samples.shift();
    if (e.cancelable) e.preventDefault();
    d.style.transform = `translateX(${Math.max(dx, -d.offsetWidth)}px)`;
  };
  const end = (e, commit) => {
    if (!drag || e.pointerId !== drag.id) return;
    const g = drag;
    drag = null;
    reset();
    if (!moved) return;
    if (!commit) return; // a cancelled gesture snaps back open
    const v = dragVelocity(g.samples, e.clientX ?? g.x, performance.now());
    const closes = -g.dx >= 72 || v < -0.5;
    // On the scrim a click is a plain tap that closes the drawer: a short swipe that snaps back must not
    // swallow the next one (it looked like the tap was refused).
    if (closes || el === d) arm();
    if (closes) closeTop();
  };
  el.addEventListener("pointerdown", begin);
  el.addEventListener("pointermove", move);
  el.addEventListener("pointerup", (e) => end(e, true));
  el.addEventListener("pointercancel", (e) => end(e, false));
}
/** "새 폴더": inside the folder being viewed, or at the top (asked). */
async function newFolderAsk() {
  const cur = S.view.startsWith("folder:") && folderOf(S.view.slice(7)) ? S.view.slice(7) : null;
  const name = await askText({ title: t("새 폴더 이름"), icon: "folderPlus", ok: t("새 폴더") });
  if (!name || !name.trim()) return;
  const parent = cur && (await askConfirm({ title: t("'{0}' 안에 만들까요?", folderOf(cur).name), ok: t("안에 만들기"), no: t("맨 위에 만들기") })) ? cur : null;
  try { await DS.createFolder(name, parent); refresh(); renderDrawerIfOpen(); } catch (e) { toast(e.message, "err"); }
}
/** An old folder password some items still need. */
async function oldKeyAsk(kid) {
  const o = DS.oldKeys().find((x) => x.kid === kid);
  if (!o) return;
  const pw = await askText({ title: t("'{0}' 폴더의 예전 비밀번호", o.name), icon: "key", password: true, autocomplete: "current-password", busy: t("여는 중…"),
    check: async (pw) => ((await DS.oldKey(o.kid, pw)) ? "" : t("폴더 비밀번호가 틀렸습니다")) });
  if (pw) { toast(t("예전 비밀번호로 열어 지금 키로 다시 암호화했습니다"), "ok"); refresh(); renderDrawerIfOpen(); }
}
async function relockAllNow() { const r = await DS.relockAll(); refresh(); renderDrawerIfOpen(); relockToast(r); }

// ---------------------------------------------------- device list (the phone's 설정 → 기기 and the desktop's dialog)
// Nobody picks a role: the app fixes it, and a device row says what the device holds.
/** The status a device row shows: an archive has every original, the others fetch an original when it is opened. */
const deviceStateLabel = (role) => (role === "archive" ? t("원본 전체 보관") : t("필요할 때 받기"));
/** One line under "이 기기 · name": what this device holds. */
const thisDeviceNote = (role) => (role === "archive" ? t("이 기기는 스크랩북의 모든 원본을 보관합니다.") : t("이 기기에는 미리보기와 열어 본 원본만 있습니다. 원본은 보관 기기에서 받아 옵니다."));
/** One device: the first letter of its name with its connection dot, kind · state · connection, transfers, 연결 끊기. */
function deviceRowHtml(d) {
  const label = deviceDisplayName(d);
  const name = d.this ? t("{0} (이 기기)", label) : label;
  const state = d.this ? "" : !d.connected ? "off" : d.sync === "diverged" ? "err" : d.sync !== "in_sync" || d.transfers.length ? "busy" : "ok";
  const conn = d.connected ? `${d.path === "direct" ? t("직접 연결") : t("릴레이 경유")} · ${esc(syncLabel(d.sync))}` : d.this ? "" : t("오프라인");
  const tr = d.transfers.map(transferHtml).join("");
  // A direct data channel is open (net.js "path" direct, 5h-lanhelp.js): said plainly.
  const direct = d.connected && d.path === "direct" ? `<br><small class="dev-direct-ok">${esc(t("{0} · 직접 연결됨", label))}</small>` : "";
  // Who introduced it stays internal (not shown), and 연결 끊기: only for members of my epoch, never this device.
  const disc = d.canDisconnect && !publicPc() ? `<button class="btn sm st" data-disc="${esc(d.member)}" data-name="${esc(label)}">${t("연결 끊기")}</button>` : "";
  const kind = deviceKindLabel(d.kind);
  // A temporary device of the public-PC mode.
  const temp = d.temp ? `<br><small class="dev-temp">${esc(t("임시 · 공용 PC"))}${d.this || d.connected ? "" : " · " + esc(t("탭이 닫혔으면 다시 쓰이지 않습니다"))}</small>` : "";
  // The library moved to another relay and this device is still on the old one.
  const oldRelay = typeof relayDeviceOld === "function" && relayDeviceOld(d) ? ` · <span class="dev-old-relay">${esc(t("옛 릴레이에 있음"))}</span>` : "";
  const behind = d.behind ? ` · <span class="dev-behind">${esc(t("새 키 받기 전"))}</span>` : "";
  return `<div class="nav dev-row" data-dev="${esc(d.id)}" ${d.member ? `data-member="${esc(d.member)}"` : ""} ${d.connected ? `data-sync="${d.sync}" data-path="${d.path}"` : ""}><span class="av" aria-hidden="true">${esc(initial(label))}${state ? `<i class="st-dot" data-state="${state}"></i>` : ""}</span>
      <span class="lbl">${esc(name)}<br><small>${kind} · ${deviceStateLabel(d.role)}${conn ? " · " + conn : ""}${oldRelay}${behind}</small>${temp}${direct}${tr}</span>
      ${d.sync === "diverged" ? `<button class="btn sm danger st" data-again>${t("다시 비교")}</button>` : ""}${disc}</div>`;
}
/**
 * Originals that are still only on this device (added here, no archive has confirmed them): the engine does not drop them
 * (invariant 6), so they stay until an archive has them. Nothing for an archive, or when there are none.
 */
function onlyHereHtml(role) {
  const n = role === "archive" ? 0 : (DS.localOnly().pictures || 0);
  // A line that opens the view of them, with the sign of the cards in it.
  return n ? `<div class="list" style="margin-top:8px"><button class="nav st" id="dev-only-here"><span class="lbl">${withIcon(t("카드에 {1} 표시가 있는 사진 {0}개는 보관 기기가 받아 확인할 때까지 이 기기에만 있습니다.", n, ONLY_HERE_MARK))}</span><span class="chev">${ico("chev")}</span></button></div>` : "";
}
/**
 * Large originals only on this device, with an archive connected through the relay tunnel only: the tunnel carries
 * originals up to 10 MiB, so these wait for a direct (same Wi-Fi) path.
 * The rule is unchanged; this only says it. Nothing for an archive, on the desktop, or when none is held back.
 */
function blockedHtml(role) {
  const b = role === "archive" || DESK() ? null : DS.localOnly().blocked;
  if (!b || !b.n) return "";
  return `<p class="note-line" id="dev-local-blocked" style="padding:4px 4px 0">${esc(t("큰 동영상 {0}개({1})는 보관 기기와 같은 Wi-Fi에 있을 때만 넘어갑니다", b.n, fmtSize(b.bytes)))}${NATIVE() ? "" : `<span class="note-btn"><button class="btn sm st" id="dev-blocked-help">${t("직접 연결 도움말")}</button></span>`}</p>`;
}
/**
 * "원본 보내기 잠시 멈춤": on a web device (a cache), a switch that keeps the originals added here from going to
 * another device for now, for cellular data. Previews and records still go. Off by default; the state comes from the
 * settings once read (bindDevicesTab). Nothing in a native app, for an archive, in the demo or on a public PC.
 */
function holdOriginalsHtml(role) {
  if (role === "archive" || NATIVE() || L.demo || publicPc()) return "";
  const n = DS.localOnly().pictures || 0;
  const on = !!SYNC.holdOriginals;
  return `<label class="dlg-toggle" id="dev-hold-row" style="margin-top:8px"><input type="checkbox" id="dev-hold" ${on ? "checked" : ""}><span>${t("원본 보내기 잠시 멈춤")}<br><small id="dev-hold-note">${esc(on && n ? t("멈춰 두어 사진 {0}개의 원본이 보관 기기로 넘어가지 않고 있습니다. 끄면 이어서 보냅니다.", n) : t("셀룰러 데이터를 아끼려면 켜 두세요. 이 기기에서 추가한 사진의 원본을 다른 기기로 보내지 않습니다. 미리보기와 정리한 내용은 계속 보냅니다."))}</small></span></label>`;
}
/** The device list (설정 → 기기, the desktop's dialog): notices, the devices, add device, this device's name, compare again. */
function devicesBodyHtml() {
  const st = DS.sync(), me = DS.me();
  // The safety notices (5g-safety.js, through DS): out of space, an archive not seen for a week, one archive only.
  const temps = tempNoticeHtml(staleTempDevices(DS.devices(), Date.now()).length);
  return `${onlyHereAlertHtml()}${memberBannerHtml()}${relayHelpHtml(st)}${safetyDevicesHtml()}${temps ? temps + `<div style="height:10px"></div>` : ""}
    ${st.s === "err" ? `<div class="notice danger" id="dev-diverged" role="alert">${ico("alert")}<div class="copyable">${esc(st.text)}<br><button class="btn sm danger strong st" data-again>${t("다시 비교")}</button></div></div><div style="height:10px"></div>` : ""}
    <div class="group" ${st.remote || st.wanted || st.error ? "" : "hidden"}>
      ${st.remote ? `<div class="row"><small>${t("이 탭은 다른 탭의 연결을 같이 씁니다")}</small></div>` : ""}
      ${st.wanted ? `<div class="row"><small>${t("받을 파일 {0}개 (그중 {1}개는 지금 연결된 기기에 없음)", st.wanted, st.parked || 0)}</small></div>` : ""}
      ${st.error ? `<div class="row danger" role="alert"><small class="copyable" style="color:inherit">${esc(t("마지막 오류: {0}", st.error))}</small></div>` : ""}
    </div>
    <div class="caption" style="padding-top:6px"><span>${t("기기 목록")}</span></div>
    <div class="list" id="dev-tab-list">${DS.devices().map(deviceRowHtml).join("")}</div>
    <p class="note-line" id="dev-list-note" style="padding:8px 4px 0">${t("사진 원본은 '원본 전체 보관' 기기에 모두 있습니다. 다른 기기는 미리보기를 보여 주고, 원본은 열 때 받아 옵니다.")}</p>
    <div class="actions">${publicPc() ? "" : `<button class="btn primary st" id="dev-add">${ico("plus")}${t("기기 추가")}</button>`}<button class="btn st" id="dev-rename">${ico("edit")}${t("이 기기 이름")}</button></div>
    <div class="caption"><span>${t("이 기기")} · ${esc(me.name)}</span></div>
    <p class="note-line" id="dev-this-note" style="padding:8px 4px 0">${thisDeviceNote(me.role)}</p>
    ${DS.caps.roles ? appRoleRowHtml(me.role) : ""}
    ${onlyHereHtml(me.role)}
    ${blockedHtml(me.role)}
    ${holdOriginalsHtml(me.role)}
    ${webkitStorageRowHtml()}
    ${storageHtml()}
    <div class="stack" style="margin-top:16px"><button class="btn st" id="dev-again">${ico("refresh")}${t("다시 비교")}</button>${NATIVE() ? "" : `<button class="btn st" id="dev-lan-help">${ico("info")}${t("직접 연결 도움말")}</button>`}</div>
    ${DS.caps.backup ? backupDevicesHtml() : ""}`;
}
function bindDevices(c, redraw) {
  bindMemberBanner(c, redraw);
  bindRelayHelp(c);
  bindSafetyDevices(c);
  bindTempNotice(c);
  if (DS.caps.backup) bindBackupDevices(c);
  if (DS.caps.roles) bindAppRole(c); // 5k-app.js
  c.querySelectorAll("[data-disc]").forEach((b) => (b.onclick = (e) => { e.stopPropagation(); openDisconnect(b.dataset.disc, b.dataset.name); }));
  const again = () => { DS.compareAgain(); toast(t("모든 기록을 다시 비교합니다"), "ok"); };
  $("#dev-again", c).onclick = again;
  const lanHelp = $("#dev-lan-help", c);
  if (lanHelp) lanHelp.onclick = () => openLanHelp("both");
  const onlyHere = $("#dev-only-here", c), onlyHereView = $("#dev-only-here-view", c);
  if (onlyHere) onlyHere.onclick = openOnlyHereView;
  if (onlyHereView) onlyHereView.onclick = openOnlyHereView;
  const hold = $("#dev-hold", c);
  if (hold) {
    // Another tab may hold the engine: the stored setting is the truth.
    L.store.settings().then((s) => { if (!hold.matches(":focus")) hold.checked = !!s.holdOriginals; }).catch(() => {});
    hold.onchange = async () => {
      try { await syncHoldOriginals(hold.checked); toast(hold.checked ? t("원본 보내기를 멈췄습니다") : t("원본을 다시 보냅니다"), "ok"); } catch (e) { toast(e.message, "err"); }
    };
  }
  const blockedHelp = $("#dev-blocked-help", c);
  if (blockedHelp) blockedHelp.onclick = () => openLanHelp("both");
  c.querySelectorAll("[data-again]").forEach((b) => (b.onclick = again));
  const add = $("#dev-add", c);
  if (add) add.onclick = () => openAddDevice();
  $("#dev-rename", c).onclick = async () => {
    const n = await askText({ title: t("이 기기 이름"), value: DS.me().name, icon: "edit" });
    if (!n || !n.trim()) return;
    try { await DS.renameDevice(n.trim()); refresh(); redraw(); } catch (e) { toast(e.message, "err"); }
  };
}
// ---------------------------------------------------- 연결 끊기
/** A member's name from the device records that name it. */
const memberName = (m) => DS.memberName(m);
/** The status line while following ("키를 바꾸는 중 · 다시 받는 중 {0}%"), or "". */
function memberStatusText() {
  const m = DS.member();
  if (contestAsking()) return t("동기화 멈춤 · 선택 필요"); // 5i-contest.js
  if (m.state === "following") return m.progress == null && DS.kind !== "wasm" ? t("키를 바꾸는 중") : t("키를 바꾸는 중 · 다시 받는 중 {0}%", m.progress == null ? 100 : m.progress);
  if (m.state === "removed") return t("연결이 끊긴 기기");
  if (needsRepair(m)) return t("동기화 멈춤 · 다시 연결 필요");
  return "";
}
let memberShown = "";
/** The membership state changed: the status line, the device sheet, the removed screen once per state. */
function onMemberChanged() {
  const st = DS.member().state;
  if (DS.ready()) renderSyncIndicator();
  contestUi();
  refreshDevSheetSoon(true);
  paintTempNotices();
  if (DESK()) deskMemberChanged();
  if (st === "removed" && memberShown !== "removed" && DS.ready() && document.getElementById("content")) openRemovedScreen();
  memberShown = st;
  lostBranchWatch();
}
/** A member of the winning branch admits this device again by itself: the screen only if that does not happen for this long. */
const LOST_BRANCH_MS = globalThis.GLEANASH_LOST_BRANCH_MS || 60000;
let lostTimer = 0, lostShown = false;
function lostBranchWatch() {
  if (!needsRepair(DS.member())) {
    clearTimeout(lostTimer);
    lostTimer = 0;
    lostShown = false;
    const sh = document.getElementById("member-lost-sheet");
    if (sh) closeLayer(sh);
  } else if (!lostTimer && !lostShown) {
    lostTimer = setTimeout(() => {
      lostTimer = 0;
      if (!needsRepair(DS.member()) || !DS.ready() || !document.getElementById("content")) return;
      lostShown = true;
      openLostBranchScreen();
    }, LOST_BRANCH_MS);
  }
}
/** Waiting until a code brings it back in: its branch lost, or the others do not know it (a restored backup). */
const needsRepair = (m) => m.lostBranch || m.unknown;
const lostBranchTitle = () => t("다른 기기에서 다시 연결하세요");
const lostBranchText = () => t("연결 끊기가 서로 다른 기기에서 따로 이루어져, 남은 기기들이 이 기기를 아직 모릅니다. 그래서 새 변경을 받지 못합니다. 이 기기를 추가했던 기기가 켜지면 저절로 다시 연결됩니다. 안 되면 다른 기기의 '기기 추가' 코드를 '다시 연결'에 넣으세요. 거절되면 코드를 보여 주는 기기에서 '처음 보는 기기 연결'을 켜 주세요. 이 기기에 있는 것은 그대로 남습니다.");
const unknownText = () => t("백업에서 복원한 PC는 다른 기기들에게 처음 보는 기기입니다. 연결을 끊은 적이 있는 스크랩북이라서, 다시 연결하기 전에는 새 변경을 받지 못합니다. 다른 기기의 '기기 추가'에서 '처음 보는 기기 연결'을 켜고, 그 코드를 여기의 '다시 연결'에 넣으세요. 이 기기에 있는 것은 그대로 남습니다.");
const needsRepairText = () => (DS.member().unknown ? unknownText() : lostBranchText());
function openLostBranchScreen() {
  if (document.getElementById("member-lost-sheet")) return;
  const sh = openSheet(`<div class="dialog"><span class="dlg-ic danger">${ico("alert")}</span><h3>${esc(lostBranchTitle())}</h3>
    <p class="body-text">${esc(needsRepairText())}</p>
    <div class="stack"><button class="btn primary st" id="lost-repair">${t("다시 연결")}</button>
    <button class="btn st" id="lost-close">${t("닫기")}</button></div></div>`, null, { cls: "dlg", label: lostBranchTitle() });
  sh.id = "member-lost-sheet";
  $("#lost-repair", sh).onclick = () => { closeTop(); setTimeout(memberRepairAsk, 300); };
  $("#lost-close", sh).onclick = () => closeTop();
}
const removedBy = () => DS.member().by.join(", ") || t("다른 기기");
/**
 * An archive keeps every original: the other devices may hold only what they opened or added, so its copy is
 * the one to keep (a stolen phone may have done the 연결 끊기, or an archive that was only switched off was disconnected).
 */
const removedArchive = () => DS.me().role === "archive";
/** A disconnected identity cannot re-pair (PROTOCOL §9.4): the way back is a new connection. */
const removedWayBack = () => (removedArchive()
  ? t("이 기기에는 원본이 모두 있지만 다른 기기에는 연 것과 추가한 것만 있을 수 있습니다. 지우지 말고 이 기기의 사본으로 계속 쓰세요. 다시 연결하려면 다른 보관 기기에 원본이 모두 있는지 확인한 뒤 이 기기의 데이터를 지우고 '기기 추가'로 새로 연결하세요.")
  : t("다시 쓰려면 이 기기의 데이터를 지운 뒤 다른 기기의 '기기 추가'로 새로 연결하세요."));
/** The two answers: on an archive keeping the copy comes first and erasing is the plain one; elsewhere as before. */
function removedButtonsHtml(sm) {
  const s = sm ? "btn sm" : "btn", ids = sm ? ["mb-wipe", "mb-keep"] : ["rm-wipe", "rm-keep"];
  const wipe = (cls) => `<button class="${s} ${cls} st" id="${ids[0]}">${sm ? "" : ico("trash")}${t("이 기기의 데이터 지우기")}</button>`;
  if (removedArchive()) return `<button class="${s} primary${sm ? "" : " strong"} st" id="${ids[1]}">${t("이 기기의 사본으로 계속 쓰기")}</button>${wipe("")}`;
  return `${wipe(sm ? "danger" : "danger strong")}<button class="${s} st" id="${ids[1]}">${t("내가 한 일이 아닙니다 · 이 기기의 사본으로 계속 쓰기")}</button>`;
}
/** "○○에서 이 기기의 연결을 끊었습니다": wipe, or keep my copy. */
function openRemovedScreen() {
  if (document.getElementById("member-removed-sheet")) return;
  const sh = openSheet(`<div class="dialog"><span class="dlg-ic danger">${ico("alert")}</span><h3>${esc(t("{0}에서 이 기기의 연결을 끊었습니다", removedBy()))}</h3>
    <p class="body-text">${esc(t("이 기기는 더 이상 다른 기기와 동기화하지 않습니다. 이미 받아 둔 것은 이 기기에 남아 있습니다."))}</p>
    <p class="body-text" id="rm-way-back">${esc(removedWayBack())}</p>
    <div class="stack">${removedButtonsHtml(false)}</div></div>`, null, { cls: "dlg", label: t("연결 끊기") });
  sh.id = "member-removed-sheet";
  $("#rm-wipe", sh).onclick = () => { closeTop(); setTimeout(memberWipe, 300); };
  $("#rm-keep", sh).onclick = () => { closeTop(); memberKeep(); };
}
/**
 * Keep my copy, then offer to disconnect who disconnected this device: "not me" may mean that device is lost or
 * stolen, and keeping the copy alone leaves it a member of the others' scrapbook. Their 연결 끊기 and this one remove each
 * other: the other devices ask which side to follow.
 */
async function memberKeep() {
  const ids = DS.member().byIds || [];
  try { await DS.keepBranch(); } catch (e) { toast(e.message, "err"); return; }
  // Members of this device's epoch (`current`; not `canDisconnect`, which waits for the desktop's state to be read again).
  const back = ids.filter((m) => DS.devices().some((d) => !d.this && d.member === m && d.current));
  if (!back.length || publicPc()) return;
  const names = back.map(memberName).join(", ");
  const ok = await askConfirm({ title: t("'{0}' 연결도 끊을까요?", names), body: t("이 기기의 연결을 끊은 것이 내가 아니라면 그 기기를 잃었거나 다른 사람이 쓰고 있을 수 있습니다. 그 기기의 연결을 끊으면 다른 기기들은 다음에 연결될 때 어느 쪽을 따를지 묻습니다. 이 기기 쪽을 고르세요.") + "\n" + disconnectBody(), ok: t("연결 끊기"), no: t("나중에"), danger: true });
  if (ok) await disconnectChecked(back);
}
async function memberWipe() {
  const c = DS.counts();
  if (removedArchive()) return APP() ? appArchiveWipe() : memberWipeArchive();
  if (!(await askConfirm({ title: t("이 기기의 데이터 지우기"), body: t("이 기기에 저장된 스크랩북(항목 {0}개)와 키를 지웁니다. 다시 쓰려면 다른 기기에서 '기기 추가'로 연결하세요.", c.all + c.trash), ok: t("지우기"), danger: true }))) return;
  if (publicPc()) return endPublicPc();
  try { await DS.wipe(); } catch (e) { toast(e.message, "err"); }
  if (DESK()) location.reload(); else location.replace("/");
}
/**
 * An archive's wipe deletes its whole scrapbook folder, originals included: say how many original files go and
 * that the other devices may not have them, and have the scrapbook's name typed as for "erase from this PC" (7-desktop.js).
 */
async function memberWipeArchive() {
  let info;
  try { info = await DS.eraseInfo(); } catch (e) { return toast(e.message, "err"); }
  const word = info.library_name || t("지우기");
  const size = fmtSize(info.library_bytes || 0) + (info.library_bytes_complete === false ? "+" : "");
  const body = [
    info.originals == null ? t("이 PC의 스크랩북 폴더 전체({0})와 키를 지웁니다.", size) : t("이 PC의 스크랩북 폴더 전체({0})를 지웁니다: 원본 파일 {1}개, 항목 {2}개와 키.", size, info.originals, info.items || 0),
    t("다른 기기에는 연 것과 추가한 것만 있을 수 있습니다. 다른 보관 기기에 원본이 모두 있지 않으면 지운 원본은 되찾을 수 없습니다."),
    t("지우려면 «{0}»을(를) 입력하세요", word),
  ].join(" ");
  const typed = await askText({ title: t("이 기기의 데이터 지우기"), body, placeholder: word, ok: t("지우기"), icon: "trash",
    check: async (v) => (v.trim() === word ? "" : t("지우려면 «{0}»을(를) 입력하세요", word)) });
  if (typed == null) return;
  try { await DS.wipe(); } catch (e) { toast(e.message, "err"); }
  location.reload();
}
async function memberRepairAsk() {
  const code = await askText({ title: t("다시 연결"), body: t("다시 연결: 다른 기기의 '기기 추가' 코드"), placeholder: "XXXX-XXXX-XXXX", icon: "connect", busy: t("코드를 보여 주는 기기를 찾는 중…"),
    check: async (v) => {
      const c = HNet.normalizeCode(v);
      if (!c) return t("연결 코드는 12자입니다 (예: K7QM-2XPA-9RTD)");
      try { await DS.repair(c); return ""; } catch (e) { return pairErrorText(e); }
    } });
  if (code) toast(t("다시 연결했습니다"), "ok");
}
/** Notices at the top of the 기기 page: following, removed, waiting, and after a disconnect the password shortcuts. */
function memberBannerHtml() {
  const m = DS.member();
  let h = contestDevicesHtml(); // 5i-contest.js
  if (m.state === "following") h += `<div class="notice" id="member-following" role="status">${ico("refresh")}<div>${esc(memberStatusText())}</div></div>`;
  else if (m.state === "removed") {
    h += `<div class="notice danger" id="member-removed" role="alert">${ico("alert")}<div><b>${esc(t("{0}에서 이 기기의 연결을 끊었습니다", removedBy()))}</b><br>${esc(t("이 기기는 더 이상 다른 기기와 동기화하지 않습니다. 이미 받아 둔 것은 이 기기에 남아 있습니다."))} ${esc(removedWayBack())}
      <div class="actions">${removedButtonsHtml(true)}</div></div></div>`;
  } else if (needsRepair(m)) {
    h += `<div class="notice warn" id="${m.unknown ? "member-unknown" : "member-lost"}" role="status">${ico("alert")}<div><b>${esc(lostBranchTitle())}</b><br>${esc(needsRepairText())}
      <div class="actions"><button class="btn sm st" id="mb-repair">${t("다시 연결")}</button></div></div></div>`;
  } else if (m.state === "waiting") {
    h += `<div class="notice warn" id="member-waiting" role="status">${ico("alert")}<div>${esc(t("다른 기기를 찾지 못하고 있습니다. 기기를 연결을 끊은 적이 있으면 '기기 추가'로 다시 연결하세요."))}
      <div class="actions"><button class="btn sm st" id="mb-repair">${t("다시 연결")}</button></div></div></div>`;
  } else if (m.outsider) {
    // A PC restored from a backup: it syncs, but a member has to admit it.
    h += `<div class="notice warn" id="member-outsider" role="status">${ico("alert")}<div>${esc(t("이 PC는 아직 이 스크랩북의 구성원이 아닙니다. 동기화는 되지만, 기기를 추가하거나 연결을 끊으려면 다른 기기의 '기기 추가' 코드를 '다시 연결'에 넣으세요."))} ${esc(t("연결을 끊은 적이 있으면 코드를 보여 주는 화면에서 '처음 보는 기기 연결'을 켜세요."))}
      <div class="actions"><button class="btn sm st" id="mb-repair">${t("다시 연결")}</button></div></div></div>`;
  }
  // Members that have not taken the new key since a 연결 끊기 (1f-devices.js `behind`): until they do, the
  // disconnected device can still sync with them under the old key.
  const behind = m.state ? [] : DS.devices().filter((d) => d.behind);
  if (behind.length) h += `<div class="notice" id="member-behind" role="status">${ico("devices")}<div>${esc(t("아직 새 키를 받지 않은 기기: {0}. 이 기기가 켜져 있을 때 그 기기들도 한 번씩 켜서 Gleanash를 열어 주세요. 그 전에는 연결을 끊은 기기와 옛 키로 계속 주고받을 수 있습니다.", behind.map(deviceDisplayName).join(", ")))}</div></div>`;
  if (m.after) {
    const locked = DS.folders().filter((f) => f.locked && f.open);
    h += `<div class="notice" id="member-after" role="status">${ico("key")}<div>${esc(t("연결을 끊은 기기의 사용자가 비밀번호를 안다면 바꾸세요."))}
      <div class="actions"><button class="btn sm st" id="mb-pass">${t("스크랩북 비밀번호 바꾸기")}</button>${locked.length ? `<button class="btn sm st" id="mb-fpass" data-folder="${esc(locked[0].id)}">${t("폴더 비밀번호 바꾸기")}</button>` : ""}<button class="btn sm st" id="mb-close">${t("닫기")}</button></div></div></div>`;
  }
  return h ? h + `<div style="height:10px"></div>` : "";
}
function bindMemberBanner(c, redraw) {
  const on = (sel, fn) => { const b = $(sel, c); if (b) b.onclick = fn; };
  bindContest(c);
  on("#mb-wipe", memberWipe);
  on("#mb-keep", memberKeep);
  on("#mb-repair", memberRepairAsk);
  on("#mb-pass", openChangePassword);
  on("#mb-fpass", (e) => openLockFolder(e.currentTarget.dataset.folder));
  on("#mb-close", () => { DS.clearAfter(); redraw(); });
}
// ---------------------------------------------------- temporary devices
/** The notice line for `n` temporary devices left behind: above the device list and by the settings' 기기 row. */
function tempNoticeHtml(n) {
  return n && !publicPc() ? `<div class="notice warn temp-devices" role="status" data-count="${n}">${ico("devices")}<div>${esc(t("공용 PC에서 쓴 임시 기기 {0}대가 남아 있습니다", n))}
    <div class="actions"><button class="btn sm st" data-temp-disc>${t("모두 연결 끊기")}</button></div></div></div>` : "";
}
function bindTempNotice(c) {
  const b = $("[data-temp-disc]", c);
  if (b) b.onclick = openDisconnectTemp;
}
/** The settings screens' places for the notice (`.temp-slot`): drawn again only when the count changes. */
function paintTempNotices() {
  const slots = document.querySelectorAll(".temp-slot");
  if (!slots.length || !DS.ready()) return;
  const n = staleTempDevices(DS.devices(), Date.now()).length;
  slots.forEach((s) => {
    if (s.dataset.n === String(n)) return;
    s.dataset.n = String(n);
    s.innerHTML = tempNoticeHtml(n);
    bindTempNotice(s);
  });
}
/** "모두 연결 끊기": every temporary device left behind, with one rekey (so offline devices have one epoch to follow). */
async function openDisconnectTemp() {
  if (publicPc()) return; // A memory device does not publish a rekey
  const rows = staleTempDevices(DS.devices(), Date.now());
  if (!rows.length) return;
  const picked = rows.map((d) => d.member);
  const all = new Set(picked);
  try { for (const m of picked) for (const x of await DS.removalTargets(m, true)) all.add(x); } catch (e) { toast(e.message, "err"); return; }
  const also = [...all].filter((x) => !picked.includes(x));
  const toggle = { value: true };
  const ok = await askConfirm({ title: t("임시 기기 {0}대를 모두 연결 끊기", picked.length), body: rows.map(deviceDisplayName).join(", ") + "\n" + disconnectBody(), ok: t("모두 연결 끊기"), danger: true,
    toggle: also.length ? { label: t("그 기기가 추가한 기기도 함께 연결 끊기 ({0})", also.map(memberName).join(", ")), state: toggle } : null });
  if (ok) await disconnectChecked(toggle.value ? [...all] : picked);
}

/** The three statements of §13.8, said before any 연결 끊기. */
const disconnectBody = () => [t("그 기기에만 있는 사진은 되찾을 수 없습니다."), t("지금 꺼져 있는 다른 기기는 다음에 켜질 때 자동으로 따라옵니다(최신 기기 하나가 켜져 있어야 합니다)."), t("그 사람이 비밀번호를 안다면 스크랩북 비밀번호와 폴더 비밀번호도 바꾸세요.")].map((x) => "· " + x).join("\n");
/**
 * The archives a 연결 끊기 of `targets` would take away when no archive is left after it, else []. Every original is
 * on an archive; the other devices hold only what they opened or added. This device counts when it is an archive.
 */
function lastArchivesOf(targets) {
  const rows = DS.devices().filter((d) => d.role === "archive");
  const gone = rows.filter((d) => !d.this && d.member && targets.includes(d.member));
  return gone.length && !rows.some((d) => d.this || (d.current && d.member && !targets.includes(d.member))) ? gone : [];
}
/**
 * Before the 연결 끊기 of the last archive: what it costs, and the archive's name typed (as for removing the scrapbook folder,
 * 7-desktop.js `openEraseSheet`). An archive that was only switched off catches up by itself when it is turned on.
 */
async function lastArchiveConfirm(gone) {
  const names = gone.map(deviceDisplayName).join(", "), word = deviceDisplayName(gone[0]);
  const body = [
    t("'{0}'은(는) 이 스크랩북의 유일한 보관 기기입니다. 원본 전체는 그 기기에만 있고, 이 기기와 다른 기기에는 연 것과 추가한 것만 있습니다.", names),
    t("그 기기가 꺼져 있을 뿐이라면 연결을 끊지 마세요. 켜면 저절로 따라잡습니다. 연결을 끊으면 그 기기의 원본은 이 스크랩북으로 돌아오지 않습니다."),
    t("연결을 끊으려면 «{0}»을(를) 입력하세요", word),
  ].join(" ");
  const typed = await askText({ title: t("유일한 보관 기기의 연결 끊기"), body, placeholder: word, ok: t("연결 끊기"), icon: "connect",
    check: async (v) => (v.trim() === word ? "" : t("연결을 끊으려면 «{0}»을(를) 입력하세요", word)) });
  return typed != null;
}
/** `disconnectNow`, after `lastArchiveConfirm` when the targets hold the last archive. */
async function disconnectChecked(targets) {
  const gone = lastArchivesOf(targets);
  if (gone.length && !(await lastArchiveConfirm(gone))) return;
  await disconnectNow(targets);
}
async function disconnectNow(targets) {
  try {
    await DS.disconnect(targets);
    toast(t("연결을 끊었습니다. 새 키로 바꿨습니다."), "ok");
  } catch (e) { toast(e.message, "err"); }
  onMemberChanged();
}
/** "연결 끊기" on a device: the three statements of §13.8, the cascade (on by default, may be turned off). */
async function openDisconnect(member, name) {
  if (publicPc()) return;
  let all;
  try { all = await DS.removalTargets(member, true); } catch (e) { toast(e.message, "err"); return; }
  const also = all.filter((x) => x !== member);
  const toggle = { value: true };
  // The only archive is said in this dialog too; its name is typed after it.
  const sole = lastArchivesOf(all)[0];
  const warn = sole ? t("'{0}'은(는) 이 스크랩북의 유일한 보관 기기입니다. 그 기기가 꺼져 있을 뿐이라면 연결을 끊지 마세요.", deviceDisplayName(sole)) + "\n" : "";
  const ok = await askConfirm({ title: t("'{0}' 연결 끊기", name), body: warn + disconnectBody(), ok: t("연결 끊기"), danger: true,
    toggle: also.length ? { label: t("그 기기가 추가한 기기도 함께 연결 끊기 ({0})", also.map(memberName).join(", ")), state: toggle } : null });
  if (ok) await disconnectChecked(toggle.value ? all : [member]);
}

// ---------------------------------------------------- "more": actions and settings (phone)
function openMoreSheet() {
  const fid = S.view.startsWith("folder:") && folderOf(S.view.slice(7)) ? S.view.slice(7) : null;
  const theme = themeChoice();
  const sh = openSheet(`<h3>${esc(DS.name() || t("스크랩북"))}</h3>
    <div class="list">
      <button class="nav st" id="v-select">${ico("select")}<span class="lbl">${t("여러 개 선택")}</span></button>
      ${fid ? `<button class="nav st" id="v-folder">${ico("folder")}<span class="lbl">${esc(t("폴더: {0}", folderOf(fid).name))}</span></button>` : ""}
      <button class="nav st" id="v-reload">${ico("refresh")}<span class="lbl">${t("새로고침")}</span></button>
      ${safetyMoreHtml()}
    </div>
    <div class="caption"><span>${t("설정")}</span></div>
    <div class="temp-slot"></div>
    <div class="list">
      ${DS.isDemo() ? "" : `<button class="nav st" id="d-devices">${ico("devices")}<span class="lbl">${t("기기")}</span><span class="cnt">${DS.devices().length}</span></button>`}
      <div class="row" id="d-theme"><span>${ico("contrast")}</span><span class="lbl">${t("화면 테마")}</span></div>
      <div class="chips wrap" style="padding:0 14px 12px" role="group" aria-label="${t("화면 테마")}">${[["system", t("시스템")], ["light", t("밝게")], ["dark", t("어둡게")]].map(([k, l]) => `<button class="chip st ${theme === k ? "on" : ""}" data-theme="${k}" aria-pressed="${theme === k}">${l}</button>`).join("")}</div>
      ${publicPc() ? "" : `<button class="nav st" id="d-lang">${ico("globe")}<span class="lbl">${LANG === "en" ? "Language" : t("언어") + " · Language"}</span><span class="cnt">${LANGS[LANG]}</span></button>`}
      ${installRowsHtml()}
      <button class="nav st" id="d-rename">${ico("edit")}<span class="lbl">${t("스크랩북 이름 바꾸기")}</span></button>
      ${publicPc() || DS.isDemo() ? "" : `<button class="nav st" id="d-pass">${ico("key")}<span class="lbl">${t("스크랩북 비밀번호 바꾸기")}</span></button>`}
    </div>
    <div class="list" style="margin-top:10px"><button class="nav danger st" id="d-logout">${ico("logout")}<span class="lbl">${DS.isDemo() ? t("데모 끝내기") : publicPc() ? t("끝내기") : t("로그아웃")}</span></button></div>
    <p id="d-build" class="build-id" style="padding:14px 4px 0;line-height:1.6">${esc(appName())} ${esc(window.GLEANASH_VERSION || "")}<br>${buildInfoHtml()}<br>${legalLinksHtml()}</p>${feedbackHtml()}`, null, { label: t("더 보기"), onTop: () => redraw() });
  sh.id = "more-sheet";
  // The menu entries (select, reload) close this sheet and act. The settings
  // entries are a hub's: each opens over this sheet, and when it closes this one is the top again and draws what it shows.
  function redraw() {
    if (!sh.isConnected) return;
    $("h3", sh).textContent = DS.name() || t("스크랩북");
    const set = (sel, text) => { const e = $(sel, sh); if (e) e.textContent = text; };
    set("#d-devices .cnt", DS.devices().length);
    paintTempNotices();
    set("#d-lang .cnt", LANGS[LANG]);
    if (fid && folderOf(fid)) set("#v-folder .lbl", t("폴더: {0}", folderOf(fid).name));
    redrawSafetyMore(sh);
  }
  const on = (sel, fn) => { const b = $(sel, sh); if (b) b.onclick = fn; };
  const over = (fn) => () => fn();
  on("#v-select", () => { closeTop(); setTimeout(() => setSelecting(true), 50); });
  on("#v-folder", over(() => openFolderSettings(fid)));
  on("#v-reload", () => { closeTop(); (DS.refreshAll || DS.reload)(); });
  on("#d-devices", over(openDevices));
  paintTempNotices();
  bindSafetyMore(sh);
  sh.querySelectorAll("[data-theme]").forEach((b) => (b.onclick = () => {
    setTheme(b.dataset.theme);
    sh.querySelectorAll("[data-theme]").forEach((x) => { x.classList.toggle("on", x === b); x.setAttribute("aria-pressed", x === b); });
  }));
  on("#d-lang", over(openLangSheet));
  bindInstallRows(sh);
  on("#d-rename", () => renameLibraryAsk(redraw));
  on("#d-pass", over(openChangePassword));
  publicPcPaint();
  on("#d-logout", () => logout());
  bindLegalLinks(sh);
}
/** The language the person picked: the page's, and in a native app its backend's (the notices it writes). */
const chooseLang = (code) => (NATIVE() ? deskSetLang(code) : setLang(code));
function openLangSheet() {
  const ls = openSheet(`<h3>${LANG === "en" ? "Language" : t("언어") + " · Language"}</h3><div class="list">${Object.entries(LANGS).map(([c, n]) =>
    `<button class="nav st ${c === LANG ? "on" : ""}" data-lang="${c}"><span class="lbl">${n}</span>${c === LANG ? ico("check") : ""}</button>`).join("")}</div>`);
  ls.querySelectorAll("[data-lang]").forEach((b) => (b.onclick = () => { if (b.dataset.lang !== LANG) chooseLang(b.dataset.lang); else closeTop(); }));
}
async function renameLibraryAsk(after) {
  const name = await askText({ title: t("스크랩북 이름"), value: DS.name(), icon: "edit" });
  if (!name || !name.trim()) return;
  try { await DS.renameLibrary(name.trim()); if (after) after(); refresh(); } catch (e) { toast(e.message, "err"); }
}
