// ------------------------------------------------------------------ the public-PC session on screen
// What the session (1a-publicpc.js) shows and holds back: the idle lock, "끝내기" and the screen after it, the count of changes
// not sent yet, and adding pictures only while an archive is connected. Nothing here does anything outside such a session.

/** The idle lock. `now` is its clock: tests move it forward. */
const LOCK = {
  idleMs: 10 * 60 * 1000,
  maxMs: 2 * 60 * 60 * 1000,
  tries: 5,
  now: () => Date.now(),
  timer: 0,
  last: 0, // the last input
  since: 0, // locked since; 0 = not locked
  wrong: 0, // wrong passwords of this lock
  focus: null,
};
const LOCK_INPUT = ["pointerdown", "pointermove", "keydown", "wheel", "touchstart"];
/** What must not reach the library under the lock: shortcuts, copy and paste, drops. */
const LOCK_BLOCKS = ["keydown", "keyup", "keypress", "copy", "cut", "paste", "dragenter", "dragover", "drop"];

/** The library is on screen: the lock's clock runs from now. */
function publicPcUiStart() {
  LOCK.last = LOCK.now();
  clearInterval(LOCK.timer);
  LOCK.timer = setInterval(lockCheck, 1000);
  // In this order: the key press that finds the time up is already blocked.
  for (const type of LOCK_INPUT) addEventListener(type, lockInput, { capture: true, passive: true });
  for (const type of LOCK_BLOCKS) addEventListener(type, lockBlock, true);
}
/** The session's memory is being forgotten. The cover, if it is up, stays until the page goes. */
function publicPcUiStop() {
  clearInterval(LOCK.timer);
  LOCK.timer = 0;
}
document.addEventListener("visibilitychange", () => lockCheck()); // time spent hidden counts
document.addEventListener("play", (e) => { if (LOCK.since) e.target.pause(); }, true);

// ---------------------------------------------------- the lock
/** Lock when 10 minutes passed without input; end when it stayed locked for 2 hours. */
function lockCheck() {
  if (!LOCK.timer || !L.store) return;
  const now = LOCK.now();
  // `since` is when the 10 minutes ran out, not when this was noticed (a PC that slept).
  if (!LOCK.since && now - LOCK.last >= LOCK.idleMs) lockShow(LOCK.last + LOCK.idleMs);
  if (LOCK.since && now - LOCK.since >= LOCK.maxMs) endPublicPc();
}
function lockInput() {
  if (LOCK.since) return;
  lockCheck(); // an input after the time ran out does not undo it
  if (!LOCK.since) LOCK.last = LOCK.now();
}
function lockBlock(e) {
  if (!LOCK.since) return;
  e.stopImmediatePropagation(); // the app's listeners; the browser's own action still happens unless prevented below
  const cover = document.getElementById("pub-lock");
  const onCover = !!cover && e.target instanceof Node && cover.contains(e.target);
  if (e.type === "dragover" || e.type === "drop" || e.key === "Escape" || (!onCover && e.key !== "Tab")) e.preventDefault();
}

/** Is this the library password? The bundle in memory opens with it (only the first key is made, and wiped). */
async function lockPasswordOk(pw) {
  const ring = await ringFromPassword(pw, L.keys.bundle, L.store.lib, [G0], {});
  if (!ring) return false;
  ring.fill(0);
  return true;
}

/**
 * Cover the library. The cover is a sibling of <body>, and <body> is inert and not drawn (style.css `pub-locked`): nothing under
 * it, nor anything opened while it is up, can be seen, focused or selected. Sync goes on.
 */
function lockShow(since) {
  LOCK.since = since;
  LOCK.wrong = 0;
  LOCK.focus = document.activeElement;
  document.documentElement.classList.add("pub-locked");
  document.body.inert = true;
  // A full screen element and a picture-in-picture window would be above the cover.
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  if (document.pictureInPictureElement) document.exitPictureInPicture().catch(() => {});
  for (const m of document.querySelectorAll("video, audio")) m.pause();
  const el = document.createElement("div");
  el.id = "pub-lock";
  el.innerHTML = `<div class="login"><form id="pub-lock-form" role="dialog" aria-modal="true" aria-labelledby="pub-lock-title">
      <div class="mark">${ico("lock")}</div><h2 id="pub-lock-title">${esc(t("화면을 잠갔습니다"))}</h2>
      <p class="lead">${esc(t("10분 동안 입력이 없었습니다. 계속하려면 스크랩북 비밀번호를 넣으세요. 잠긴 채 2시간이 지나면 연결을 끝냅니다."))}</p>
      <input type="password" id="pub-lock-pw" placeholder="${esc(t("스크랩북 비밀번호"))}" aria-label="${esc(t("스크랩북 비밀번호"))}" autocomplete="off">
      <button class="btn primary st" type="submit" id="pub-lock-open">${ico("unlock")}${esc(t("잠금 풀기"))}</button>
      <div class="err" id="pub-lock-err" role="alert"></div>
      <p class="note-line" id="pub-lock-unsent"></p>
      <div class="notice warn" id="pub-lock-ask" role="alert" hidden><div><span></span>
        <div class="actions"><button class="btn sm st" type="button" id="pub-lock-no">${esc(t("취소"))}</button><button class="btn sm danger st" type="button" id="pub-lock-yes">${esc(t("끝내기"))}</button></div></div></div>
      <button class="btn ghost st" type="button" id="pub-lock-end">${ico("logout")}${esc(t("끝내기"))}</button>
    </form></div>`;
  document.documentElement.append(el);
  const form = $("#pub-lock-form", el), input = $("#pub-lock-pw", el), open = $("#pub-lock-open", el), err = $("#pub-lock-err", el);
  const end = $("#pub-lock-end", el), ask = $("#pub-lock-ask", el);
  const gone = () => !L.store || !el.isConnected; // ended or unlocked while something was awaited
  form.onsubmit = async (e) => {
    e.preventDefault();
    if (open.disabled) return;
    const pw = input.value;
    input.value = "";
    if (!pw) return input.focus();
    open.disabled = true;
    err.textContent = t("확인하는 중…");
    let ok = false, failed = "";
    try { ok = await lockPasswordOk(pw); } catch (x) { failed = x.message || String(x); }
    if (gone()) return;
    open.disabled = false;
    if (ok) return lockOff();
    if (failed) { err.textContent = failed; return; }
    if (++LOCK.wrong >= LOCK.tries) return endPublicPc();
    err.textContent = t("비밀번호가 틀렸습니다. {0}번 더 틀리면 연결을 끝냅니다.", LOCK.tries - LOCK.wrong);
    input.focus();
  };
  end.onclick = async () => {
    end.disabled = true;
    const n = await publicPcUnsentSettled();
    if (gone()) return;
    end.disabled = false;
    if (!n) return endPublicPc();
    // Asked on the cover itself: the app's dialogs are under it.
    $("span", ask).textContent = publicPcEndWarning(n);
    ask.hidden = false;
    end.hidden = true;
  };
  $("#pub-lock-no", el).onclick = () => { ask.hidden = true; end.hidden = false; };
  $("#pub-lock-yes", el).onclick = () => endPublicPc();
  publicPcPaint();
  input.focus({ preventScroll: true });
}
function lockOff() {
  const el = document.getElementById("pub-lock");
  if (el) el.remove();
  document.documentElement.classList.remove("pub-locked");
  document.body.inert = false;
  LOCK.since = 0;
  LOCK.last = LOCK.now();
  const f = LOCK.focus;
  LOCK.focus = null;
  if (f && f.isConnected && f.focus) f.focus({ preventScroll: true });
}

// ---------------------------------------------------- changes not sent yet
/** What the connect itself wrote (this device's own record) is not a change of the person's. */
function publicPcConnected() {
  PUB.base = { device: L.store.device, counter: L.store.info().counter };
}
/** The person's writes since the connect; Infinity once the device id changed (they cannot be told apart then). */
const publicPcWrites = () => (PUB.base && PUB.base.device === L.store.device ? L.store.info().counter - PUB.base.counter : Infinity);

/** How many changes no archive has shown it has: DS.localOnly() and the engine's count of own writes (A13). */
function publicPcUnsent() {
  if (!L.store) return 0;
  const lo = DS.localOnly();
  // Without an engine's word, every write since the connect counts.
  const writes = Math.min(SYNC.st ? SYNC.st.local_writes || 0 : Infinity, publicPcWrites());
  return Math.max(lo.pictures + lo.edits + lo.addresses, Number.isFinite(writes) ? writes : 0);
}
/** The count once the engine has had time to see the last write (it counts again a second after one). */
async function publicPcUnsentSettled() {
  if (L.store && publicPcWrites() > 0) await new Promise((r) => setTimeout(r, 1500));
  return publicPcUnsent();
}
const publicPcUnsentText = (n) => (n && syncRecheck() ? t("보관 PC와 다시 확인하는 중") : n ? t("보내지 못한 변경 {0}개", n) : t("모두 보냄"));
/** The header's line under the sync status. */
function publicPcUnsentHtml() {
  if (!publicPc()) return "";
  const n = publicPcUnsent();
  return `<span class="status-line pub-unsent${n ? " warn" : ""}" id="pub-unsent" data-n="${n}" role="status">${esc(publicPcUnsentText(n))}</span>`;
}

// ---------------------------------------------------- adding pictures
const publicArchiveHere = () => ((SYNC.st && SYNC.st.peers) || []).some((p) => p.role === "archive" && p.sync !== "hello");
/** Adding is off: a public-PC session with no archive connected (an original would have nowhere to go), or locked. */
const publicAddOff = () => publicPc() && (!!LOCK.since || !publicArchiveHere());
const publicAddWhy = () => t("보관 기기(Gleanash를 설치한 컴퓨터)가 켜져 있을 때만 이 방식에서 사진을 추가할 수 있습니다");
/** At every way in to adding: true (and the reason is said) when it must not go on. */
function publicAddRefused() {
  if (!publicAddOff()) return false;
  toast(publicAddWhy(), "err", 5000);
  return true;
}

// ---------------------------------------------------- what follows a change of any of it
/** After every sync status (an archive came or went, writes were counted) and every draw of the library. */
function publicPcPaint() {
  if (!publicPc() || !L.store) return;
  const n = publicPcUnsent();
  for (const el of [document.getElementById("pub-unsent"), document.getElementById("pub-lock-unsent")]) {
    if (!el || el.dataset.n === String(n)) continue;
    el.dataset.n = String(n);
    el.textContent = publicPcUnsentText(n);
    el.classList.toggle("warn", n > 0);
  }
  // `aria-disabled`, not `disabled`: a press says why.
  const off = publicAddOff();
  for (const b of document.querySelectorAll("#fab, #empty-up, #d-folderimp")) {
    if (off) b.setAttribute("aria-disabled", "true");
    else b.removeAttribute("aria-disabled");
  }
  const why = document.getElementById("pub-add-why");
  if (why) why.hidden = !off;
}

/** One line at the top of the library until it is closed. */
function publicPcNoteHtml() {
  if (!publicPc() || PUB.noteClosed) return "";
  return `<div class="notice" id="pub-hidden-note">${ico("info")}<div>${esc(t("이 탭이 오래 숨어 있으면 브라우저가 연결을 끝낼 수 있습니다"))}</div><button class="st" type="button" id="pub-hidden-close" aria-label="${esc(t("닫기"))}">${ico("close")}</button></div>`;
}
function bindPublicPcNote() {
  const b = document.getElementById("pub-hidden-close");
  if (b) b.onclick = () => { PUB.noteClosed = true; document.getElementById("pub-hidden-note").remove(); };
}

// ---------------------------------------------------- 끝내기
const publicPcEndWarning = (n) => t("보내지 못한 변경 {0}개가 있습니다. 지금 끝내면 사라지고 되찾을 수 없습니다. 보관 기기를 켜 두고 잠시 기다리면 보낼 수 있습니다.", n);
/** The menu's "끝내기": asks only when something would be lost. */
async function publicPcEndAsk() {
  const n = await publicPcUnsentSettled();
  if (!L.store) return;
  if (n && !(await askConfirm({ title: t("끝내기"), body: publicPcEndWarning(n), ok: t("끝내기"), danger: true }))) return;
  endPublicPc();
}

/** Did a public-PC session just end in this tab (`/?ended`)? The mark is taken off the address. */
function takePublicPcEnded() {
  const ended = new URLSearchParams(location.search).has("ended");
  if (ended) history.replaceState(history.state, "", "/");
  return ended;
}
/** The three things to do after a session, on the first screen. */
function publicPcEndedHtml() {
  const lines = [
    t("이 기기는 스크랩북의 구성원으로 남아 있습니다. 이 브라우저에는 키가 남지 않았지만, 다른 기기의 기기 목록에서 '임시' 기기를 연결 끊기 하면 더 안전합니다."),
    t("다운로드 폴더에 저장한 파일과 클립보드 기록은 직접 지워 주세요."),
    t("브라우저가 비밀번호 저장을 물었다면 '안 함'을 누르세요."),
  ];
  return `<div class="notice join-note" id="pub-ended" role="status">${ico("check")}<div><b>${esc(t("연결을 끝냈습니다"))}</b><ol>${lines.map((x) => `<li>${esc(x)}</li>`).join("")}</ol></div></div>`;
}
