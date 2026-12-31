// ------------------------------------------------------------------ sheets
/**
 * A bottom sheet (the phone's dialogs, menus and the info sheet). `opts`:
 * { cls: extra classes, clear: a transparent scrim (the viewer's photo stays
 * visible), label: accessible name, swallow: back does not close it (an upload
 * in progress, onTop: a hub sheet draws itself again when the sheets over it have closed) }. Closing goes through the layer stack
 * (closeTop / the back button); `onClose` runs when it has closed.
 */
function openSheet(html, onClose, opts = {}) {
  // On the desktop every sheet but the info sheet is a centred dialog (same markup, own CSS).
  if (DESK() && !/\binfo\b/.test(opts.cls || "")) opts = { ...opts, cls: ((opts.cls || "") + " center").trim() };
  const scrim = document.createElement("div");
  scrim.className = "scrim" + (opts.clear ? " clear" : "");
  scrim.style.zIndex = 60; // the layer stack sets the one of its depth (refreshLayers)
  const sh = document.createElement("div");
  sh.className = "sheet" + (opts.cls ? " " + opts.cls : "");
  sh.setAttribute("role", "dialog");
  sh.setAttribute("aria-modal", "true");
  sh.tabIndex = -1; // focus goes here when the sheet has no field or button to give it to
  if (opts.label) sh.setAttribute("aria-label", opts.label);
  sh.innerHTML = `<div class="grab" aria-hidden="true"></div>${html}`;
  document.body.append(scrim, sh);
  // A phone sheet follows the finger and settles on its stops; a centred
  // desktop dialog has no drag.
  const drag = !DESK() ? bindSheetDrag(sh, {
    stops: sh.classList.contains("info") ? ["half", "full"] : ["open"],
    dismiss: sh.classList.contains("dlg") ? "handle" : "body",
    host: (opts.drag && opts.drag.host) || null,
    canDismiss: () => !(opts.swallow && opts.swallow()),
  }) : null;
  const back = document.activeElement;
  requestAnimationFrame(() => { scrim.classList.add("open"); sh.classList.add("open"); });
  // The outside: the scrim takes the press (nothing below gets it, and a field below keeps its focus away),
  // and the click closes this layer when it is the top one, unless it swallows the close.
  scrim.addEventListener("pointerdown", (e) => { e.preventDefault(); if (DESK()) dragThrough(e); }); // the window's drag area under the scrim still moves the window
  scrim.addEventListener("mousedown", (e) => e.preventDefault());
  scrim.onclick = () => { if (layers[layers.length - 1] === layer) dismissTop(); };
  const layer = pushLayer(() => {
    if (drag) drag.destroy();
    scrim.classList.remove("open"); sh.classList.remove("open");
    sh.inert = true; // on its way out it takes no more clicks or focus
    if (DESK()) sh.removeAttribute("id"); // a dialog on its way out is not the one by that id any more (the next may open at once)
    setTimeout(() => { scrim.remove(); sh.remove(); }, 260);
    if (onClose) onClose();
  }, { swallow: opts.swallow, el: sh, scrim, back, drag, onTop: opts.onTop });
  return sh;
}

/** True while an input method is composing (Hangul, kana…): Enter then commits the syllable, it is not "done". */
const composing = (e) => e.isComposing || e.keyCode === 229;

/**
 * A confirmation as a sheet (instead of window.confirm). Resolves to true for
 * "ok", after the sheet has closed (callers may close further layers).
 * { title, body, ok, no, danger, icon, toggle }; `toggle` {label, state}: a checkbox (checked when
 * state.value is true) whose answer is left in state.value.
 */
function askConfirm({ title, body = "", ok = t("확인"), no = t("취소"), danger = false, icon = "", toggle = null, note = null }) {
  return new Promise((resolve) => {
    let yes = false;
    if (danger && !icon) icon = "alert";
    const sh = openSheet(`<div class="dialog">${icon ? `<span class="dlg-ic ${danger ? "danger" : ""}">${ico(icon)}</span>` : ""}<h3>${esc(title)}</h3>${body ? `<p class="body-text">${esc(body).replace(/\n/g, "<br>")}</p>` : ""}
      ${note ? `<p class="body-text" id="dlg-note"></p>` : ""}
      ${toggle ? `<label class="dlg-toggle"><input type="checkbox" id="dlg-toggle" ${toggle.state.value ? "checked" : ""}><span>${esc(toggle.label)}</span></label>` : ""}
      <div class="actions"><button class="btn st" id="dlg-no">${esc(no)}</button><button class="btn st ${danger ? "danger strong" : "primary"}" id="dlg-ok">${esc(ok)}</button></div></div>`,
    () => resolve(yes), { cls: "dlg ask", label: title });
    sh.id = "confirm-dialog";
    // `note()`: a line of its own that follows the toggle ("" hides it).
    const say = () => { const p = $("#dlg-note", sh); if (!p) return; p.textContent = note(); p.hidden = !p.textContent; };
    say();
    if (toggle) $("#dlg-toggle", sh).onchange = (e) => { toggle.state.value = e.target.checked; say(); };
    $("#dlg-ok", sh).onclick = () => { yes = true; closeTop(); };
    $("#dlg-no", sh).onclick = () => closeTop();
    setTimeout(() => $("#dlg-ok", sh).focus({ preventScroll: true }), 50);
  });
}

/**
 * A one-field question as a sheet (instead of window.prompt). Resolves to the
 * text, or null when cancelled. `check(value)` (optional, async) returns an
 * error to show in place (the sheet stays open), or "" to accept.
 * { title, body, value, placeholder, password, autocomplete, ok, busy, icon, check }
 */
function askText({ title, body = "", value = "", placeholder = "", password = false, autocomplete = "off", ok = t("확인"), busy = "", icon = "", check = null }) {
  // A public PC keeps no password: the browser is asked not to save it, and the field is emptied once it is read.
  const secret = password && publicPc();
  if (secret) autocomplete = "off";
  return new Promise((resolve) => {
    let result = null, checking = false; // while `check` runs the dialog cannot be dismissed from outside
    const sh = openSheet(`<form class="dialog" id="dlg-form">${icon ? `<span class="dlg-ic">${ico(icon)}</span>` : ""}<h3>${esc(title)}</h3>${body ? `<p class="body-text">${esc(body)}</p>` : ""}
      <input id="dlg-in" ${password ? 'type="password"' : ""} value="${esc(value)}" placeholder="${esc(placeholder)}" autocomplete="${autocomplete}" aria-label="${esc(title)}" enterkeyhint="done">
      <div class="err" id="dlg-err" role="alert"></div>
      <div class="actions"><button class="btn st" type="button" id="dlg-no">${t("취소")}</button><button class="btn primary st" type="submit" id="dlg-ok">${esc(ok)}</button></div></form>`,
    () => { if (secret) $("input", sh).value = ""; resolve(result); }, { cls: "dlg ask", label: title, swallow: () => checking });
    sh.id = "text-dialog";
    const form = $("#dlg-form", sh), input = $("#dlg-in", sh), err = $("#dlg-err", sh), okb = $("#dlg-ok", sh);
    let ime = false;
    input.addEventListener("compositionstart", () => (ime = true));
    input.addEventListener("compositionend", () => (ime = false));
    form.onsubmit = async (e) => {
      e.preventDefault();
      if (ime) return; // Enter that commits a Hangul syllable
      const v = input.value;
      if (!v.trim()) return input.focus();
      if (secret) input.value = "";
      if (check) {
        okb.disabled = true;
        checking = true;
        err.textContent = busy;
        const problem = await check(v).catch((x) => x.message || String(x));
        checking = false;
        okb.disabled = false;
        err.textContent = problem || "";
        if (problem) { input.select(); return; }
      }
      result = v;
      closeLayer(sh); // this dialog, not whatever is on top by now
    };
    $("#dlg-no", sh).onclick = () => closeTop();
    setTimeout(() => { input.focus({ preventScroll: true }); input.select(); }, 60);
  });
}

/**
 * The order of the toolbar's view button (the phone's sheet and the desktop's menu): the field and,
 * apart from it, the direction. A new field keeps the chosen direction. By date taken, items without
 * one stay last in both directions (listing::select).
 */
const sortOptions = () => [["added", t("추가한 날짜")], ["name", t("이름")], ["size", t("파일 크기")], ["star", t("별점")], ["modified", t("수정한 날짜")], ["pixels", t("해상도")], ["taken", t("찍은 날짜")]];
const sortDirOptions = () => [[false, t("오름차순")], [true, t("내림차순")]];
/** Set the list's order and remember it on this device (the caller refreshes the list). */
function setSort(field, desc) {
  S.sort = sortField(field);
  S.desc = !!desc;
  localStorage.setItem("sort", S.sort);
  localStorage.setItem("sortDir", S.desc ? "desc" : "asc");
}

/**
 * The view button (phone toolbar): what the desktop's menu offers (7-desktop.js openSortMenu), as one sheet: the order's
 * field and direction, the thumbnail size, names and the card marks. As in that menu, a pick applies at once and closes it.
 */
function openViewSheet() {
  const row = (attr, on, label) => `<button class="nav st ${on ? "on" : ""}" ${attr} aria-pressed="${on}">${on ? ico("check") : '<span class="ic"></span>'}<span class="lbl">${esc(label)}</span></button>`;
  const sh = openSheet(`<h3>${t("보기")}</h3>
    <div class="list">${sortOptions().map(([k, l]) => row(`data-sort="${k}"`, S.sort === k, l)).join("")}</div>
    <div class="list">${sortDirOptions().map(([d, l]) => row(`data-dir="${d ? "desc" : "asc"}"`, S.desc === d, l)).join("")}</div>
    <div class="field"><label>${t("썸네일 크기")}</label><div class="chips wrap">${[t("작게"), t("보통"), t("크게")].map((l, i) => `<button class="chip st ${S.size === i ? "on" : ""}" data-size="${i}" aria-pressed="${S.size === i}">${l}</button>`).join("")}</div></div>
    <div class="list">${row("data-names", S.names, t("이름 표시"))}${row("data-badges", S.badges, t("별점과 상태 표시"))}</div>`, null, { label: t("보기") });
  const pick = (sel, set) => sh.querySelectorAll(sel).forEach((b) => (b.onclick = () => { set(b.dataset); closeTop(); refresh(); }));
  pick("[data-sort]", (d) => setSort(d.sort, S.desc));
  pick("[data-dir]", (d) => setSort(S.sort, d.dir === "desc"));
  pick("[data-size]", (d) => { S.size = +d.size; localStorage.setItem("size", S.size); });
  pick("[data-names]", () => { S.names = !S.names; localStorage.setItem("names", S.names ? "1" : "0"); });
  pick("[data-badges]", () => { S.badges = !S.badges; localStorage.setItem("badges", S.badges ? "1" : "0"); });
}

/**
 * The filter button (phone toolbar): the desktop popover's panel (7-desktop.js: stars, kinds, shapes, file types, colour, tags,
 * folders) in a sheet. A pick applies at once (the list behind it follows); `renderBar` draws it again with the list.
 */
let filterSheet = null;
function openFilterSheet() {
  if (filterSheet) return;
  const sh = openSheet(filterPanelHtml(), () => { filterSheet = null; }, { label: t("필터"), cls: "fsheet" });
  filterSheet = sh;
  bindFilterPanel(sh);
  renderFilterPop(sh);
}

/**
 * Tag input with suggestions. `onEdit(added, removed)`: the user's own adds
 * and removes as element operations (an item sheet: never the whole list, which
 * may have changed on another device since the sheet opened); `onChange(tags)`:
 * the whole list (a list being built, nothing stored yet). `set(tags)` shows
 * the stored list again. `opts.compact`: the chips with "+ 태그" (the info
 * sheet); the field, suggestions and the remove marks show while editing.
 */
function tagInput(container, initial, onChange, onEdit, opts = {}) {
  let tags = [...initial];
  const all = tagCounts().map(([t]) => t);
  const compact = !!opts.compact;
  container.classList.add("tag-input");
  container.innerHTML = `<div class="chips wrap" data-r="chips"></div><div class="tag-edit" data-r="edit" ${compact ? "hidden" : ""}><input data-r="in" placeholder="${t("태그 추가 (Enter)")}" aria-label="${t("태그 추가 (Enter)")}" enterkeyhint="done" autocomplete="off"><div class="suggest" data-r="sug"></div></div>`;
  const chips = $('[data-r="chips"]', container), edit = $('[data-r="edit"]', container), input = $('[data-r="in"]', container), sug = $('[data-r="sug"]', container);
  const editing = () => !compact || !edit.hidden;
  const draw = () => {
    const removable = editing();
    chips.innerHTML = tags.map((t, i) => removable
      ? `<button class="chip tag st" data-i="${i}" aria-label="${esc(t)} ✕"><span class="ct">${esc(t)}</span><span class="x">${ico("close")}</span></button>`
      : `<span class="chip tag"><span class="ct">${esc(t)}</span></span>`).join("") +
      (compact && !removable ? `<button class="chip add st" data-r="add">${ico("plus")}${t("태그")}</button>` : "");
    chips.querySelectorAll("[data-i]").forEach((b) => {
      b.addEventListener("pointerdown", (e) => e.preventDefault()); // keep the field focused
      b.onclick = () => { const [gone] = tags.splice(+b.dataset.i, 1); draw(); if (onChange) onChange(tags); if (onEdit) onEdit([], [gone]); };
    });
    const ab = $('[data-r="add"]', chips);
    if (ab) ab.onclick = () => { edit.hidden = false; container.classList.add("editing"); draw(); input.focus(); };
    const q = cleanTag(input.value).toLowerCase();
    const list = all.filter((t) => !tags.includes(t) && (!q || t.toLowerCase().includes(q))).slice(0, 12);
    sug.innerHTML = list.map((t) => `<button class="chip st" data-s="${esc(t)}">${ico("tag")}<span class="ct">${esc(t)}</span></button>`).join("");
    sug.querySelectorAll("[data-s]").forEach((b) => b.addEventListener("pointerdown", (e) => { e.preventDefault(); add(b.dataset.s); }));
  };
  const add = (raw) => {
    const added = [];
    for (const part of raw.split(",")) { const t = cleanTag(part); if (t && !tags.includes(t)) { tags.push(t); added.push(t); } }
    input.value = "";
    draw();
    if (added.length && onChange) onChange(tags);
    if (added.length && onEdit) onEdit(added, []);
  };
  input.addEventListener("keydown", (e) => {
    if (composing(e)) return; // Enter while a Hangul syllable is composed commits it; the tag is added on the next Enter
    if (e.key === "Enter" || e.key === ",") { e.preventDefault(); add(input.value); }
    else if (e.key === "Escape" && compact) { e.stopPropagation(); input.blur(); }
  });
  input.addEventListener("input", (e) => { if (!e.isComposing && input.value.includes(",")) add(input.value); else draw(); });
  input.addEventListener("blur", () => { if (input.value.trim()) add(input.value); });
  if (compact) container.addEventListener("focusout", (e) => {
    if (e.relatedTarget && container.contains(e.relatedTarget)) return;
    setTimeout(() => { if (!container.contains(document.activeElement) && !edit.hidden) { edit.hidden = true; container.classList.remove("editing"); draw(); } }, 0);
  });
  draw();
  return { get: () => { if (input.value.trim()) add(input.value); return tags; }, set: (list) => { tags = [...list]; draw(); } };
}

function openTagSheet(ids) {
  const sh = openSheet(`<h3>${t("{0}개에 태그 추가", ids.length)}</h3><div id="ti"></div>
    <div class="actions"><button class="btn primary st" id="t-ok">${ico("check")}${t("추가")}</button></div>`);
  const ti = tagInput($("#ti", sh), []);
  $("#t-ok", sh).onclick = async () => {
    const tags = ti.get();
    closeTop();
    if (tags.length) await batch("add_tags", { tags }, t("태그 {0}개를 추가했습니다", tags.length));
  };
}

/** Ask for a new folder's name and make it (at the top level, or in `parent`). Resolves to the folder or null. */
async function newFolder(parent = null) {
  const name = await askText({ title: t("새 폴더 이름"), icon: "folderPlus", ok: t("새 폴더") });
  if (!name || !name.trim()) return null;
  try { return await DS.createFolder(name, parent); } catch (e) { toast(e.message, "err"); return null; }
}

/**
 * Multi-select folder picker: a checkbox per folder, on ("true") for the folders in `selected`, half-filled ("mixed")
 * for the ones in `partial`: only some of the pictures are in them. A tap applies at once, there is nothing to confirm:
 * on ↔ off, and a half-filled box goes on, off and back to half. `onPick(folder, state)` writes one tap and resolves to
 * false when it did not (the box then goes back); taps are written one after another, in their order. A closed locked
 * folder asks for its password when it is tapped, and goes on once it is open (cancelled: nothing changes).
 * `onClose(changes)`: the sheet has closed and every tap is written; [{ folder, from, to }] of the folders that ended different.
 */
let folderPicker = null; // the open picker: { sh, draw, tree }
function openFolderPicker(selected, onPick, { title = t("폴더"), partial = [], onClose = null } = {}) {
  const first = new Map([...[...partial].map((f) => [f, "mixed"]), ...[...selected].map((f) => [f, "true"])]);
  const of = (m, id) => m.get(id) || "false";
  const shown = new Map(first), stored = new Map(first), last = new Map();
  let queue = Promise.resolve();
  const sh = openSheet(`<h3>${esc(title)}</h3><div class="list" id="fl"></div>
    <div class="actions"><button class="btn st" id="f-new">${ico("folderPlus")}${t("새 폴더")}</button></div>`, () => {
    if (folderPicker && folderPicker.sh === sh) folderPicker = null;
    queue.then(() => {
      if (onClose) onClose([...stored].map(([folder, to]) => ({ folder, from: of(first, folder), to })).filter((c) => c.from !== c.to));
    });
  }, { label: title });
  // Only the tapped row is painted: a list built anew under quick taps would lose one of them, and the keyboard's focus.
  const paint = (b) => {
    const st = of(shown, b.dataset.f);
    b.classList.toggle("on", st === "true");
    b.classList.toggle("mix", st === "mixed");
    b.setAttribute("aria-pressed", st);
  };
  const paintId = (id) => { const b = [...sh.querySelectorAll("[data-f]")].find((x) => x.dataset.f === id); if (b) paint(b); };
  const toggle = (id) => {
    const was = of(shown, id), to = was === "mixed" ? "true" : was === "true" ? "false" : of(first, id) === "mixed" ? "mixed" : "true";
    const turn = {};
    shown.set(id, to);
    last.set(id, turn);
    paintId(id);
    queue = queue.then(() => onPick(id, to)).catch((e) => { toast(e.message, "err"); return false; }).then((ok) => {
      if (ok !== false) stored.set(id, to);
      else if (last.get(id) === turn) { shown.set(id, of(stored, id)); paintId(id); }
    });
  };
  const tap = async (id) => {
    if (!isClosed(id)) return toggle(id);
    if (!(await openLocksFor([id])) || !folderPicker || folderPicker.sh !== sh) return;
    draw(); // (the folders inside it are listed now)
    if (of(shown, id) !== "true") toggle(id);
  };
  const draw = () => {
    const rows = [];
    const walk = (pid, d) => childrenOf(pid).forEach((f) => { rows.push([f, d]); walk(f.id, d + 1); });
    walk(null, 0);
    const tree = JSON.stringify(rows.map(([f, d]) => [f.id, d, f.name, !!f.locked, !!f.open]));
    if (folderPicker.tree === tree) return;
    folderPicker.tree = tree;
    $("#fl", sh).innerHTML = rows.length ? rows.map(([f, d]) => `<button class="nav st" data-f="${esc(f.id)}" style="padding-left:${14 + d * 20}px"><span class="box"></span>${ico(f.locked ? (f.open ? "unlock" : "lock") : "folder")}<span class="lbl">${esc(f.name)}</span>${f.locked && !f.open ? `<span class="cnt">${t("잠김")}</span>` : ""}</button>`).join("")
      : `<div class="row" style="color:var(--muted)">${t("폴더가 없습니다. 새로 만들어 보세요.")}</div>`;
    sh.querySelectorAll("[data-f]").forEach((b) => { paint(b); b.onclick = () => tap(b.dataset.f); });
  };
  folderPicker = { sh, draw, tree: null };
  draw();
  $("#f-new", sh).onclick = async () => { const f = await newFolder(null); if (f) { if (folderPicker && folderPicker.sh === sh) draw(); toggle(f.id); } };
}
/** The library changed: an open picker shows the folders as they are now (a new one, a rename). */
function renderFolderPicker() { if (folderPicker) folderPicker.draw(); }

// ------------------------------------------------------------------ the web address of an item
/**
 * "원본 링크에서 보기" for address `u`, "" when it is no web address: in Gleanash Go a link into a new tab; in a native
 * app (its window never follows links) a button that has the shell open the default browser (the click handler below).
 */
function sourceLink(u, cls) {
  if (!webUrl(u)) return "";
  const body = `${ico("link")}<span>${t("원본 링크에서 보기")}</span>`;
  return NATIVE() ? `<button type="button" class="${cls} src-link" data-src-url="${esc(u)}">${body}</button>`
    : `<a class="${cls} src-link" href="${esc(u)}" target="_blank" rel="noopener noreferrer">${body}</a>`;
}
/** The default browser opens `u` (a native app). A refusal is said: an address naming a variable of this computer (`%NAME%`). */
const openSource = (u) => DS.openUrl(u).catch((e) => toast(e.message, "err"));
document.addEventListener("click", (e) => {
  const b = e.target.closest && e.target.closest("[data-src-url]");
  if (b) openSource(b.dataset.srcUrl);
  const w = e.target.closest && e.target.closest("[data-open-web]");
  if (w) openSource(w.dataset.openWeb);
});
/** "PDF 다시 찾기": the desktop resolves the paper again itself; Gleanash Go asks its connected desktop. */
async function refindPdfClick(btn) {
  if (!btn || btn.disabled) return;
  const id = btn.dataset.refind || "";
  const it = entryOf(id) || (S.lib && S.lib.item ? S.lib.item(id) : null) || { id };
  btn.disabled = true;
  try {
    if (DS.refindPdf) await DS.refindPdf(it);
  } catch (e) {
    toast((e && e.message) || t("PDF를 찾지 못했습니다"), "err");
  } finally {
    if (btn.isConnected) btn.disabled = false;
  }
}
document.addEventListener("click", (e) => { const b = e.target.closest && e.target.closest("[data-refind]"); if (b) refindPdfClick(b); });
/** The site an address belongs to, as shown under a link item: its host without "www.". */
function siteName(u) {
  if (!webUrl(u)) return "";
  try { return new URL(u).hostname.replace(/^www\./, ""); } catch (_) { return ""; }
}
/** The content hash of a link item with address `u`, as the core makes it (core/src/link.rs `link_hash`). */
const linkHash = (u) => contentHash(new TextEncoder().encode("gleanash:link:" + ((embedLink(u) || {}).canonical || u)));
/**
 * Are the preview and title of link item `it`, now at address `u`, still those of another address? The desktop fetches
 * them anew; until then the record's hash does not match the address.
 */
const previewStale = async (it, u) => !!(it.link && it.ch && webUrl(u) && (await linkHash(u)) !== it.ch);

// ------------------------------------------------------------------ item info
/** Change fields of one item by element operations (one commit); the entry as it is now, or null. */
async function patchItem(id, patch) {
  try {
    const p = { ...patch };
    if (p.tags !== undefined) p.tags = [...new Set(p.tags.map(cleanTag).filter(Boolean))]; // tests' whole-list form (phone only)
    if (p.add_tags) p.add_tags = [...new Set(p.add_tags.map(cleanTag).filter(Boolean))];
    await DS.edit([id], p);
    return entryOf(DS.follow(id)) || null;
  } catch (e) { toast(e.message, "err"); return null; }
}

/** Share the original (or the address) through the system share sheet (phone). */
async function shareItem(it) {
  if (it.board) return noBoardFile();
  try {
    if (it.clip) { // a clip has no file of its own: the original goes out whole
      const o = await DS.originalOf(it);
      if (!o) return toast(t("원본이 삭제되어 공유할 수 없습니다"), "err");
      toast(t("클립 구간이 아니라 원본 전체를 공유합니다"));
      it = o;
    }
    if (NATIVE() && it.ext !== "url") return void (await appShareOut(it)); // 5k-app.js
    if (it.ext !== "url" && navigator.canShare) {
      const blob = await originalBlobFetched(it);
      const file = new File([blob], itemFileName(it), { type: blob.type });
      if (navigator.canShare({ files: [file] })) { await navigator.share({ files: [file], title: it.name }); return; }
    }
    if (navigator.share && it.url) await navigator.share({ title: it.name, url: it.url });
    else toast(t("이 브라우저는 공유를 지원하지 않습니다"));
  } catch (_) { /* cancelled */ }
}

/** "JPG · 2400 × 1600 · 1.8 MB"; a clip: "클립 · 0:06 · MP4 · 1920 × 1080" (no file of its own, no size; the line shows the clip icon before it). */
const fileLine = (it) => [it.clip ? t("클립") + " · " + fmtClock((it.clip.b - it.clip.a) / 1000) : null, (it.ext || "").toUpperCase() || null, it.width ? `${it.width} × ${it.height}` : null, it.size ? fmtSize(it.size) : null].filter(Boolean).join(" · ");
/** Folder paths of an item: "레퍼런스 › 성과 요새". */
function folderPath(id) {
  const out = [];
  for (let f = folderOf(id), n = 0; f && n < 8; f = f.parent ? folderOf(f.parent) : null, n++) out.unshift(f.name);
  return out.join(" › ");
}
/** Where the original is, in one line (the only place "only on this device" shows). */
const originalState = (it) => DS.originalState(it);
/** The sync status changed: the original line of an open info sheet or inspector follows (one repaint at a time). */
function infoOrigRefresh() {
  for (const o of document.querySelectorAll("#i-orig")) {
    if (!o._paint || o._busy) continue;
    o._busy = true;
    o._paint().finally(() => { o._busy = false; });
  }
}

/** A paper link item: paper metadata and no original yet (its PDF may be found again). */
const isPaperLink = (it) => !!(it && it.cite && !it.file);

/** One author as shown short ("family", else literal) and expanded ("given family"). */
function citeAuthorName(a) {
  if (!a || typeof a !== "object") return { short: "", full: "" };
  const family = String(a.family || "").trim(), given = String(a.given || "").trim(), literal = String(a.literal || "").trim();
  if (literal) return { short: literal, full: literal };
  const short = family || given;
  const full = [given, family].filter(Boolean).join(" ");
  return { short, full: full || short };
}
/** The author row's values: up to three surnames (else literals) plus "외 n명"; expanded, all "이름 성". */
function citeAuthorTexts(c) {
  const names = (Array.isArray(c && c.author) ? c.author : []).map(citeAuthorName).filter((a) => a.short);
  const more = Math.max(0, Number(c && c.more) || 0);
  const extra = Math.max(0, names.length - 3) + more;
  const short = names.slice(0, 3).map((a) => a.short).join(", ") + (extra ? (names.length ? " " : "") + t("외 {0}명", extra) : "");
  const full = names.map((a) => a.full || a.short).join(", ") + (more ? (names.length ? " " : "") + t("외 {0}명", more) : "");
  return { short, full, expandable: full !== short };
}
/** The "학회·학술지" row: container, volume(issue) and pages, joined for what is there. */
function citeVenue(c) {
  const container = String(c.container || "").trim();
  const volume = String(c.volume || "").trim();
  const issue = String(c.issue || "").trim();
  const head = [container, volume + (issue ? `(${issue})` : "")].filter(Boolean).join(" ");
  const page = String(c.page || "").trim();
  return [head, page ? t("{0}쪽", page) : ""].filter(Boolean).join(", ");
}
/** One DOI/arXiv row: the value is a link to https://doi.org/… or https://arxiv.org/abs/… made here. */
function citeIdRow(label, key, value, desk) {
  if (!value) return "";
  const url = `https://${key === "doi" ? "doi.org/" : "arxiv.org/abs/"}${value}`;
  const link = desk
    ? `<button type="button" class="cite-link st" data-open-web="${esc(url)}"><span class="path">${esc(value)}</span>${ico("openExternal")}</button>`
    : `<a class="cite-link" href="${esc(url)}" target="_blank" rel="noopener noreferrer"><span class="path">${esc(value)}</span>${ico("openExternal")}</a>`;
  return `<div class="row wrap" id="i-cite-${key}"><span>${label}</span><span class="v">${link}${desk ? `<button class="copybtn st" id="i-copy-${key}" type="button" aria-label="${t("복사")}" title="${t("복사")}">${ico("copy")}</button>` : ""}</span></div>`;
}
/** The "논문 정보" group (shown only when the item has `cite`; nothing editable, all values escaped). */
function citeGroupHtml(it, desk = false) {
  const c = it && it.cite;
  if (!c) return "";
  const rows = [];
  const authors = citeAuthorTexts(c);
  if (authors.short) {
    rows.push(authors.expandable
      ? `<button type="button" class="row wrap st cite-toggle" id="i-cite-authors" aria-expanded="false" data-short="${esc(authors.short)}" data-full="${esc(authors.full)}"><span>${t("저자")}</span><span class="v"><span class="path" id="i-cite-authors-v">${esc(authors.short)}</span>${ico("chev")}</span></button>`
      : `<div class="row wrap"><span>${t("저자")}</span><span class="v"><span class="path">${esc(authors.short)}</span></span></div>`);
  }
  const year = (/^(\d{4})/.exec(String(c.issued || "").trim()) || [])[1] || "";
  if (year) rows.push(`<div class="row"><span>${t("연도")}</span><span class="v">${esc(year)}</span></div>`);
  const venue = citeVenue(c);
  if (venue) rows.push(`<div class="row wrap"><span>${t("학회·학술지")}</span><span class="v"><span class="path">${esc(venue)}</span></span></div>`);
  rows.push(citeIdRow("DOI", "doi", String(c.doi || "").trim(), desk));
  rows.push(citeIdRow("arXiv", "arxiv", String(c.arxiv || "").trim(), desk));
  const abs = String(c.abstract || "").trim();
  if (abs) {
    rows.push(`<button type="button" class="row wrap st cite-toggle" id="i-cite-abstract" aria-expanded="false"><span>${t("초록")}</span><span class="v"><span class="path cite-abs" id="i-cite-abstract-v">${esc(abs)}</span>${ico("chev")}</span></button>`);
  }
  return `<div class="i-cite" id="i-cite"><div class="i-lbl">${t("논문 정보")}</div><div class="group">${rows.join("")}</div></div>`;
}
/** "PDF 다시 찾기" for a paper link item, with why it is off when it cannot run. */
function refindBtnHtml(it, cls, idAttr = "") {
  if (!isPaperLink(it)) return "";
  const st = DS.refindState ? DS.refindState() : { ok: true, why: "" };
  const why = st.ok ? "" : `<span class="refind-why">${esc(st.why)}</span>`;
  const id = idAttr ? ` id="${esc(idAttr)}"` : "";
  return `<button type="button" class="${cls} refind"${id} data-refind="${esc(it.id)}"${st.ok ? "" : ` disabled title="${esc(st.why)}"`}>${esc(t("PDF 다시 찾기"))}</button>${why}`;
}

/**
 * The date taken as markup: its wall clock (UTC getters) and, when its known offset differs from this device's,
 * " (UTC+09:00)": each a span of its own, which `.row .v.taken` stacks when the offset is there (the value column is narrow).
 */
function fmtTaken(it) {
  const ms = it.taken, d = new Date(ms), p = (x) => String(x).padStart(2, "0");
  const s = `${d.getUTCFullYear()}/${p(d.getUTCMonth() + 1)}/${p(d.getUTCDate())} ${p(d.getUTCHours())}:${p(d.getUTCMinutes())}`;
  const off = it.taken_off;
  if (off == null || off === takenLocalOffset(ms)) return `<span>${esc(s)}</span>`;
  const a = Math.abs(off);
  return `<span>${esc(s)}</span> <span>(UTC${off < 0 ? "-" : "+"}${p(Math.floor(a / 60))}:${p(a % 60)})</span>`;
}

/**
 * The item's information: one component, shown as the phone's info sheet
 * (openInfo) and as the desktop's inspector (7-desktop.js). Title and file
 * line, grouped rows (rating, folder, original, merged copies), tags, note,
 * address, colours, properties and the actions. `desk`: the inspector's
 * variant (preview on top, its own buttons: open with the default app, export,
 * show in folder). A link item has no original: no open, save or export, and
 * "원본 링크에서 보기" is the main button.
 */
function infoHtml(it, desk = false) {
  const n = (it.members || []).length;
  const folders = it.folders.map((f) => folderPath(f)).filter(Boolean).join(", ") || t("없음");
  const starBtns = (star) => [1, 2, 3, 4, 5].map((k) => `<button data-s="${k}" class="${star >= k ? "on" : ""}" aria-label="${t("별 {0}개", k)}" aria-pressed="${star >= k}">${ico("star")}</button>`).join("");
  const file = !isLink(it) && !it.pending && !it.board;
  const urlLabel = isLink(it) ? t("링크 주소") : t("출처 주소");
  const stars = `<div class="row"><span>${t("별점")}</span><span class="stars" id="i-stars" role="group" aria-label="${t("별점")}">${starBtns(it.star)}</span></div>`;
  // A folder path may be long: it wraps (words whole) and shows all of it.
  const rows = `<button class="row wrap st" id="i-fadd"><span>${t("폴더")}</span><span class="v"><span class="path" id="i-folders">${esc(folders)}</span>${ico("chev")}</span></button>
      ${it.board ? "" /* a board has no original */ : it.clip ? `<div class="row wrap" id="i-origrow"><span>${t("원본")}</span><span class="v"><span class="path" id="i-orig">…</span></span><button class="chip st" id="i-origopen" type="button" hidden>${t("원본 열기")}</button></div>`
                : `<div class="row"><span>${t("원본")}</span><span class="v"><span id="i-orig">…</span></span></div>`}
      ${n > 1 ? `<div class="row" id="i-dups"><span class="lbl">${t("같은 사진 {0}개가 합쳐져 있습니다", n)}</span><button class="chip st" id="i-tidy">${t("정리")}</button></div>` : ""}
      ${it.siblings > 1 ? `<div class="row"><span class="lbl">${t("{0}개 버전을 합쳐 보임", it.siblings)}</span></div>` : ""}`;
  // The desktop preview never crops: when the size is known the box takes the picture's own aspect ratio (style.css .i-prev.fit).
  const head = `${it.board ? `<div class="i-prev i-board" data-bthumb="${esc(it.id)}">${boardThumbInner(it)}</div>` : desk ? `<div class="i-prev${it.has_thumb && it.width > 0 && it.height > 0 ? " fit" : ""}" id="i-prev">${it.has_thumb ? `<img alt="" draggable="false"${it.width > 0 && it.height > 0 ? ` style="--ar:${it.width / it.height}"` : ""}>` : `<span>${esc((it.ext || t("링크")).toUpperCase())}</span>`}</div>` : ""}
    ${it.pending ? `<p class="note-line" id="i-pending">${t("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다")}</p>` : ""}
    ${it.link ? `<p class="note-line" id="i-stale" hidden>${t("미리보기를 새로 받아 오는 중입니다")}</p>` : ""}
    <div class="ih"><div class="t"><input class="title" id="i-name" value="${esc(it.name)}" aria-label="${t("이름")}" enterkeyhint="done"><span class="file" id="i-file">${it.clip ? ico("clip") : ""}${esc(fileLine(it))}</span></div>
      ${desk || it.board ? "" : `<button class="rbtn st" id="i-share" aria-label="${esc(it.clip ? clipOutLabel(it, "share") : t("공유"))}">${ico("share")}</button>`}</div>`;
  const memo = `<div class="memo"><label for="i-note">${t("메모")}</label><textarea id="i-note" rows="1" placeholder="${t("메모를 남겨 보세요")}">${esc(it.annotation)}</textarea></div>`;
  const cite = citeGroupHtml(it, desk);
  const paper = isPaperLink(it);
  const rest = `<div class="memo"><label for="i-url">${urlLabel}</label>
    <div class="pval${desk ? " copy" : ""}"><textarea id="i-url" rows="1" placeholder="https://" inputmode="url" spellcheck="false" aria-label="${urlLabel}">${esc(it.url)}</textarea>${desk ? `<button class="copybtn st" id="i-copyurl" type="button" aria-label="${t("복사")}" title="${t("복사")}">${ico("copy")}</button>` : ""}</div></div>
    <div class="group">
      ${it.palette.length ? `<div class="row"><span>${t("색상")}</span><span class="v palette">${it.palette.map((c) => `<span style="background:${hex(c)}" title="${hex(c)}"></span>`).join("")}</span></div>` : ""}
      ${it.width ? `<div class="row"><span>${t("크기")}</span><span class="v">${it.width} × ${it.height}</span></div>` : ""}
      ${it.clip ? `<div class="row"><span>${t("길이")}</span><span class="v">${fmtClock((it.clip.b - it.clip.a) / 1000)}</span></div>` : `<div class="row"><span>${t("파일 크기")}</span><span class="v">${fmtSize(it.size)}</span></div>`}
      <div class="row"><span>${t("형식")}</span><span class="v">${esc((it.ext || "-").toUpperCase())}</span></div>
      ${it.taken ? `<div class="row"><span>${t("찍은 날짜")}</span><span class="v taken">${fmtTaken(it)}</span></div>` : ""}
      <div class="row"><span>${t("추가한 날짜")}</span><span class="v">${fmtDate(it.added)}</span></div>
      <div class="row"><span>${t("수정한 날짜")}</span><span class="v">${fmtDate(it.modified)}</span></div>
    </div>`;
  // The desktop inspector follows the mockup's order (rating, tags, folder, original, note, the buttons), then the rest below.
  if (desk) return `${head}<div class="group">${stars}</div><div class="i-tagbox"><span class="i-lbl">${t("태그")}</span><div id="i-tags"></div></div><div class="group">${rows}</div>${memo}${cite}
    <div class="i-acts">
      ${file && !openableItem(it) ? `<button class="btn primary sm st" id="i-open-export">${t("내보내기…")}</button>` : file ? `<button class="btn primary sm st" id="i-open"${it.clip ? ` title="${esc(clipOutLabel(it, "open"))}"` : ""}>${it.clip ? t("원본 전체 열기") : t("원본 열기")}</button>` : `<span class="i-src${paper ? " pair" : ""}" id="i-src">${sourceLink(it.url, srcClass(it, true))}${paper ? refindBtnHtml(it, "btn sm st", "i-refind") : ""}</span>`}
      ${file ? `<button class="rbtn sm plain st" id="i-export" aria-label="${esc(it.clip ? clipOutLabel(it, "export") : t("내보내기"))}" title="${esc(it.clip ? clipOutLabel(it, "export") : t("내보내기"))}">${ico("upload")}</button>` : ""}
      ${it.deleted ? `<button class="rbtn sm plain st" id="i-restore" aria-label="${t("복원")}" title="${t("복원")}">${ico("restore")}</button><button class="rbtn sm plain danger st" id="i-del" aria-label="${t("영구 삭제")}" title="${t("영구 삭제")}">${ico("trash")}</button>`
                   : `<button class="rbtn sm plain st" id="i-trash" aria-label="${t("휴지통으로")}" title="${t("휴지통으로")}">${ico("trash")}</button>`}
    </div>${file ? `<div class="i-src row2" id="i-src">${sourceLink(it.url, srcClass(it, true))}</div>` : ""}${rest}`;
  return `${head}
    <div class="group">
      ${stars}
      ${rows}
    </div>
    <div id="i-tags"></div>
    ${memo}${cite}
    ${rest}
    <div class="actions" style="margin-top:0">
      <div class="i-src wide${paper ? " pair" : ""}" id="i-src">${sourceLink(it.url, srcClass(it, false))}${paper ? refindBtnHtml(it, "btn st", "i-refind") : ""}</div>
      ${!isLink(it) && !it.board && !NATIVE() /* (the share sheet has "save") */ ? `<button class="btn st" id="i-save">${ico("download")}${esc(it.clip ? clipOutLabel(it, "save") : t("저장"))}</button>` : ""}
      ${it.deleted ? `<button class="btn st" id="i-restore">${ico("restore")}${t("복원")}</button><button class="btn danger st" id="i-del">${ico("trash")}${t("영구 삭제")}</button>`
                   : `<button class="btn st" id="i-trash">${ico("trash")}${t("휴지통")}</button>`}
    </div>`;
}

/** The look of the info component's "원본 링크에서 보기": the main button on a link item. */
const srcClass = (it, desk) => `btn${isLink(it) ? " primary" : ""}${desk ? " sm" : ""} st`;

/**
 * Wire the info component in `root` for entry `it`. Edits are element
 * operations against the entry as stored now (another device may have changed
 * it, or merged it into an entry with another id, since it was shown).
 * `after(action)`: an action that leaves the item (trash, delete, tidy) ran.
 */
function bindInfo(root, it, after = () => closeAll()) {
  const cur = () => entryOf(DS.follow(it.id)) || it;
  const folders = (ids) => ids.map((f) => folderPath(f)).filter(Boolean).join(", ") || t("없음");
  const n = (it.members || []).length;
  let tags = null;
  const q = (sel) => $(sel, root);
  const save = async (patch) => { const x = await patchItem(DS.follow(it.id), patch); if (x) { Object.assign(it, x); if (tags) tags.set(x.tags); } return !!x; };
  q("#i-name").addEventListener("change", (e) => save({ name: e.target.value }));
  q("#i-name").addEventListener("keydown", (e) => { if (!composing(e) && e.key === "Enter") e.target.blur(); });
  q("#i-note").addEventListener("change", (e) => save({ annotation: e.target.value }));
  // An address wraps over as many lines as it needs; Enter writes it (blur),
  // and a pasted line break never ends up in the stored address.
  const urlIn = q("#i-url");
  // The source button and the "being fetched" line follow the address as written.
  const paintSource = (url) => {
    const box = q("#i-src");
    if (box) box.innerHTML = sourceLink(url, srcClass(it, !!q(".i-acts")));
  };
  const paintStale = (url) => previewStale(it, url).then((stale) => { const p = q("#i-stale"); if (p) p.hidden = !stale; });
  paintStale(it.url);
  urlIn.addEventListener("change", async (e) => {
    const typed = e.target.value.replace(/[\r\n]+/g, " ").trim();
    if (!(await save({ url: typed }))) { urlIn.value = it.url; return; } // a refused address goes back to the one before
    // As stored (the scheme may have been lower-cased); the desktop's list may not have heard of the write yet.
    const url = it.url.toLowerCase() === typed.toLowerCase() ? it.url : typed;
    urlIn.value = url;
    paintSource(url);
    paintStale(url);
  });
  urlIn.addEventListener("keydown", (e) => { if (!composing(e) && e.key === "Enter") { e.preventDefault(); e.target.blur(); } });
  const sh = q("#i-share");
  if (sh) sh.onclick = () => shareItem(cur());
  root.querySelectorAll("#i-stars [data-s]").forEach((b) => (b.onclick = () => {
    // Toggle against the rating stored now, not the one shown when it opened.
    const k = +b.dataset.s, star = cur().star === k ? 0 : k;
    root.querySelectorAll("#i-stars [data-s]").forEach((x) => { x.classList.toggle("on", +x.dataset.s <= star); x.setAttribute("aria-pressed", +x.dataset.s <= star); });
    save({ star });
  }));
  tags = tagInput(q("#i-tags"), cur().tags, null, (add, rem) => save({ add_tags: add, remove_tags: rem }), { compact: true });
  q("#i-fadd").onclick = () => {
    // One element operation per tap: folders another device added stay.
    openFolderPicker(cur().folders, async (f, state) => {
      const on = state === "true", patch = on ? { add_folders: [f] } : { remove_folders: [f] };
      if (!(await confirmClipLeavesLock([DS.follow(it.id)], patch)) || !(await save(patch))) return false;
      const now = new Set(cur().folders); // a native app's list may not have heard of the write yet
      if (on) now.add(f); else now.delete(f);
      const fe = q("#i-folders");
      if (fe) fe.textContent = folders([...now]);
      return true;
    }, { title: t("폴더 선택") });
  };
  if (it.clip) {
    // A clip: "name.ext (0:12–0:18)" and [원본 열기]; "원본이 삭제됨" when it is gone, "(휴지통)" while it is in the trash.
    Promise.resolve(DS.originalOf ? DS.originalOf(it) : null).catch(() => null).then((orig) => {
      const o = q("#i-orig");
      if (!o) return;
      if (!orig) { o.textContent = t("원본이 삭제됨"); return; }
      o.textContent = `${orig.name}${orig.ext ? "." + orig.ext : ""} (${fmtClock(it.clip.a / 1000)}–${fmtClock(it.clip.b / 1000)})${orig.deleted ? " · " + t("휴지통") : ""}`;
      const b = q("#i-origopen");
      if (b) { b.hidden = false; b.onclick = () => openClipOriginal(cur(), root); }
    });
  } else {
    const o = q("#i-orig");
    // Painted again while it is shown (infoOrigRefresh): an archive's acknowledgment ends "only on this device" with the
    // sheet still open (the memo and folder edited here reached the archive, the line still said so).
    if (o) o._paint = () => DS.originalState(cur()).then((s) => {
      // A video or PDF that got no preview here says why (one line: the person can tell it to whoever fixes it). An audio file has no frame to take.
      const why = (isVideo(it) || isPdf(it)) && !it.has_thumb ? videoPreviewWhy(it.id) : "";
      const sign = s === t("이 기기에만 있음"); // the sign the card shows
      // Why it stays only here when no device can take it.
      const big = sign && tooBigToSend(+it.size || 0) ? " · " + tooBigText() : "";
      const text = (why ? s + " · " + t("미리보기를 만들지 못함: {0}", why) : s) + big;
      if (o.textContent !== text || sign !== !!o.querySelector("svg")) {
        o.textContent = text;
        if (sign) o.insertAdjacentHTML("afterbegin", onlyHereIcon());
      }
    }, () => {});
    if (o) o._paint();
  }
  if (it.board) boardThumbWant(it.id);
  // The desktop's preview drags the item out of the window.
  if (DESK() && !it.board && DS.caps.dragOut) dragSource(q("#i-prev"), () => [it.id]);
  const pv = q("#i-prev img");
  if (pv) { const u = DS.thumb(it, "i" + it.id); if (u && u.then) u.then((x) => { if (x) pv.src = x; }); else if (u) pv.src = u; }
  const td = q("#i-tidy");
  if (td) td.onclick = async () => {
    if (!(await askConfirm({ title: t("같은 사진 {0}개를 하나로 정리할까요?", n), body: t("합쳐 보이던 태그·폴더·메모는 남는 하나에 모두 담기고, 나머지 사본은 영구 삭제됩니다. 파일은 30일 뒤 지워집니다."), ok: t("정리"), danger: true }))) return;
    after("tidy");
    try { toast(t("같은 사진 {0}개를 정리했습니다", await DS.tidy(DS.follow(it.id))), "ok"); } catch (e) { toast(e.message, "err"); }
  };
  const on = (sel, fn) => { const b = q(sel); if (b) b.onclick = fn; };
  on("#i-copyurl", () => copyText(q("#i-url").value, q("#i-copyurl")));
  on("#i-copy-doi", () => copyText(String((cur().cite || {}).doi || ""), q("#i-copy-doi")));
  on("#i-copy-arxiv", () => copyText(String((cur().cite || {}).arxiv || ""), q("#i-copy-arxiv")));
  const au = q("#i-cite-authors");
  if (au) au.onclick = () => {
    const open = au.getAttribute("aria-expanded") === "true";
    const v = q("#i-cite-authors-v");
    if (v) v.textContent = open ? au.dataset.short : au.dataset.full;
    au.setAttribute("aria-expanded", String(!open));
  };
  const ab = q("#i-cite-abstract");
  if (ab) ab.onclick = () => {
    const open = ab.getAttribute("aria-expanded") === "true";
    const v = q("#i-cite-abstract-v");
    if (v) v.classList.toggle("open", !open);
    ab.setAttribute("aria-expanded", String(!open));
  };
  on("#i-save", () => saveItem(it));
  on("#i-open", () => openExternalItem(it));
  on("#i-export", () => exportItems([DS.follow(it.id)]));
  // A type the desktop does not hand to the default app: its main button exports instead.
  on("#i-open-export", () => exportItems([DS.follow(it.id)]));
  const act = async (action, msg, extra = {}) => { const prev = S.sel; S.sel = new Set([DS.follow(it.id)]); after(action); await batch(action, extra, msg); if (DESK()) S.sel = new Set([...prev].filter((x) => x !== it.id)); };
  on("#i-restore", () => act("restore", t("복원했습니다")));
  on("#i-del", async () => { const r = await confirmDeleteForever({ ids: [DS.follow(it.id)], title: t("영구 삭제할까요? 되돌릴 수 없습니다.") }); if (r) act("delete", t("영구 삭제했습니다"), { more: r.clips }); });
  on("#i-trash", () => act("trash", t("휴지통으로 옮겼습니다")));
  return { tags };
}

/**
 * What a clip's file-out actions are called: a clip has no file of its
 * own, so these carry its original, whole. `what`: "open" (with the default app), "export", "copy", "share", "save", "drag".
 */
function clipOutLabel(it, what) {
  return {
    open: isAudio(it) ? t("원본 오디오를 기본 앱으로 열기") : t("원본 동영상을 기본 앱으로 열기"), export: t("원본 전체 내보내기…"), copy: t("원본 전체 복사"),
    share: t("원본 전체 공유"), save: t("원본 전체 저장"), drag: t("원본 전체"),
  }[what];
}
/** Nothing to hand out: every one of `ids` is a clip whose original is gone (it has no file of its own). */
async function nothingToHandOut(ids) {
  for (const id of ids) {
    const it = entryOf(id);
    if (!it || !it.clip) return false;
    if (await Promise.resolve(DS.originalOf(it)).catch(() => null)) return false;
  }
  return ids.length > 0;
}
/** A mood board is no file: nothing of it goes out of the window. */
const noBoardFile = () => toast(t("보드는 파일이 아니라서 밖으로 꺼낼 수 없습니다"));
/** `ids` without the boards among them, and the words for those left out ("" when there were none). */
function withoutBoards(ids) {
  const files = ids.filter((id) => !(entryOf(id) || {}).board), n = ids.length - files.length;
  return { files, left: n ? t("보드 {0}개는 파일이 아니라서 뺐습니다", n) : "" };
}
/** "Open with the default app" (desktop): a clip opens its original and says so. */
async function openExternalItem(it) {
  if (it.board) return noBoardFile();
  if (await nothingToHandOut([DS.follow(it.id)])) return toast(t("원본이 삭제됨"), "err");
  return DS.openExternal(DS.follow(it.id)).then(
    () => { if (it.clip) toast(t("클립 구간({0}–{1})이 아니라 원본 전체가 열립니다", fmtClock(it.clip.a / 1000), fmtClock(it.clip.b / 1000))); },
    (e) => toast(e.message, "err"));
}
/** Save (phone; the desktop's "save" is opening it): a clip saves its original, whole. */
function saveItem(it) {
  if (it.board) return noBoardFile();
  if (it.clip) toast(t("클립 구간이 아니라 원본 전체를 저장합니다"));
  return DS.save(it).catch((e) => toast(e.message, "err"));
}
/** Copy on the desktop: a clip copies its original file (`ids` are what is selected). */
async function copyItems(ids) {
  const { files, left } = withoutBoards(ids);
  if (left && !files.length) return noBoardFile();
  if (await nothingToHandOut(files)) return toast(t("원본이 삭제됨"), "err");
  const clips = files.map(entryOf).filter((x) => x && x.clip).length;
  return DS.copy(files).then(
    (m) => toast([clips ? t("원본 전체를 복사했습니다") : m || t("복사했습니다"), left].filter(Boolean).join(" · "), "ok"),
    (e) => toast(e.message, "err"));
}
/**
 * The original of a clip, opened in the viewer (the info line's [원본 열기]): its range is the clip's A and B, as from the
 * viewer's own pill (4-viewer.js). From the grid or the inspector the viewer opens on it; over a viewer the sheet closes first.
 */
async function openClipOriginal(clip, root = null) {
  let orig = null;
  try { orig = await DS.originalOf(clip); } catch (_) { orig = null; }
  if (!orig) return toast(t("원본이 삭제되어 열 수 없습니다"), "err");
  const inSheet = !!(root && root.closest && root.closest(".sheet")); // the info sheet / dialog (the inspector is no sheet)
  if (inSheet) closeTop();
  if (S.viewerOpenOriginal) { setTimeout(() => S.viewerOpenOriginal && S.viewerOpenOriginal(clip), 280); return; }
  const open = () => {
    playerPresetLoop(orig.id, clip.clip.a, clip.clip.b);
    let i = S.list.findIndex((x) => x.id === orig.id);
    if (i < 0) {
      const at = S.list.findIndex((x) => x.id === clip.id);
      i = at >= 0 ? at + 1 : 0;
      S.list.splice(i, 0, orig); // not in this list (another view, a filter): it is put next to the clip for this viewing
    }
    openViewer(i);
  };
  if (inSheet) setTimeout(open, 280); else open();
}

/** Files out to a folder the person picks (desktop). */
async function exportItems(ids) {
  const { files, left } = withoutBoards(ids);
  if (left && !files.length) return noBoardFile();
  try {
    if (await nothingToHandOut(files)) return toast(t("원본이 삭제됨"), "err");
    const dir = await DS.pickFolder(t("내보낼 폴더"));
    if (!dir) return;
    toast([await DS.exportTo(files, dir), left].filter(Boolean).join(" · "), "ok");
  } catch (e) { toast(e.message, "err"); }
}

/**
 * The info sheet (phone): the info component in a sheet that stops at half and
 * full height (tap the handle, or drag anywhere on the screen; typing opens it
 * fully). `host`: the viewer it belongs to.
 */
function openInfo(it, onChanged, host = null) {
  const sh = openSheet(infoHtml(it), () => { if (host) host.classList.remove("with-info"); if (onChanged) onChanged(); },
    { cls: "info half", clear: !!host, label: t("정보"), drag: { host } });
  sh.id = "info-sheet";
  bindInfo(sh, it);
  return sh;
}
/** The drag's speed over its last ~120 ms (px/ms; down and right are positive). */
function dragVelocity(samples, pos, time) {
  let ref = null;
  for (let i = samples.length - 1; i >= 0; i--) {
    if (time - samples[i].t > 120) break;
    ref = samples[i];
  }
  if (!ref) return 0;
  const dt = time - ref.t;
  return dt > 0 ? (pos - ref.pos) / dt : 0;
}
/**
 * A phone bottom sheet follows a downward drag (from the handle, and — unless
 * `dismiss` is "handle" — from the body while it is at the top) and settles on
 * its stops. `opts`: { stops: ["open"] or ["half","full"], host, dismiss:
 * "body"|"handle", canDismiss() }. Thresholds are fixed pixels or a flick
 * speed, never a share of the viewport, so a tablet needs the same finger
 * travel as a phone.
 *
 * Stops: a sheet with ["half","full"] (the info sheet) keeps the viewer's photo
 * above its half position through `host` (--info-top). Both stops scroll: the
 * body scrolls first; a downward pull at the top is the sheet's. The handle is
 * a button (tap toggles the two stops, or closes a one-stop sheet).
 *
 * Returns { destroy }: call it when the sheet closes (removes the listeners).
 */
function bindSheetDrag(sh, opts = {}) {
  const grab = $(".grab", sh);
  const scrim = sh.previousElementSibling && sh.previousElementSibling.classList.contains("scrim") ? sh.previousElementSibling : null;
  const twoStops = (opts.stops || []).includes("full");
  const handleOnly = opts.dismiss === "handle";
  const canDismiss = opts.canDismiss || (() => true);
  const host = opts.host || null;
  const fullH = () => sh.offsetHeight;
  const halfH = () => Math.round(innerHeight * 0.526); // the mockup: 444 of 844
  const gap = () => Math.max(0, fullH() - halfH());
  /** The field being typed in (a phone's keyboard is up, or comes with the next tap on it). */
  const typing = () => {
    const a = document.activeElement;
    return a && a !== sh && sh.contains(a) && a.matches("input, textarea, [contenteditable]") ? a : null;
  };
  /** A field typed in needs the whole sheet, its part above a phone's keyboard. */
  let revealTimer = 0;
  const reveal = () => {
    const a = typing();
    if (!a) return;
    const was = sh.classList.contains("full");
    if (twoStops && !was) set(true);
    clearTimeout(revealTimer);
    // (after the sheet's own move: a rectangle read during it is where the sheet passes, not where it stops)
    revealTimer = setTimeout(() => {
      if (typing() !== a) return;
      const vv = window.visualViewport, s = sh.getBoundingClientRect(), r = a.getBoundingClientRect();
      const top = Math.max(s.top, vv ? vv.offsetTop : 0) + 12, bottom = Math.min(s.bottom, vv ? vv.offsetTop + vv.height : innerHeight) - 12;
      if (r.bottom > bottom) sh.scrollTop += Math.min(r.bottom - bottom, r.top - top);
      else if (r.top < top) sh.scrollTop -= top - r.top;
    }, was ? 60 : 300);
  };
  const set = (full) => {
    if (!twoStops) return;
    sh.classList.toggle("full", full);
    sh.classList.toggle("half", !full);
    if (!full) {
      sh.scrollTop = 0;
      // Folded while typing: the field lets go, and the keyboard goes down with it (a tap on the field opens the sheet again).
      const a = typing();
      if (a) a.blur();
    }
    grab.setAttribute("aria-label", full ? t("정보 시트 접기") : t("정보 시트 펼치기"));
    grab.setAttribute("aria-expanded", String(full));
  };
  const relayout = () => {
    if (twoStops) sh.style.setProperty("--half-h", halfH() + "px");
    if (host) host.style.setProperty("--info-top", innerHeight - halfH() + "px");
  };
  if (twoStops) {
    set(false);
    if (host) host.classList.add("with-info");
  }
  relayout();
  grab.removeAttribute("aria-hidden");
  grab.setAttribute("role", "button");
  grab.tabIndex = 0;
  if (!twoStops) grab.setAttribute("aria-label", t("닫기"));

  let drag = null, moved = false, dismissing = false, swallowTimer = 0;
  // A drag ends with a click on whatever it started on (a button, the scrim):
  // swallow that one click, or it would also press the button / close the sheet.
  const swallowClick = (e) => {
    e.preventDefault(); e.stopPropagation();
    clearTimeout(swallowTimer);
    window.removeEventListener("click", swallowClick, true);
  };
  const arm = () => {
    clearTimeout(swallowTimer);
    window.removeEventListener("click", swallowClick, true);
    window.addEventListener("click", swallowClick, true);
    swallowTimer = setTimeout(() => window.removeEventListener("click", swallowClick, true), 500);
  };
  /** Go back to a stop (or open), the finger's place easing to it. */
  const settle = (which) => {
    sh.classList.remove("dragging");
    if (twoStops) set(which === "full");
    sh.style.transform = "";
    if (scrim) scrim.style.opacity = "";
  };
  /** Slide the sheet out from where the finger left it, then close the layer. */
  const dismiss = (back) => {
    if (!canDismiss()) return settle(back);
    dismissing = true;
    sh.classList.remove("dragging");
    void sh.offsetHeight; // the transition starts from the current place, not from the open one
    sh.classList.remove("open");
    sh.style.transform = "";
    if (scrim) { scrim.classList.remove("open"); scrim.style.opacity = ""; }
    closeLayer(sh);
  };
  const begin = (e) => {
    if (dismissing || e.button > 0) return; // the right / middle mouse button
    if (e.target.closest("input, textarea, select, [contenteditable], [data-nodrag]")) return; // typing, placing the caret; a picker that takes the drag itself (7g-colorpick.js)
    if (handleOnly && !e.target.closest(".grab")) return;
    if (sh.scrollTop > 0) return; // the body is scrolling: the gesture belongs to it
    const full = twoStops && sh.classList.contains("full");
    drag = { x: e.clientX, y: e.clientY, base: full ? 0 : twoStops && sh.classList.contains("half") ? gap() : 0, id: e.pointerId, dy: 0, full, samples: [] };
    moved = false;
  };
  const move = (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
    drag.dy = dy;
    if (!moved) {
      if (Math.hypot(dx, dy) < 8) return;
      if (Math.abs(dx) > Math.abs(dy)) { drag = null; return; } // horizontal: not ours
      // Up scrolls the content, except from the (non-scrolling) half sheet.
      if (dy < 0 && !(twoStops && !drag.full)) { drag = null; return; }
      moved = true;
      sh.setPointerCapture(e.pointerId);
      sh.classList.add("dragging");
    }
    drag.samples.push({ t: performance.now(), pos: e.clientY });
    if (drag.samples.length > 8) drag.samples.shift();
    if (e.cancelable) e.preventDefault();
    const at = Math.max(0, drag.base + dy);
    sh.style.transform = `translateY(${at}px)`;
    if (scrim && !twoStops) scrim.style.opacity = String(1 - Math.min(0.9, at / Math.max(1, fullH())));
  };
  const end = (e, clickFollows) => {
    if (!drag || e.pointerId !== drag.id) return;
    const d = drag;
    drag = null;
    const at = Math.max(0, d.base + d.dy);
    const v = dragVelocity(d.samples, e.clientY, performance.now());
    sh.classList.remove("dragging");
    if (!moved) { sh.style.transform = ""; return; }
    if (clickFollows) arm(); // the pointerup's click is not a press
    if (!twoStops) {
      if (at >= 110 || (v > 0.5 && at > 20)) dismiss("open");
      else settle("open");
      return;
    }
    const g = gap();
    if (at >= g + 110 || (v > 0.5 && at > g + 20)) return dismiss("half");
    if (d.full) {
      if (at > g / 2 || (v > 0.5 && at > 20)) return settle("half");
      return settle("full");
    }
    if (g - at >= 72 || (v < -0.4 && at < g - 20)) return settle("full");
    settle("half");
  };
  grab.addEventListener("click", () => {
    if (dismissing) return;
    if (moved) { moved = false; return; }
    if (twoStops) set(!sh.classList.contains("full"));
    else dismiss("open");
  });
  grab.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    e.preventDefault();
    if (twoStops) set(!sh.classList.contains("full"));
    else dismiss("open");
  });
  if (twoStops) {
    sh.addEventListener("focusin", (e) => { if (e.target.matches("input, textarea") && !sh.classList.contains("full")) set(true); });
    // A tap on the field that still has the focus brings no focusin (the keyboard was put down, the sheet folded): this does.
    sh.addEventListener("click", (e) => { if (e.target.matches("input, textarea") && e.target === typing()) reveal(); });
  }
  for (const el of [sh, scrim]) {
    if (!el) continue;
    el.addEventListener("pointerdown", begin);
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", (e) => end(e, true));
    el.addEventListener("pointercancel", (e) => end(e, false));
  }
  // The body scrolls; a downward pull at its top must reach the drag before
  // the browser takes the gesture for a scroll.
  sh.addEventListener("touchmove", (e) => {
    if (!drag || e.touches.length !== 1) return;
    const dy = e.touches[0].clientY - drag.y;
    if (dy > 0 && Math.abs(e.touches[0].clientX - drag.x) <= Math.abs(dy) && sh.scrollTop <= 0 && e.cancelable) e.preventDefault();
  }, { passive: false });
  // a wheel / trackpad scroll in the half sheet opens it fully
  if (twoStops) sh.addEventListener("wheel", (e) => { if (e.deltaY > 0 && !sh.classList.contains("full")) set(true); }, { passive: true });
  // A phone's keyboard coming up (the page shrinks, or the visual viewport over it) over a field being typed in.
  const onResize = () => { relayout(); reveal(); };
  window.addEventListener("resize", onResize);
  if (window.visualViewport) window.visualViewport.addEventListener("resize", onResize);
  return {
    /** The sheet is not the top layer any more: a swipe in progress ends where it started. */
    cancel() {
      if (!drag) return;
      const d = drag;
      drag = null;
      settle(twoStops ? (d.full ? "full" : "half") : "open");
    },
    destroy() {
      clearTimeout(revealTimer);
      window.removeEventListener("resize", onResize);
      if (window.visualViewport) window.visualViewport.removeEventListener("resize", onResize);
    },
  };
}
