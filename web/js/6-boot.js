// ------------------------------------------------------------------ toast, first screen (create / join), boot
let toastTimer;
/** A short message above the tab bar. `kind`: "ok" (done), "err" (failed), or none. `action` ({label, fn}): a button in the toast. */
function toast(msg, kind = "", ms = 2800, action = null) {
  let t = $("#toast");
  if (!msg) return;
  if (!t) { t = document.createElement("div"); t.id = "toast"; t.className = "toast"; t.setAttribute("role", "status"); document.body.append(t); }
  t.className = "toast" + (kind ? " " + kind : "") + (action ? " act" : "");
  t.innerHTML = `<span class="ti">${ico(kind === "err" ? "alert" : "check")}</span><span></span>`;
  // `ONLY_HERE_MARK` in the text is drawn as the "only on this device" icon; everything else stays plain text.
  const parts = String(msg).split(ONLY_HERE_MARK);
  t.lastChild.textContent = parts[0];
  for (const p of parts.slice(1)) {
    const ic = document.createElement("span");
    ic.innerHTML = onlyHereIcon();
    t.lastChild.append(ic.firstChild, document.createTextNode(p));
  }
  if (action) {
    const b = document.createElement("button");
    b.type = "button"; b.className = "tact"; b.textContent = action.label;
    b.onclick = () => { t.classList.remove("show"); clearTimeout(toastTimer); action.fn(); };
    t.append(b);
  }
  t.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.remove("show"), ms);
}

/** Stops a pairing camera a welcome screen started (its screen is being replaced). */
let welcomeStop = null;

//#dev-create begin
// Test builds only (`node web/build.mjs --dev-create`): the web app starts a library of
// its own. A deploy build has none of this code (build.mjs cuts this block out), so Gleanash Go can only connect.
/** The "new library" form of a test build. */
function createWelcomeHtml() {
  return `<div class="mark">${ico("lock")}</div><h2>${t("새 스크랩북 만들기")}</h2>
      <p class="lead">${t("사진과 정보는 이 비밀번호로 이 기기에서 암호화된 뒤 이 기기에 저장되고, 내 다른 기기와 직접 동기화됩니다")}</p>
      <div class="group"><input id="lib-name" placeholder="${t("스크랩북 이름")}" aria-label="${t("스크랩북 이름")}" autocomplete="off" value="${esc(t("내 스크랩북"))}">
      <input type="password" id="pw" placeholder="${t("새 스크랩북 비밀번호 (8자 이상)")}" aria-label="${t("새 스크랩북 비밀번호 (8자 이상)")}" autocomplete="new-password" required>
      <input type="password" id="pw2" placeholder="${t("비밀번호 한 번 더")}" aria-label="${t("비밀번호 한 번 더")}" autocomplete="new-password" required></div>
      <div class="notice warn">${ico("alert")}<div>${t("이 비밀번호를 잊으면 아무도 스크랩북을 열 수 없습니다. 꼭 따로 적어 두세요.")}</div></div>
      <button class="btn primary st" type="submit" id="lb">${t("스크랩북 만들기")}</button><div class="err" id="err" role="alert"></div>
      <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
}
/** The "new library" form's submit (`err`, `busy`: the screen's error line and button state). */
function bindCreateWelcome(err, busy) {
  $("#lf").onsubmit = async (e) => {
    e.preventDefault();
    const pw = $("#pw").value;
    err("");
    if (pw.length < 8) return err(t("비밀번호는 8자 이상으로 해 주세요"));
    if (pw !== $("#pw2").value) return err(t("두 비밀번호가 다릅니다"));
    busy(true, t("암호 키 만드는 중…"));
    try {
      await DS.create({ name: $("#lib-name").value, password: pw });
      enterLibrary();
    } catch (ex) { err(ex.message); busy(false, t("스크랩북 만들기")); }
  };
  setTimeout(() => $("#pw") && $("#pw").focus(), 50);
}
//#dev-create end

/**
 * The first screen on a device without a library: Gleanash Go only connects to a
 * library made in the Gleanash app (§5.2: its pairing code), and says where to get that app. A test build
 * (`GLEANASH_DEV_CREATE`) also offers "new library", and so does the iPhone app (5k-app.js), where connecting asks what the
 * device keeps. `opts`: { mode: "join" | "create" (the app, a test build), code }
 * (a pairing link opens "join" with its code). `ended`: a public-PC session just ended here (5i-publicpc.js).
 */
function showWelcome(opts = {}) {
  if (welcomeStop) { welcomeStop(); welcomeStop = null; }
  const app = APP();
  const mode = (opts.mode === "create" && !GLEANASH_DEV_CREATE && !app ? "" : opts.mode) || ""; // a deploy build has no "create"
  const camera = mode === "join" && !opts.code && canScanPairCode();
  const codeHint = () => t("스크랩북이 있는 기기에서 '기기 추가'를 누르면 나오는 코드를 넣으세요");
  const scanHint = () => t("스크랩북이 있는 기기에서 '기기 추가'를 누른 뒤 QR 코드를 스캔하세요");
  document.documentElement.classList.remove("in-lib");
  const foot = `${wipeHintHtml()}<span class="lang-wrap"><select id="lang-pick" class="lang-pick" aria-label="Language">${Object.entries(LANGS).map(([c, n]) => `<option value="${c}" ${c === LANG ? "selected" : ""}>🌐 ${n}</option>`).join("")}</select></span>${versionHtml()}`;
  let body;
  if (app && mode !== "join") {
    body = mode === "create" ? appCreateHtml() : appWelcomeHtml();
  } else if (GLEANASH_DEV_CREATE && mode === "create") {
    body = createWelcomeHtml();
  } else if (mode === "join") {
    body = `<div class="mark">${ico("connect")}</div><h2>${app ? t("다른 기기에서 연결하기") : t("스크랩북에 연결하기")}</h2>
      <p class="lead" id="join-hint">${camera ? scanHint() : codeHint()}</p>
      <div class="notice join-note" id="join-relay" hidden>${ico("info")}<div></div></div>
      ${app ? "" : `<div class="notice join-note" id="join-note">${ico("info")}<div>${t("사진 원본은 이 스크랩북의 보관 기기(Gleanash를 설치한 컴퓨터)에 있습니다. 이 기기에는 미리보기와 열어 본 사진만 받아 둡니다. 이 기기에서 추가한 사진은 보관 기기로 넘어갈 때까지 이 기기에 둡니다.")}</div></div>`}
      ${camera ? `<button class="btn primary st" type="button" id="join-scan">${ico("qr")}${t("QR 코드 스캔")}</button>
      <video id="join-camera" class="join-camera" autoplay muted playsinline aria-hidden="true" hidden></video>` : ""}
      <input id="code" class="code-in" placeholder="XXXX-XXXX-XXXX" aria-label="${t("연결 코드")}" autocomplete="off" autocapitalize="characters" spellcheck="false" value="${esc(opts.code || "")}" ${camera ? "hidden" : "required"}>
      <input type="password" id="pw" placeholder="${t("스크랩북 비밀번호")}" aria-label="${t("스크랩북 비밀번호")}" autocomplete="current-password" hidden>
      ${app ? `<div id="join-role" role="radiogroup" aria-label="${t("이 기기에 둘 원본")}" hidden>${appRoleChoiceHtml("join-role", "cache")}</div>`
    : `<label class="dlg-toggle join-public"><input type="checkbox" id="public-pc" aria-describedby="public-pc-note"><span>${t("공용 PC · 이 기기를 기억하지 않음")}<small id="public-pc-note">${t("탭을 닫거나 새로 고치면 연결이 끝나고, 이 브라우저에 스크랩북이 남지 않습니다. 다시 쓰려면 다른 기기의 '기기 추가'가 필요합니다.")}</small></span></label>`}
      <button class="btn primary st" type="submit" id="lb"${camera ? " hidden" : ""}>${t("연결")}</button>
      ${camera ? `<button class="btn st" type="button" id="join-mode">${t("코드 직접 입력")}</button>` : ""}
      <div class="err" id="err" role="alert"></div>
      <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
  } else {
    body = `${opts.ended ? publicPcEndedHtml() : ""}<h2>Gleanash Go</h2>
      <p class="lead">${t("내 Gleanash 스크랩북을 휴대폰과 브라우저에서")}</p>
      <div class="stack" style="margin-top:12px"><button class="btn primary st" type="button" id="w-join">${ico("connect")}${t("스크랩북에 연결하기")}</button>
      ${GLEANASH_DEV_CREATE ? `<button class="btn st" type="button" id="w-create">${ico("plus")}${t("새 스크랩북 만들기")}</button>` : ""}
      ${DS.caps.demo ? `<button class="btn ghost st" type="button" id="w-demo">${ico("image")}${t("데모 스크랩북 둘러보기")}</button>` : ""}</div>
      ${webkitConnectNoteHtml()}
      <div class="welcome-more" id="no-library"><h3>${t("아직 스크랩북이 없나요?")}</h3>
        <p>${t("스크랩북은 컴퓨터의 Gleanash 앱에서 만듭니다. 사진 원본은 모두 그 컴퓨터에 보관되고, Gleanash Go는 미리보기와 열어 본 사진만 받아 옵니다.")}</p>
        ${windowsGetHtml()}</div>`;
  }
  const elsewhere = `<div class="notice warn join-note" id="public-elsewhere" role="status" hidden>${ico("info")}<div>${esc(publicPcElsewhereText())}</div></div>`;
  document.getElementById("app").innerHTML = `<div class="login"><form id="lf" data-mode="${mode || "choose"}">${elsewhere}${body}${foot}</form></div>`;
  paintPublicElsewhere();
  $("#lang-pick").onchange = (e) => chooseLang(e.target.value);
  const back = $("#w-back");
  if (back) back.onclick = leaveWelcome;
  if (!mode) {
    const create = $("#w-create"); // (the app, a test build)
    if (create) create.onclick = () => showWelcome({ mode: "create" });
    $("#w-join").onclick = () => showWelcome({ mode: "join" });
    const demo = $("#w-demo");
    if (demo) demo.onclick = async () => { // the demo scrapbook: the same as `/?demo`
      demo.disabled = true;
      try { await DS.openDemo(); } catch (ex) { demo.disabled = false; toast(ex.message, "err"); return; }
      enterLibrary();
    };
    return;
  }
  // A back step of its own: back (the button or the phone's) returns to the choice.
  if (!DESK()) {
    welcomeDepth++;
    pushEntry({ kind: "welcome", close: () => { welcomeDepth--; showWelcome(); } });
  }
  const error = $("#err");
  const err = (m = "") => { if (error.textContent !== m) error.textContent = m; };
  // Enter that only commits a Hangul syllable (library name) must not submit.
  let ime = false;
  $("#lf").addEventListener("compositionstart", () => (ime = true));
  $("#lf").addEventListener("compositionend", () => (ime = false));
  $("#lf").addEventListener("submit", (e) => { if (ime) { e.preventDefault(); e.stopImmediatePropagation(); } }, true);
  const busy = (on, label) => { $("#lb").disabled = on; $("#lb").textContent = label; };
  if (app && mode === "create") return bindAppCreate(err, busy);
  if (GLEANASH_DEV_CREATE && mode === "create") return bindCreateWelcome(err, busy);
  // join: code → find the device showing it (this device's public keys go first, §13.7) → bundle
  // with the certificate → password → keys and store
  const form = $("#lf"), input = $("#code"), pwInput = $("#pw"), submit = $("#lb"), hint = $("#join-hint");
  const scan = $("#join-scan"), video = $("#join-camera"), changeMode = $("#join-mode");
  // Public PC (not in the app): the browser is asked not to keep the password.
  const publicBox = $("#public-pc");
  // The note on top says where added pictures go, which differs there.
  const note = publicBox && $("#join-note").lastElementChild, noteKept = note && note.textContent;
  if (publicBox) publicBox.onchange = () => {
    pwInput.autocomplete = publicBox.checked ? "off" : "current-password";
    note.textContent = publicBox.checked ? t("사진 원본은 이 스크랩북의 보관 기기(Gleanash를 설치한 컴퓨터)에 있습니다. 이 브라우저는 미리보기와 열어 본 사진만 메모리에 받아 둡니다. 사진 추가는 보관 기기가 켜져 있을 때만 할 수 있습니다.") : noteKept;
  };
  let stopCamera;
  // The library's relay, from the link or the scanned QR: used only for the code it came with.
  let via = opts.relay ? { code: HNet.normalizeCode(opts.code || ""), relay: opts.relay, tag: opts.tag } : null;
  if (camera) {
    welcomeStop = () => { if (stopCamera) { stopCamera(); stopCamera = null; } };
    const showEntry = (manual) => {
      stopCamera?.();
      stopCamera = null;
      video.hidden = true;
      scan.hidden = manual;
      input.hidden = submit.hidden = !manual;
      input.required = manual;
      hint.textContent = manual ? codeHint() : scanHint();
      changeMode.textContent = t(manual ? "QR 코드 스캔" : "코드 직접 입력");
      err("");
    };
    const startCamera = () => {
      err("");
      scan.hidden = true;
      video.hidden = false;
      changeMode.focus();
      stopCamera = scanPairCode(video, {
        onCode: (code, pair) => {
          via = pair && pair.relay ? { code, relay: pair.relay, tag: pair.tag } : null;
          showEntry(true);
          input.value = HNet.formatCode(code);
          form.requestSubmit();
        },
        onInvalid: () => err(t("기기 추가 화면의 QR 코드를 스캔하세요")),
        onError: () => {
          showEntry(true);
          err(t("카메라를 사용할 수 없습니다. 카메라 권한을 확인하거나 연결 코드를 입력하세요."));
        },
        onPause: () => showEntry(false),
      });
    };
    scan.onclick = startCamera;
    changeMode.onclick = () => {
      const manual = input.hidden;
      showEntry(manual);
      if (manual) input.focus();
      else startCamera();
    };
  }
  let found = false;
  form.onsubmit = async (e) => {
    e.preventDefault();
    if (submit.hidden || submit.disabled) return;
    err("");
    if (!found) {
      const code = HNet.normalizeCode(input.value);
      if (!code) return err(t("연결 코드는 12자입니다 (예: K7QM-2XPA-9RTD)"));
      back.disabled = input.disabled = true;
      if (changeMode) changeMode.disabled = true;
      busy(true, t("코드를 보여 주는 기기를 찾는 중…"));
      try { await DS.joinFind(code, via && via.code === code ? via : null); } catch (ex) {
        back.disabled = input.disabled = false;
        if (changeMode) changeMode.disabled = false;
        busy(false, t("연결"));
        return err(/릴레이 주소/.test(ex.message) ? ex.message : pairErrorText(ex));
      }
      found = true;
      if (changeMode) changeMode.hidden = true;
      back.disabled = false;
      hint.textContent = t("스크랩북을 받았습니다. 스크랩북 비밀번호를 넣어 주세요");
      // A library on a relay other than the build's: say which, before the password.
      const host = DS.joinRelayHost();
      if (host) { $("#join-relay").hidden = false; $("#join-relay").lastElementChild.textContent = t("이 스크랩북은 개인 릴레이 {0}을(를) 씁니다", host); }
      pwInput.hidden = false;
      if (app) $("#join-role").hidden = false;
      pwInput.focus();
      busy(false, t("연결"));
      return;
    }
    const pw = pwInput.value;
    if (!pw) return;
    const temporary = !!publicBox && publicBox.checked;
    const lock = (on) => { back.disabled = on; for (const i of form.querySelectorAll("#public-pc, #join-role input")) i.disabled = on; };
    // A password manager finds nothing to save: the field is emptied and gone before anything else happens.
    if (temporary) { pwInput.value = ""; pwInput.remove(); }
    // Not connected after all: the (empty) field comes back for another try.
    const retry = (text) => {
      if (temporary) { publicBox.closest("label").before(pwInput); pwInput.focus(); }
      busy(false, t("연결"));
      err(text);
    };
    lock(true);
    busy(true, t("암호 키 만드는 중…"));
    try {
      if (!(await DS.joinFinish(pw, app ? { role: appRolePicked(form) } : { temporary }))) return retry(t("비밀번호가 틀렸습니다"));
      enterLibrary();
    } catch (ex) { retry(ex.message); }
    finally { lock(false); paintPublicElsewhere(); }
  };
  if (!camera) setTimeout(() => (opts.code ? submit : input).focus(), 50);
}

/**
 * The first screen while another tab is a public-PC session: says so, and this tab cannot start a second one.
 * A normal connect stays possible.
 */
async function paintPublicElsewhere() {
  const elsewhere = await publicPcElsewhere();
  const notice = $("#public-elsewhere"), box = $("#public-pc");
  if (!notice) return;
  notice.hidden = !elsewhere;
  // A ticked box is never unticked from here (the connect would then write to disk): a connect with it is refused instead.
  if (box) box.disabled = elsewhere && !box.checked;
}
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") paintPublicElsewhere(); });

/** The first screen's back button (and the phone's back): the camera stops, the choice returns. */
function leaveWelcome() {
  if (welcomeStop) { welcomeStop(); welcomeStop = null; }
  if (!DESK() && welcomeDepth) closeTop(); else showWelcome();
}

/** Show the library (after opening, creating or joining it). */
function enterLibrary() {
  // A relay link opened in this browser (`#r=…&m=…`): taken once the library is open.
  const hash = location.hash;
  if (hash || location.search) history.replaceState(null, "", "/");
  if (!DESK() && !L.demo && /[#&]r=/.test(hash)) relayAcceptHash(hash).catch((e) => console.warn("relay link", e));
  if (!DS.isDemo()) askPersistentStorage(); // (the demo keeps nothing)
  webkitNoticeOnEnter(); // 5c-install.js: how an Apple device keeps the scrapbook, once
  if (publicPc()) publicPcUiStart();
  renderShell();
  refresh();
  if (typeof pdfPosSweepSoon === "function") pdfPosSweepSoon(); // reading positions of gone or now locked PDFs
  if (!DESK()) collapseWelcome(); // the first screen's back steps are behind the library now
  if (DS.isDemo()) demoUiStart(); // 5j-demoui.js: the start dialog, at every start of the demo
  if (APP()) return appEntered(); // 5k-app.js
  if (!L.demo && typeof lnaOnLibrary === "function") lnaOnLibrary().catch(() => {}); // direct connection card (5h-lanhelp.js)
  handleIncoming();
}

function showFatal(e) {
  console.error(e);
  // The desktop window has no frame of its own: the page's caption buttons and drag strip come with this screen too (7-desktop.js).
  const desk = DESK();
  document.getElementById("app").innerHTML = `${desk ? `<div class="d-startbar" id="d-startbar"></div>${captionHtml()}` : ""}<div class="login"><div class="gate-in"><div class="mark">${ico("alert")}</div>
    <p id="fatal">${esc(t("스크랩북을 열 수 없습니다: {0}", e && e.message ? e.message : String(e)))}</p>
    <button class="btn st" id="retry">${t("다시 시도")}</button>${versionHtml()}</div></div>`;
  if (desk) { document.documentElement.classList.remove("in-lib"); bindCaption(); dragRegion($("#d-startbar")); }
  $("#retry").onclick = () => location.reload();
}

/** A browser without Web Locks: the library is open in another tab, and only one tab may use it (1a-store.js). */
function showOtherTab() {
  document.getElementById("app").innerHTML = `<div class="login"><div class="gate-in"><div class="mark">${ico("image")}</div>
    <p id="othertab">${esc(t("이 스크랩북은 다른 탭에서 이미 열려 있습니다. 이 브라우저에서는 한 탭에서만 쓸 수 있습니다. 그 탭을 쓰거나, 닫은 뒤 다시 시도하세요."))}</p>
    <button class="btn st" id="retry">${t("다시 시도")}</button>${versionHtml()}</div></div>`;
  $("#retry").onclick = () => location.reload();
}

async function start() {
  DS.on(onSourceEvent);
  if (NATIVE()) document.title = "Gleanash"; // index.html says "Gleanash Go" (the web app)
  if (DESK()) return deskStart(); // the desktop's start screen and window (7-desktop.js)
  if (APP()) return appStart(); // the iPhone app's (5k-app.js)
  await rebaseHistory(); // a reload may open on one of our back steps: reach the base first
  // `/?demo`: the demo scrapbook, before any stored library is looked at; a connected one stays as it is.
  // The query goes, so a reload is the first screen (or the connected library), as for a public-PC session.
  if (new URLSearchParams(location.search).has("demo")) {
    try { await DS.openDemo(); } catch (e) { return showFatal(e); }
    history.replaceState(null, "", "/");
    return enterLibrary();
  }
  const ended = takePublicPcEnded();
  // Safari tab: ask to add the app to the Home Screen first (unless already chosen this session, or already in use here).
  let has = false;
  // A store that exists but cannot be opened right now (e.g. "Internal error opening backing store"
  // while a browser process that was killed still holds its files) is not "no library here": try
  // again a few times, then say so (with "try again") rather than offer to create or join one.
  for (let i = 0; ; i++) {
    try { has = await DS.exists(); break; } catch (e) {
      if (typeof indexedDB === "undefined") break; // no IndexedDB at all: shown below
      if (i >= 4) return showFatal(e);
      await new Promise((r) => setTimeout(r, 500 << i));
    }
  }
  if (needsInstallGate() && !has) return showInstallGate();
  showTempBanner();
  if (!has) {
    const code = pairCodeFromUrl();
    if (code && beginPairing(code)) return;
    return showWelcome({ ended });
  }
  try {
    if (!(await DS.open())) return showWelcome();
  } catch (e) { return e && e.code === "OtherTab" ? showOtherTab() : showFatal(e); }
  enterLibrary();
}

if (!NATIVE()) registerServiceWorker(); // no service worker in a native shell (it serves its pages itself)
start();
