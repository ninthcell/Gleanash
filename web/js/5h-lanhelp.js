// ------------------------------------------------------------------ direct connection and local-network permission (Android)
// Chrome on Android asks for the app's local-network permission (an Android
// app permission, not a site setting; Chromium issue 579403238). A PWA cannot
// open Android settings, so the library's first screen says where to allow it,
// once per phone, and relay sync stays usable meanwhile. The site permission
// is read again whenever the app becomes visible; a direct path is tried then,
// and the card closes only once a WebRTC data channel actually opened
// (net.js emits "path" direct from dc.onopen).
//
// Kept per phone in localStorage (not per library): the notice does not repeat
// on another device or library. States: "granted" | "prompt" | "denied" |
// "unknown" (the browser cannot tell, e.g. no Permissions API for it).
const LNA = { perm: "unknown", card: "", sub: "", await: false, direct: false };
const LNA_DENIED_CLOSED = "lnaDeniedClosed";
const lnaSaved = (k) => localStore.get(k) === "1";
const lnaSave = (k, on) => {
  if (on) localStore.set(k, "1");
  else { try { localStorage.removeItem(k); } catch (_) { /* private mode */ } }
};
/** Android Chrome (or another Chromium on Android): where the app permission and its wording apply. */
const lnaAndroid = () => /Android/i.test(navigator.userAgent) && ENV.chromium;
/** A connected desktop peer, if any. */
const lnaDesktopPeer = () => ((SYNC.st && SYNC.st.peers) || []).find((p) => p.kind === "desktop" && p.sync !== "hello") || null;

const lnaWatched = new WeakSet();
function lnaWatch(status) {
  if (!status || typeof status.addEventListener !== "function" || lnaWatched.has(status)) return;
  lnaWatched.add(status);
  status.addEventListener("change", () => { lnaReadPermission().then(lnaRefreshCard, () => {}); });
}
/** One permission state, "" when the browser does not know the name. */
async function lnaPermissionOf(name) {
  try {
    const status = await navigator.permissions.query({ name });
    lnaWatch(status);
    return status.state;
  } catch (_) { return ""; }
}
/**
 * Read the local-network state: "denied" wins, then "granted", then "prompt";
 * "unknown" when no name is known. Chrome 145 split the old combined
 * `local-network-access` into `local-network` and `loopback-network`; 142–144
 * only know the old name, and querying it on older Chrome crashes the
 * renderer, so the version is checked first (Chrome's Local Network Access
 * guidance). A site that is no longer denied forgets an earlier "closed", so a
 * new block shows its notice again.
 */
async function lnaReadPermission() {
  if (!lnaAndroid() || !navigator.permissions || !navigator.permissions.query) { LNA.perm = "unknown"; return LNA.perm; }
  const states = await Promise.all([lnaPermissionOf("local-network"), lnaPermissionOf("loopback-network")]);
  if (!states.some(Boolean)) {
    const m = /Chrom(?:e|ium)\/(\d+)/.exec(navigator.userAgent);
    if (m && +m[1] >= 142 && +m[1] < 145) states.push(await lnaPermissionOf("local-network-access"));
  }
  LNA.perm = states.includes("denied") ? "denied" : states.includes("granted") ? "granted" : states.includes("prompt") ? "prompt" : "unknown";
  if (LNA.perm !== "denied") lnaSave(LNA_DENIED_CLOSED, false);
  return LNA.perm;
}

/** The text under a waiting card: no PC online, or one is connected and the channel is being checked. */
function lnaWaitingText() {
  return lnaDesktopPeer() ? t("PC와 직접 연결을 확인하는 중입니다") : t("PC가 온라인이 되면 직접 연결을 확인합니다");
}
/** Which card (if any) the library's first screen shows. */
function lnaCardNow() {
  if (!lnaAndroid() || LNA.direct) return "";
  if (LNA.perm === "denied") return lnaSaved(LNA_DENIED_CLOSED) ? "" : "denied";
  if (LNA.await) return "waiting";
  return lnaSaved("lnaHintClosed") ? "" : "android";
}
function lnaRender() {
  if (!DS || !DS.ready() || !$("#content")) return;
  refresh();
}
function lnaRefreshCard() {
  const next = lnaCardNow(), sub = next === "waiting" ? lnaWaitingText() : "";
  if (next === LNA.card && sub === LNA.sub) return;
  LNA.card = next;
  LNA.sub = sub;
  lnaRender();
}

/** The library just opened: read the state once (or a known direct success this phone had). */
async function lnaOnLibrary() {
  if (DESK()) return;
  LNA.direct = lnaSaved("lnaDirectOk");
  LNA.await = false;
  LNA.card = "";
  LNA.sub = "";
  await lnaReadPermission();
  lnaRefreshCard();
}
/** Coming back from settings: read the site permission again and try the direct path now. */
async function lnaOnVisible() {
  if (DESK() || !lnaAndroid()) return;
  const was = LNA.card;
  await lnaReadPermission();
  if (!LNA.direct && (was || LNA.await)) {
    LNA.await = true;
    lnaTryDirect();
  }
  lnaRefreshCard();
}
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") lnaOnVisible(); });
addEventListener("pageshow", (e) => { if (e.persisted) lnaOnVisible(); });

/**
 * Try a direct path now; the leader tab owns the connection. `force`: another
 * tab asked for it. The transport's backoff is reset here; a fresh session also
 * makes the other side start over (net.js forgets a peer that left the relay
 * and makes a new one when it returns), so the attempt is now, not minutes later.
 */
function lnaTryDirect(force) {
  if (SYNC.direct === false) return;
  if (!SYNC.net) { if (SYNC.remote) syncPost({ t: "direct_now" }); return; }
  try { SYNC.net.setDirect(true); } catch (_) { /* closed */ }
  if (SYNC.engine && (force || LNA.await) && syncAnyPeer() && !syncDirectPeer()) syncConnect(L.store.device);
}
/** A direct data channel opened on this phone: remember it and close the card. */
function lnaDirectOpened() {
  if (!lnaAndroid()) return;
  LNA.direct = true;
  LNA.await = false;
  lnaSave("lnaDirectOk", true);
  if (LNA.card) { LNA.card = ""; LNA.sub = ""; lnaRender(); }
}
/** Called on every sync status: a direct path that opened, or a waiting card's text. */
function lnaOnStatus() {
  if (DESK() || !lnaAndroid()) return;
  const peers = (SYNC.st && SYNC.st.peers) || [];
  if (peers.some((p) => p.path === "direct" && p.sync !== "hello")) lnaDirectOpened();
  else if (LNA.card === "waiting") lnaRefreshCard();
}

// ---------------------------------------------------- the card on the library's first screen
function lnaCardHtml() {
  if (!LNA.card) return "";
  const close = `<button class="btn sm st" id="lna-close">${t("닫기")}</button>`;
  if (LNA.card === "denied") {
    return `<div class="notice danger lna-card" id="lna-card" data-kind="denied" role="status">${ico("alert")}<div>
      <b>${t("이 사이트의 로컬 네트워크 접근이 차단되어 있어요")}</b><br>
      ${esc(t("같은 네트워크 상의 PC와 직접 연결하려면 브라우저의 사이트 권한을 변경해 주세요."))}
      <div class="actions"><button class="btn sm st" id="lna-how">${t("사이트 권한 확인 방법")}</button>${close}</div></div></div>`;
  }
  if (LNA.card === "waiting") {
    return `<div class="notice lna-card" id="lna-card" data-kind="waiting" role="status">${ico("info")}<div>
      <b>${t("직접 연결")}</b><br>${esc(lnaWaitingText())}
      <div class="actions"><button class="btn sm st" id="lna-how">${t("확인 방법")}</button>${close}</div></div></div>`;
  }
  return `<div class="notice warn lna-card" id="lna-card" data-kind="android" role="status">${ico("alert")}<div>
    <b>${t("같은 네트워크 상의 PC와 직접 연결하려면")}</b><br>
    ${t("Android 설정 → 애플리케이션 → Chrome → 권한에서 {0}가 허용되어 있는지 확인해 주세요.", "<b>" + esc(t("주변 기기")) + "</b>")}
    <div class="actions"><button class="btn sm st" id="lna-how">${t("확인 방법")}</button>${close}</div></div></div>`;
}
function bindLanCard(c) {
  if (!LNA.card) return;
  const how = $("#lna-how", c), close = $("#lna-close", c);
  if (how) how.onclick = () => openLanHelp(LNA.card === "denied" ? "site" : LNA.card === "waiting" ? "both" : "app");
  if (close) close.onclick = lnaClose;
}
/** 닫기: remembered on this phone (the notice never returns; a new site block shows again). */
function lnaClose() {
  // Closing any of the notices is "previously closed" for the first screen (the Android
  // app-permission card does not show after it); a block observed again still does.
  lnaSave("lnaHintClosed", true);
  if (LNA.card === "denied") lnaSave(LNA_DENIED_CLOSED, true);
  LNA.await = false;
  LNA.card = "";
  LNA.sub = "";
  lnaRender();
}

// ---------------------------------------------------- the steps (device list ▸ 직접 연결 도움말)
function lnaSteps(kind) {
  const steps = kind === "site"
    ? [t("Chrome에서 이 사이트를 연 상태로 주소창 왼쪽의 자물쇠(또는 ⓘ)를 누릅니다."),
      t("권한(또는 사이트 설정)에서 로컬 네트워크를 허용으로 바꿉니다."),
      t("사이트 설정에 항목이 없으면 Chrome 설정 → 사이트 설정 → 모든 사이트에서 이 사이트를 찾습니다."),
      t("Gleanash Go로 돌아옵니다. PC가 온라인이면 직접 연결을 확인합니다.")]
    : [t("Android 설정을 엽니다."),
      t("앱(또는 애플리케이션) → Chrome을 누릅니다."),
      t("권한 → 주변 기기를 허용합니다."),
      t("Gleanash Go로 돌아옵니다. PC가 온라인이면 직접 연결을 확인합니다.")];
  return `<ol class="lan-help">${steps.map((s) => `<li>${esc(s)}</li>`).join("")}</ol>`;
}
/** The steps in a sheet: `kind` "app" (Android app permission), "site", or "both". */
function openLanHelp(kind = "both") {
  const app = `<h4>${t("Android 앱 권한")}</h4>${lnaSteps("app")}`;
  const site = `<h4>${t("사이트 권한")}</h4>${lnaSteps("site")}`;
  const sh = openSheet(`<h3>${t("같은 네트워크 상의 PC와 직접 연결하기")}</h3>
    ${kind === "app" ? app : kind === "site" ? site : app + site}
    <p class="note-line">${esc(t("기기에 따라 '근처 기기'로 보일 수 있습니다."))}</p>
    <div class="actions"><button class="btn primary st" id="lna-help-close">${t("닫기")}</button></div>`, null, { label: t("직접 연결 도움말") });
  sh.id = "lan-help";
  $("#lna-help-close", sh).onclick = () => closeTop();
}
