// ------------------------------------------------------------------ sync on screen: the status line, the sync sheet, originals in the viewer
// State comes from the data source (DS.sync(): the engine's status in this
// page or the leader tab's, or the desktop's `sync` events).

const fmtMB = (n) => (n >= 1024 * 1024 ? (n / 1024 / 1024).toFixed(1) + " MB" : Math.max(1, Math.round(n / 1024)) + " KB");

/** Overall state: off (no relay / offline), idle (no device connected), busy, ok, err. */
function syncOverall() { const s = DS.sync(); return { s: s.s, text: s.text }; }

function renderSyncIndicator() {
  const o = syncOverall();
  for (const b of document.querySelectorAll("#b-sync, #d-sync")) {
    b.dataset.state = o.s;
    b.title = o.text;
    b.setAttribute("aria-label", t("동기화") + ": " + o.text);
  }
  const d = document.getElementById("d-sync-cnt");
  if (d) d.textContent = o.text;
  if (typeof onSyncShown === "function") onSyncShown(o); // the status line and the 기기 tab (5f-tabs.js)
}
const syncIndicatorHtml = () => `<button class="status-line sync-ind st" id="b-sync" data-state="off" aria-label="${t("동기화")}"><span class="dot"></span><span class="txt" id="sync-text"></span></button>`;

const peerName = (p) => DS.peerName(p);
const syncLabel = (s) => ({ hello: t("연결하는 중"), syncing: t("동기화 중"), in_sync: t("동기화됨"), behind: t("뒤처짐 · 받는 중"), diverged: t("어긋남") })[s] || s;
/** A transfer line (device list, sync sheet). */
const transferHtml = (x) => {
  const pct = x.total ? Math.floor((100 * x.done) / x.total) : 0, it = entryOf(x.id);
  return `<div class="sync-tr" data-id="${esc(x.id)}" data-kind="${x.kind}"><span>${x.out ? "↑" : "↓"} ${x.kind === "original" ? t("원본") : t("미리보기")} · ${esc(it ? it.name : x.name || x.id)}</span><span>${fmtMB(x.done)} / ${fmtMB(x.total)}</span><i style="width:${pct}%"></i></div>`;
};

function syncSheetHtml() {
  const st = DS.sync(), me = DS.me();
  let h = `<h3>${t("동기화")}</h3><p class="sync-state" id="sync-state" data-state="${st.s}"><span class="dot"></span>${esc(st.text)}</p>${relayHelpHtml(st)}`;
  if (st.remote) h += `<p class="gate-body">${t("이 탭은 다른 탭의 연결을 같이 씁니다")}</p>`;
  h += `<div class="list" id="sync-peers">` + st.peers.map((p) => {
    const tr = (p.transfers || []).map(transferHtml).join("");
    const div = p.sync === "diverged";
    return `<div class="nav dev-row sync-peer" data-peer="${esc(p.peer || p.device)}" data-sync="${p.sync}" data-path="${p.path}">${ico(p.kind === "desktop" ? "desktop" : "phone")}<span class="lbl">${esc(peerName(p))}<br><small style="color:var(--dim)">${deviceKindLabel(p.kind)}${p.role ? " · " + deviceStateLabel(p.role) : ""} · ${p.path === "direct" ? t("직접 연결") : t("릴레이 경유")} · <b class="sync-label">${esc(syncLabel(p.sync))}</b></small>${tr}</span>${div ? `<button class="btn" data-again>${t("다시 비교")}</button>` : ""}</div>`;
  }).join("") + `</div>`;
  if (st.wanted) h += `<p class="gate-body" id="sync-wanted">${t("받을 파일 {0}개 (그중 {1}개는 지금 연결된 기기에 없음)", st.wanted, st.parked || 0)}</p>`;
  h += `<div class="field"><label>${t("이 기기")} · ${esc(me.name)}</label><p class="note-line" id="sync-this-note">${thisDeviceNote(me.role)}</p></div>`;
  if (st.error) h += `<p class="err" id="sync-err">${esc(t("마지막 오류: {0}", st.error))}</p>`;
  h += `<div class="actions"><button class="btn" id="sync-again">${ico("refresh")}${t("다시 비교")}</button></div>`;
  return h;
}
let syncSheet = null;
function openSyncSheet() {
  const sh = openSheet(`<div id="sync-body"></div>`, () => { syncSheet = null; });
  sh.id = "sync-sheet";
  syncSheet = sh;
  renderSyncSheet();
}
function renderSyncSheet() {
  if (!syncSheet || !syncSheet.isConnected) return;
  const body = $("#sync-body", syncSheet);
  body.innerHTML = syncSheetHtml();
  const again = () => { DS.compareAgain(); toast(t("모든 기록을 다시 비교합니다")); };
  $("#sync-again", body).onclick = again;
  body.querySelectorAll("[data-again]").forEach((b) => (b.onclick = again));
  bindRelayHelp(body);
}
// ------------------------------------------------------------------ a relay that does not help: the notice and [QR scan]
/**
 * The notice at the top of the device list and the sync sheet, from `DS.sync().help` (1d-syncapp.js `syncRelayHelp`): the relay in
 * use has said nothing for 30 s while the device is online ("down"), or it answers and no device was met for 7 days ("alone").
 * [QR scan] only where a camera can be used (phones, tablets); a browser without one gets the link route (`#r=…&m=…`, 6-boot.js).
 */
function relayHelpHtml(st) {
  const help = st && st.help;
  if (!help) return "";
  const cap = help.kind === "full" || help.kind === "daily" || help.kind === "rest";
  const text = cap
    ? help.text
    : help.kind === "alone"
    ? t("다른 기기를 {0}일 동안 찾지 못했습니다. PC에서 릴레이를 바꿨다면 PC의 '기기 추가'나 동기화 설정에 있는 QR을 스캔하세요", help.days)
    : t("릴레이({0})에 연결할 수 없습니다. 인터넷 연결을 확인하세요. 연결돼 있는데도 계속되면, PC에서 릴레이를 바꿨거나 공식 릴레이가 멈췄을 수 있습니다. PC의 동기화 설정에 있는 QR을 스캔하세요", help.host);
  return `<div class="notice warn" id="relay-help" data-kind="${help.kind}" role="status">${ico("alert")}<div><p style="margin:0">${esc(text)}</p>${!cap && canScanPairCode() ? `<div class="actions"><button class="btn st" id="relay-scan">${ico("qr")}${t("QR 스캔")}</button></div>` : ""}</div></div><div style="height:10px"></div>`;
}
function bindRelayHelp(c) {
  const b = $("#relay-scan", c);
  if (b) b.onclick = openRelayScan;
}
/** The camera over the library's relay QR: a match moves this page to that relay; another library's QR, or a wrong `m`, is refused with a line here. */
function openRelayScan() {
  let stop = null;
  const sh = openSheet(`<h3>${t("QR 스캔")}</h3>
    <p class="gate-body" id="relay-scan-hint">${t("PC의 동기화 설정에 있는 QR 코드를 스캔하세요")}</p>
    <video id="relay-camera" class="join-camera" autoplay muted playsinline aria-hidden="true"></video>
    <div class="err" id="relay-scan-err" role="alert"></div>
    <div class="actions"><button class="btn st" id="relay-rescan" hidden>${ico("qr")}${t("QR 스캔")}</button></div>`, () => { if (stop) stop(); stop = null; }, { label: t("QR 스캔") });
  sh.id = "relay-scan-sheet";
  const err = (m = "") => { $("#relay-scan-err", sh).textContent = m; };
  const again = $("#relay-rescan", sh);
  const run = () => {
    err("");
    again.hidden = true;
    stop = scanPairCode($("#relay-camera", sh), {
      read: relayHitFromText,
      onCode: async (_, hit) => {
        let r = "none";
        try { r = await relayAcceptQr(hit); } catch (e) { console.warn("relay qr", e); }
        if (r === "ok" || r === "same") { stop = null; closeTop(); return; }
        err(r === "unusable" ? t("Gleanash Go는 ws:// 릴레이에 연결할 수 없습니다. wss:// 주소를 쓰세요") : t("이 스크랩북의 QR 코드가 아닙니다"));
        again.hidden = false;
      },
      onInvalid: () => err(t("PC의 동기화 설정에 있는 QR 코드를 스캔하세요")),
      onError: () => { err(t("카메라를 사용할 수 없습니다. 카메라 권한을 확인하세요")); again.hidden = false; },
      onPause: () => { again.hidden = false; },
    });
  };
  again.onclick = run;
  run();
}

// ---------------------------------------------------- originals in the viewer
/** "No room for the original", and how much more is needed when it is known (`info.need`, bytes). */
const noSpaceText = (info = {}) => t("이 기기에 저장 공간이 모자라 원본을 열 수 없습니다") + (info.need > 0 ? " " + t("{0}가 더 필요합니다", fmtSize(info.need)) : "");

/**
 * The original is not on this device: get it from a peer, with its state in
 * the slide ("getting… n%", "waiting for a direct connection", "the original
 * is on X · offline"). A large original has no button: the engine only lets it
 * come over a direct path, and it arrives by itself once one is up.
 * Resolves to {url, done}, or null when left.
 * `early` (a video): {onProgress(info), playing()}. `onProgress` gets every "fetching" state
 * ({done, total} on the web, {partial} on the desktop) so the viewer can start playing the front
 * received; while `playing()` is true the finished original is not opened (the video goes on
 * with the same URL) and this resolves to null.
 */
function viewerFetchOriginal(slide, it, alive, early) {
  let box = slide.querySelector(".vstate");
  if (!box) { box = document.createElement("div"); box.className = "vstate"; slide.appendChild(box); }
  const show = (s, info = {}) => {
    if (!box.isConnected) return;
    box.dataset.state = s;
    if (s === "fetching") box.innerHTML = viewerFetchHtml(it, info); // 5f-tabs.js
    else if (s === "direct") {
      box.textContent = t("원본이 커서({0}) 직접 연결을 기다리는 중입니다", fmtMB(info.size || it.size || 0)) + " " + t("직접 연결되면 자동으로 받습니다");
    } else if (s === "offline") box.textContent = info.text || DS.whereText();
    else if (s === "nospace") box.textContent = noSpaceText(info);
    if (early && s === "fetching") early.onProgress(info);
  };
  show("fetching");
  if (!DS.anyPeer()) show("offline");
  const p = DS.fetchOriginal(it, show);
  const r = p.then(async () => {
    if (!alive()) return null;
    box.remove();
    if (early && early.playing()) return null;
    return DS.original(it);
  }).finally(() => p.cancel());
  r.cancel = p.cancel;
  return r;
}
