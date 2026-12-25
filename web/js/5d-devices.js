// ------------------------------------------------------------------ devices, pairing, passwords, logout, folder settings

/** Small print under the menu: this device, the store, the library's checksum. */
function buildInfoHtml() {
  const i = DS.info();
  if (!i) return "";
  // "only on this device" shows only in the info sheet
  if (!i.backend) return `<span id="d-info" data-device="${esc(i.device)}">${esc(i.device)}${i.dir ? " · " + esc(i.dir) : ""}</span>`;
  return `<span id="d-info" data-device="${esc(i.device)}" data-digest="${esc(i.digest)}" data-backend="${esc(i.backend)}" data-leader="${i.leader ? 1 : 0}">${esc(i.device)} · #${i.counter} · ${esc(i.digest.slice(0, 8))} · ${i.backend === "opfs" ? "OPFS" : "IndexedDB"}${i.leader ? "" : " · tab"}</span>`;
}

function pairErrorText(e) {
  const m = String((e && e.message) || e);
  if (/^릴레이[(]/.test(m)) return m; // the desktop's own words (the offering device cannot reach its relay)
  if (/BadCode/.test(m)) return t("연결 코드는 12자입니다 (예: K7QM-2XPA-9RTD)");
  // The relay never answered: `e.relayHost` is the personal relay a link named, none for a typed code.
  if (/RelayDown/.test(m)) return e && e.relayHost ? t("릴레이({0})에 연결할 수 없습니다. PC의 동기화 설정에서 릴레이가 켜져 있는지 확인하세요", e.relayHost) : t("공식 릴레이에 연결할 수 없습니다. 코드 대신 PC의 '기기 추가' 화면에 있는 QR을 스캔하세요");
  if (/NoOffer/.test(m)) return t("이 코드를 기다리는 기기가 없습니다. 코드가 틀렸거나, 10분이 지났거나, 이미 쓰인 코드입니다. 그 기기에서 '기기 추가'를 다시 눌러 새 코드를 받으세요");
  if (/NotFound/.test(m)) return t("이 코드로 기다리는 기기를 찾지 못했습니다. 코드와, 그 기기에서 '기기 추가' 화면이 열려 있는지 확인해 주세요");
  if (/Used/.test(m)) return t("이미 쓴 코드입니다. 그 기기에서 '기기 추가'를 다시 눌러 새 코드를 받으세요");
  if (/Expired/.test(m)) return t("코드의 10분이 지났습니다. '기기 추가'를 다시 눌러 주세요");
  if (/TooManyAttempts/.test(m)) return t("잘못된 연결 시도가 많아 코드를 거뒀습니다. '기기 추가'를 다시 눌러 주세요");
  if (/Cancelled/.test(m)) return "";
  return t("연결하지 못했습니다: {0}", m);
}

// The official relay accepts this many simultaneous connections per library (room); the 17th device cannot join the room and
// syncs with nobody. It is the default of `MAX_PEERS` in relay/src/index.js: keep the two equal.
// A personal relay can lift its cap, so the add-device screen only warns and never blocks.
const RELAY_MAX_PEERS = 16;

/** How many devices are members of this library now (this one included, disconnected ones not), from the device list. */
function currentMemberCount() {
  return DS.devices().filter((d) => d.current).length;
}

/** The member count line, and the warning under it once this device would be one past the relay's cap. */
function addDeviceCountHtml() {
  const n = currentMemberCount();
  return `<p class="note-line" id="pair-members" data-count="${n}">${esc(t("이 스크랩북의 현재 기기: {0}대", n))}</p>
    <div class="notice warn" id="pair-members-warn" role="status" ${n >= RELAY_MAX_PEERS ? "" : "hidden"}>${ico("alert")}<div>${esc(t("이 스크랩북에는 이미 기기 {0}대가 있습니다. 릴레이에는 한 번에 {1}대까지만 연결됩니다. 쓰지 않는 기기는 '연결 끊기'로 정리하세요", n, RELAY_MAX_PEERS))}</div></div>`;
}

/**
 * "Add device": a one-time code + QR of the pairing link, served from this device for 10 minutes. After a 연결 끊기
 * the library password is asked first, and a switch (off again for the next sheet) offers a code that takes
 * the re-pair of a PC restored from a backup.
 */
async function openAddDevice() {
  if (publicPc()) return; // It introduces no device
  let offer = null, closed = false, timer = null, round = 0, password = "";
  const sh = openSheet(`<h3>${t("기기 추가")}</h3>
    <p class="gate-body">${t("새 기기에서 Gleanash 또는 Gleanash Go를 열고 '스크랩북에 연결하기'(Gleanash에서는 '다른 기기에서 연결하기')를 고른 뒤 이 코드를 넣거나 QR 코드를 찍으세요. 그 기기에서 스크랩북 비밀번호를 넣습니다.")}</p>
    ${addDeviceCountHtml()}
    <div id="pair-pw" hidden>
      <p class="gate-body">${t("연결을 끊은 적이 있어 스크랩북 비밀번호를 확인한 뒤 코드를 보여 줍니다")}</p>
      <div class="field"><input type="password" id="pair-pass" placeholder="${t("스크랩북 비밀번호")}" autocomplete="current-password"></div>
      <div class="actions"><button class="btn primary" id="pair-pass-ok">${ico("check")}${t("코드 보기")}</button></div>
    </div>
    <div id="pair-box" class="pair-box"><div class="spinner"></div></div>
    <label class="dlg-toggle" id="pair-restored-row" hidden><input type="checkbox" id="pair-restored"><span>${t("처음 보는 기기 연결")}<br><small>${t("백업에서 복원한 PC처럼 이 기기가 모르는 기기를 '다시 연결'할 때만 켜세요. 켜면 새 코드가 나옵니다")}</small></span></label>
    <div class="err" id="pair-err"></div>`, () => { closed = true; clearInterval(timer); if (offer) offer.cancel(); });
  sh.id = "add-device";
  const box = $("#pair-box", sh), err = $("#pair-err", sh), form = $("#pair-pw", sh), pass = $("#pair-pass", sh);
  const row = $("#pair-restored-row", sh), restored = $("#pair-restored", sh);
  let needs = {};
  try { needs = (await DS.pairNeeds()) || {}; } catch (_) { /* the offer says what is wrong */ }
  if (closed) return;
  const askPassword = (why) => { form.hidden = false; box.hidden = true; row.hidden = true; err.textContent = why || ""; pass.focus(); };
  // One round per code: a new password or the switch ends the one before.
  const show = async () => {
    const my = ++round, gone = () => closed || my !== round;
    clearInterval(timer);
    err.textContent = "";
    form.hidden = true;
    box.hidden = false;
    box.innerHTML = `<div class="spinner"></div>`;
    restored.disabled = true;
    if (offer) { const old = offer; offer = null; await old.cancel(); }
    if (gone()) return;
    // The code, then "done" or "failed" (membership §13.7: the new device's keys are certified for this epoch).
    let shown = null, resolveShown;
    // Under the code: the room on the build relay is not up, so only the QR and the link work; gone when it is up.
    const paintNote = (c) => { const n = $("#pair-note", sh); if (n) n.hidden = !c.build_down; };
    const shownP = new Promise((r) => (resolveShown = r));
    const finished = { done: null, fail: null };
    let o;
    try {
      o = await DS.pairOffer({
        password, restored: restored.checked,
        onCode: (c) => { if (gone()) return; shown = c; resolveShown(c); paintNote(c); },
        onDone: (j) => { if (gone()) return; if (finished.done) finished.done(j); else finished.early = ["done", j]; },
        onFail: (e) => { if (gone()) return; if (finished.fail) finished.fail(e); else finished.early = ["fail", e]; resolveShown(null); }, // before any code (the relay is down): do not wait for one
      });
    } catch (e) {
      if (gone()) return;
      if (e.code === "wrong_password" || e.code === "password_needed") return askPassword(e.message);
      box.innerHTML = "";
      err.textContent = e.code === "no_relay" ? t("릴레이 주소가 없어 기기를 연결할 수 없습니다") : pairErrorText(e);
      return;
    }
    if (gone()) { o.cancel(); return; }
    offer = o;
    const first = shown || (await shownP);
    if (gone()) return;
    if (!first) {
      // Failed before any code (the relay cannot be reached): only the error stays, not the "type this code or scan the QR" text or an empty code box.
      box.hidden = true;
      const intro = $(".gate-body", sh);
      if (intro) intro.hidden = true;
      err.textContent = pairErrorText(finished.early && finished.early[1]);
      return;
    }
    const { code, link, seconds } = first;
    const until = Date.now() + (seconds || 600) * 1000;
    box.innerHTML = `<div class="code" id="pair-code">${esc(code)}</div>
      <div class="notice" id="pair-note" hidden>${ico("info")}<div>${t("공식 릴레이에 연결할 수 없어 코드만으로는 연결되지 않습니다. 새 기기에서 QR을 스캔하거나 링크를 여세요")}</div></div>
      <div class="qr-wrap" id="pair-qr">${HQR.svg(link, 220)}</div>
      <div class="pair-link" id="pair-link">${esc(link)}</div>
      <div class="actions"><button class="btn" id="pair-copy">${ico("copy")}<span>${t("링크 복사")}</span></button></div>
      <p class="pair-left" id="pair-left"></p>`;
    paintNote(shown || {});
    row.hidden = !needs.restored;
    restored.disabled = false;
    const left = () => { const s = Math.max(0, Math.round((until - Date.now()) / 1000)); const el = $("#pair-left", sh); if (el) el.textContent = t("{0}분 {1}초 동안, 한 번만 쓸 수 있습니다", Math.floor(s / 60), s % 60); };
    left();
    timer = setInterval(left, 1000);
    $("#pair-copy", sh).onclick = async () => {
      try { await navigator.clipboard.writeText(link); toast(t("복사했습니다")); } catch (_) { toast(link); }
    };
    finished.done = (j) => {
      clearInterval(timer);
      if (gone()) return;
      row.hidden = true;
      box.innerHTML = `<div class="pair-ok" id="pair-ok">${ico("check")}<p>${esc(t("'{0}' 기기에 스크랩북을 보냈습니다. 그 기기에서 비밀번호를 넣으면 연결됩니다", j.name || "?"))}</p></div>`;
    };
    // A refused re-pair leaves the switch, so a new code can be asked for with it.
    finished.fail = (e) => {
      clearInterval(timer);
      if (gone()) return;
      box.innerHTML = "";
      err.textContent = pairErrorText(e);
    };
    if (finished.early) finished[finished.early[0]](finished.early[1]);
  };
  restored.onchange = () => show();
  const submit = () => { password = pass.value; if (password) show(); };
  $("#pair-pass-ok", sh).onclick = submit;
  pass.onkeydown = (e) => { if (e.key === "Enter") { e.preventDefault(); submit(); } };
  if (needs.password) askPassword(); else await show();
}

/** The device list as a dialog: the phone's 설정 → 기기, and the desktop's sidebar row. */
function openDevices() {
  // onTop: back from the backup screen the backup row's state may have changed (no redraw: the body keeps its focus).
  const sh = openSheet(`<h3>${t("기기")}</h3><div id="devices-body"></div>`, () => { devSheet = null; }, { cls: "wide", label: t("기기"), onTop: () => { const c = $("#dev-backup .cnt", sh); if (c && typeof backupStatusShort === "function") c.textContent = backupStatusShort(); } });
  sh.id = "devices";
  devSheet = sh;
  renderDevSheet();
}
let devSheet = null;
/** `force`: a membership change, even while a control in the sheet has the focus. */
function renderDevSheet(force) {
  if (!devSheet || !devSheet.isConnected) return;
  const c = $("#devices-body", devSheet);
  if (!force && c.contains(document.activeElement) && document.activeElement !== c) return; // not under the pointer's focus
  c.innerHTML = devicesBodyHtml();
  bindDevices(c, () => renderDevSheet(true)); // a button in the sheet was pressed: draw it even though it has the focus
}

/** §5.4: the same data key under a new password, for every device. */
function openChangePassword() {
  if (publicPc()) return;
  const sh = openSheet(`<h3>${t("스크랩북 비밀번호 바꾸기")}</h3>
    <p class="gate-body">${t("데이터는 다시 암호화할 필요가 없습니다 (데이터 키를 새 비밀번호로 다시 감쌉니다). 다른 기기도 연결되면 새 비밀번호를 쓰게 됩니다.")}</p>
    <div class="field"><input type="password" id="cp-old" placeholder="${t("지금 비밀번호")}" autocomplete="current-password"></div>
    <div class="field"><input type="password" id="cp-new" placeholder="${t("새 비밀번호 (8자 이상)")}" autocomplete="new-password"></div>
    <div class="field"><input type="password" id="cp-new2" placeholder="${t("새 비밀번호 한 번 더")}" autocomplete="new-password"></div>
    ${backupOn() ? `<p class="wipe-hint" id="cp-backup">${t("백업 폴더는 다음 백업 때 새 비밀번호로도 열리게 됩니다")}</p>` : ""}
    <div class="err" id="cp-err"></div>
    <div class="actions"><button class="btn primary" id="cp-ok">${ico("check")}${t("스크랩북 비밀번호 바꾸기")}</button></div>`, null, { label: t("스크랩북 비밀번호 바꾸기"), swallow: () => busy });
  sh.id = "change-password";
  let busy = false; // changing the password: the dialog stays until it is done
  $("#cp-ok", sh).onclick = async () => {
    const o = $("#cp-old", sh).value, n = $("#cp-new", sh).value, n2 = $("#cp-new2", sh).value, err = $("#cp-err", sh);
    if (n.length < 8) return (err.textContent = t("새 비밀번호는 8자 이상으로 해 주세요"));
    if (n !== n2) return (err.textContent = t("새 비밀번호 두 개가 다릅니다"));
    $("#cp-ok", sh).disabled = true;
    busy = true;
    err.textContent = t("비밀번호 바꾸는 중…");
    try {
      await DS.changePassword(o, n);
      busy = false;
      closeLayer(sh);
      toast(t("스크랩북 비밀번호를 바꿨습니다. 다른 기기도 연결되면 새 비밀번호를 쓰게 됩니다"));
    } catch (e) { busy = false; err.textContent = e.message; $("#cp-ok", sh).disabled = false; }
  };
}

/** Logging out wipes this device's copy: say first how much exists nowhere else. */
function logout() {
  // A public-PC session ends instead: it has nothing on disk to erase (5i-publicpc.js).
  if (DS.isDemo()) return void demoEndAsk(); // "end the demo" (5j-demoui.js): nothing is on disk to erase
  if (publicPc()) { closeAll(); setTimeout(publicPcEndAsk, 300); return; }
  if (APP() && DS.me().role === "archive") { closeAll(); setTimeout(appArchiveWipe, 300, true); return; } // 5k-app.js
  const lo = DS.localOnly();
  const only = lo.total;
  const c = DS.counts(), total = c.all + c.trash;
  closeAll();
  setTimeout(() => {
    const parts = [];
    if (lo.unknown) parts.push(t("이 기기에만 있는 것이 있는지 아직 확인하지 못했습니다. 다른 기기에 없는 것은 로그아웃하면 되찾을 수 없습니다."));
    if (lo.pictures) parts.push(t("이 기기에만 있는 사진 {0}장은 아직 다른 기기로 넘어가지 않았습니다. 로그아웃하면 지워지고 되찾을 수 없습니다.", lo.pictures));
    // After a disconnect the counts below are everything written here until the archive is met again.
    if (lo.recheck && (lo.edits || lo.addresses || lo.writes)) parts.push(recheckText(), t("확인이 끝나기 전에 로그아웃하면 보관 기기에 없는 변경은 되찾을 수 없습니다."));
    else {
      if (lo.edits) parts.push(t("다른 기기에 아직 보내지 않은 편집 {0}개도 사라집니다.", lo.edits));
      if (lo.addresses) parts.push(t("아직 그림을 받아 오지 않은 주소만 있는 항목 {0}개도 사라집니다.", lo.addresses));
      // Deletes, folders, device and library changes no archive has yet (A13).
      if (lo.writes) parts.push(t("다른 기기에 아직 보내지 않은 다른 변경(삭제, 폴더, 이름 등) {0}개도 사라집니다.", lo.writes));
    }
    const sh = openSheet(`<h3>${t("로그아웃")}</h3>
      <p class="gate-body" id="lo-text" data-only="${only}" data-recheck="${lo.recheck ? 1 : 0}" data-pictures="${lo.pictures}" data-edits="${lo.edits}" data-addresses="${lo.addresses}" data-writes="${lo.writes}">${parts.length
        ? `<b class="warn-text">${parts.map(esc).join("<br>")}</b>`
        : t("이 기기에 저장된 스크랩북(항목 {0}개)와 키를 지웁니다. 다시 쓰려면 다른 기기에서 '기기 추가'로 연결하세요.", total)}</p>
      <p class="wipe-hint" id="lo-member">${NATIVE() ? t("로그아웃해도 이 기기는 스크랩북의 구성원으로 남습니다. 다른 기기의 기기 목록에서 이 기기의 '연결 끊기'를 하세요.") : t("로그아웃해도 이 기기는 스크랩북의 구성원으로 남습니다. 다른 기기의 기기 목록에서 이 기기의 '연결 끊기'를 하세요. 공용 컴퓨터라면 꼭 하세요.")}</p>
      ${NATIVE() ? "" : `<p class="wipe-hint" id="lo-copies">${t("다운로드 폴더에 저장한 파일과 클립보드 기록은 로그아웃해도 지워지지 않습니다. 직접 지워 주세요.")}</p>
      <p class="wipe-hint">${t("앱 아이콘만 지우면 이 기기의 데이터가 남을 수 있습니다. 먼저 로그아웃한 뒤 앱을 지우세요.")}</p>`}
      <div class="notice danger" id="lo-err" role="alert" hidden></div>
      <div class="actions"><button class="btn" id="lo-no">${t("취소")}</button><button class="btn danger" id="lo-yes">${ico("logout")}${only > 0 && !lo.recheck ? t("항목 {0}개와 함께 지우고 로그아웃", only) : t("지우고 로그아웃")}</button></div>`,
      // Once the wipe has started the library is closed in this page: the sheet stays until it is done or the tab goes.
      null, { swallow: () => wiping });
    sh.id = "logout";
    let wiping = false;
    const yes = $("#lo-yes", sh), err = $("#lo-err", sh);
    $("#lo-no", sh).onclick = () => closeTop();
    yes.onclick = async () => {
      wiping = true;
      yes.disabled = true;
      $("#lo-no", sh).hidden = true;
      err.hidden = true;
      try { await DS.wipe(); } catch (e) {
        console.error(e);
        err.innerHTML = `${ico("alert")}<div><b>${esc(NATIVE() ? t("이 기기의 데이터를 다 지우지 못했습니다. 앱을 완전히 닫았다가 다시 열고 시도하세요.") : t("이 기기의 데이터를 다 지우지 못했습니다. 이 앱을 연 다른 탭과 창을 닫고 다시 시도하세요."))}</b><br><small>${esc(String((e && e.message) || e))}</small></div>`;
        err.hidden = false;
        yes.innerHTML = `${ico("refresh")}${t("다시 시도")}`;
        yes.disabled = false;
        return;
      }
      location.replace("/");
    };
  }, 300);
}

/** Settings of the folder being viewed: name, password, delete. */
function openFolderSettings(id) {
  if (!folderOf(id)) return;
  // A hub. What it opens (a name, a password, the unlock) goes over it, and when that closes this
  // sheet is the top again and draws the folder as it is now. Deleting the folder closes every layer (the view changes).
  const sh = openSheet(`<div id="fs-body"></div>`, null, { onTop: () => draw() });
  sh.id = "folder-settings";
  const body = $("#fs-body", sh);
  let lastId = ""; // the entry last pressed: the redraw keeps the focus on it
  body.addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) lastId = b.id; });
  function draw() {
    const f = folderOf(id);
    if (!f) { closeLayer(sh); return; } // gone (deleted on another device)
    const closed = isClosed(id);
    body.innerHTML = `<h3>${esc(f.name)}</h3><div class="list">
    ${closed ? "" : `<button class="nav" id="fs-rename">${ico("edit")}<span class="lbl">${t("폴더 이름 바꾸기")}</span></button>`}
    ${f.locked ? (closed ? `<button class="nav" id="fs-open">${ico("unlock")}<span class="lbl">${t("열기")}</span></button>`
      : `<button class="nav" id="fs-relock">${ico("lock")}<span class="lbl">${t("지금 잠그기")}</span></button>
         <button class="nav" id="fs-lock">${ico("key")}<span class="lbl">${esc(t("'{0}' 폴더 비밀번호 바꾸기", f.name))}</span></button>
         <button class="nav" id="fs-unlock">${ico("unlock")}<span class="lbl">${t("비밀번호 없애기")}</span></button>`)
      : `<button class="nav" id="fs-lock">${ico("key")}<span class="lbl">${esc(t("'{0}' 폴더에 비밀번호 걸기", f.name))}</span></button>`}
    ${closed ? "" : `<button class="nav" id="fs-delete">${ico("trash")}<span class="lbl">${t("폴더 삭제")}</span></button>`}</div>`;
    const on = (sel, fn) => { const b = $(sel, body); if (b) b.onclick = fn; };
    on("#fs-open", () => unlockFolder(id)); // a right password opens the folder's view, which closes every layer
    on("#fs-relock", async () => { const r = await DS.relockFolder(id); draw(); relockToast(r); });
    on("#fs-rename", async () => {
      const n = await askText({ title: t("폴더 이름"), value: folderOf(id) ? folderOf(id).name : f.name, icon: "edit" });
      if (!n || !n.trim()) return;
      try { await DS.updateFolder(id, { name: n.trim() }); draw(); } catch (e) { toast(e.message); }
    });
    on("#fs-unlock", async () => {
      try { await DS.removeLock(id); draw(); toast(t("폴더 비밀번호를 없앴습니다")); } catch (e) { toast(e.message); }
    });
    on("#fs-delete", async () => {
      if (!(await askConfirm({ title: t("'{0}' 폴더를 삭제할까요?", f.name), body: t("폴더 안의 그림은 지워지지 않고 스크랩북에 남습니다. 하위 폴더는 한 단계 위로 올라갑니다."), ok: t("폴더 삭제"), danger: true }))) return;
      try { await DS.deleteFolder(id); closeAll(); toast(t("폴더를 삭제했습니다")); } catch (e) { toast(e.message); }
    });
    on("#fs-lock", () => openLockFolder(id));
    const keep = lastId && $("#" + lastId, body);
    if (keep && !sh.inert && !document.activeElement.closest(".sheet:not([inert])")) keep.focus({ preventScroll: true });
  }
  draw();
}

function openLockFolder(id) {
  const f = folderOf(id);
  if (!f) return;
  // A public PC keeps no password: not saved by the browser, not left in the fields.
  const auto = publicPc() ? "off" : "new-password";
  const forget = () => { if (publicPc()) sh.querySelectorAll('input[type="password"]').forEach((i) => (i.value = "")); };
  const sh = openSheet(`<h3>${esc(f.locked ? t("'{0}' 폴더 비밀번호 바꾸기", f.name) : t("'{0}' 폴더에 비밀번호 걸기", f.name))}</h3>
    <p class="gate-body">${t("이 폴더와 하위 폴더의 그림은 이 비밀번호로 만든 별도의 키로 암호화됩니다. 폴더를 열기 전에는 어디에도 보이지 않습니다.")}</p>
    <div class="field"><input type="password" id="lk-pw" placeholder="${t("폴더 비밀번호")}" autocomplete="${auto}"></div>
    <div class="field"><input type="password" id="lk-pw2" placeholder="${t("비밀번호 한 번 더")}" autocomplete="${auto}"></div>
    <div class="notice warn">${ico("alert")}<div>${t("이 비밀번호를 잊으면 폴더 안의 그림을 다시 볼 수 없습니다.")}</div></div>
    <div class="err" id="lk-err"></div>
    <div class="actions"><button class="btn primary" id="lk-ok">${ico("key")}${t("비밀번호 걸기")}</button></div>`, forget);
  sh.id = "lock-folder";
  $("#lk-ok", sh).onclick = async () => {
    const p = $("#lk-pw", sh).value, err = $("#lk-err", sh);
    if (!p) return;
    if (p !== $("#lk-pw2", sh).value) return (err.textContent = t("두 비밀번호가 다릅니다"));
    $("#lk-ok", sh).disabled = true;
    forget();
    err.textContent = t("폴더 잠그는 중…");
    try { await DS.lockFolder(id, p); closeTop(); toast(t("폴더에 비밀번호를 걸었습니다. 안의 그림은 이 폴더의 키로 따로 암호화됩니다")); } catch (e) { err.textContent = e.message; $("#lk-ok", sh).disabled = false; }
  };
}
