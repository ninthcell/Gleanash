// ------------------------------------------------------------------ install, storage lifetime and app updates
// Safari (every iOS browser and macOS Safari) deletes everything a site stored
// after 7 days without a visit, unless the site was added to the Home Screen
// (Dock). So in a Safari tab ("temporary mode") a full-screen gate asks to add
// the app first, and a banner stays up while the user goes on in the tab
// anyway. While the app is open, updates of the app itself
// are switched to only when the user taps "Update"; after every window was closed
// the browser starts the downloaded version by itself (web/tests/sw_activation.mjs).
const ENV = (() => {
  const ua = navigator.userAgent;
  const standalone = navigator.standalone === true || matchMedia("(display-mode: standalone)").matches;
  const ios = /iPad|iPhone|iPod/.test(ua) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
  const safari = /AppleWebKit/.test(ua) && !/Chrome|Chromium|Edg|OPR/.test(ua);
  const chromium = !ios && /Chrome|Chromium|Edg/.test(ua);
  // WebKit: every iOS/iPadOS browser (Chrome and Edge there are WebKit too) and Safari on a Mac (A2).
  const webkit = ios || safari;
  const ipad = ios && !/iPhone|iPod/.test(ua);
  // A native app is no browser tab: nothing is deleted after 7 days there.
  return { standalone, ios, ipad, safari, chromium, webkit, temporary: !standalone && (ios || safari) && !GL_PLATFORM };
})();
// The build fingerprint (shown in the menu and on the first screen to compare builds).
window.GLEANASH_VERSION = window.GLEANASH_VERSION || (document.querySelector('meta[name="gleanash-version"]') || {}).content || "";

// Looked up at each use: a public-PC session puts memory in their place (1a-publicpc.js). Can throw when storage is blocked.
const store = (name) => ({
  get: (k) => { try { return window[name].getItem(k); } catch (_) { return null; } },
  set: (k, v) => { try { window[name].setItem(k, v); } catch (_) { /* private mode */ } },
});
const sessionStore = store("sessionStorage"), localStore = store("localStorage");
// `on`: the temporary-mode words are wanted in the band (a Safari tab). `os`: the last `onlyHereState()`.
const TEMP = { localOnly: 0, onlyPictures: true, on: false, os: null, timer: 0 };

/** The pairing code when the app was opened from a pairing link (`#j=<code>`, §5.2). */
function pairCodeFromUrl() {
  const m = location.hash.match(/[#&]j=([^&]+)/);
  return m ? decodeURIComponent(m[1]).trim().toUpperCase() : "";
}
/**
 * The library's relay that a pairing link or QR carries (`#j=<code>&r=<relay>&m=<tag>`):
 * `{ relay, tag }` with the relay as an address, or empty strings. `r` counts only together with a well-formed `m`;
 * a link without them (every link of a library on the build relay) is the old link and pairs on the build relay.
 */
function pairRelayFromParams(params) {
  const p = new URLSearchParams(String(params || "").replace(/^#/, ""));
  const r = p.get("r"), m = p.get("m");
  const relay = r && m && /^[A-Za-z0-9_-]{12}$/.test(m) ? HNet.relayFromQr(r) : null;
  return relay ? { relay, tag: m } : { relay: "", tag: "" };
}
/** The same from the address the app was opened with. */
const pairRelayFromUrl = () => pairRelayFromParams(location.hash);
/** Pairing hook: a pairing link on a device without a library opens "join" with its code (and its relay). */
function beginPairing(code) { showWelcome({ mode: "join", code, ...pairRelayFromUrl() }); return true; }

/**
 * Where to get the native Gleanash app. One place for every screen
 * that points to it. An empty value draws no link. Only Windows is out: the phone apps are not named on any
 * screen until they are. A value is an address, or addresses by UI language with a `default`.
 * Windows: the landing page's download section in the UI's language (English is the site's root).
 */
const APP_LINKS = { windows: { ko: "https://gleanash.ninthcellstudio.com/ko/#get", ja: "https://gleanash.ninthcellstudio.com/ja/#get", zh: "https://gleanash.ninthcellstudio.com/zh-cn/#get", default: "https://gleanash.ninthcellstudio.com/#get" } };
/** A link target we draw: https only (the values above are build-time constants, still checked). */
const appLink = (k) => {
  const v = APP_LINKS[k];
  const u = v && typeof v === "object" ? v[LANG] || v.default : v;
  return /^https:\/\//i.test(u || "") ? u : "";
};
/** The "Get Gleanash for Windows" button; nothing while the Windows link is empty (the text around it stays). */
function windowsGetHtml(extra = "") {
  const href = appLink("windows");
  return href ? `<a class="btn st app-get${extra}" id="get-windows" href="${esc(href)}" target="_blank" rel="noopener noreferrer">${ico("download")}${esc(t("Windows용 Gleanash 받기"))}</a>` : "";
}

/** Where people send feedback: the Discord server's permanent invite, the same as the landing page. */
const FEEDBACK_URL = "https://discord.gg/ys4zSmkFGK";
/**
 * The last row of the settings (desktop) and of the "more" sheet (web): "Feedback? Tell us on Discord".
 * The web opens it in a new tab; the desktop window never follows links, so there it is `data-open-url`
 * and the settings hand it to the default browser (`open_url`).
 */
function feedbackHtml() {
  const at = DESK() ? `data-open-url="${esc(FEEDBACK_URL)}"` : `target="_blank" rel="noopener noreferrer"`;
  return `<div class="list" style="margin-top:10px"><a class="nav st" id="feedback" href="${esc(FEEDBACK_URL)}" ${at}>${ico("chat")}<span class="lbl">${esc(t("피드백이 있나요? 디스코드에서 전달하기"))}</span></a></div>`;
}

/**
 * The privacy policy and the terms of use on the landing page. Korean pages for a
 * Korean UI, the English ones otherwise (the site has no ja / zh versions of them).
 */
const LEGAL_URLS = {
  privacy: { ko: "https://gleanash.ninthcellstudio.com/ko/privacy/", default: "https://gleanash.ninthcellstudio.com/privacy/" },
  terms: { ko: "https://gleanash.ninthcellstudio.com/ko/terms/", default: "https://gleanash.ninthcellstudio.com/terms/" },
};
const legalUrl = (k) => LEGAL_URLS[k][LANG] || LEGAL_URLS[k].default;
/**
 * "Privacy policy · Terms of use" under the build line of the settings (desktop) and of the "more" sheet (web).
 * Opened like the feedback row: a new tab on the web, `data-open-url` (the default browser) on the desktop.
 */
function legalLinksHtml() {
  const a = (k, label) => {
    const u = legalUrl(k);
    const at = DESK() ? `data-open-url="${esc(u)}"` : `target="_blank" rel="noopener noreferrer"`;
    return `<a class="legal-link" id="legal-${k}" href="${esc(u)}" ${at}>${esc(t(label))}</a>`;
  };
  return `${a("privacy", "개인정보처리방침")} · ${a("terms", "이용약관")} · <a class="legal-link" id="legal-oss" href="#">${esc(t("오픈소스 라이선스"))}</a>`;
}
/** Binds the "open-source licences" link of `legalLinksHtml` in `root` (the settings, the "more" sheet). */
function bindLegalLinks(root) {
  const a = $("#legal-oss", root);
  if (a) a.onclick = (e) => { e.preventDefault(); openLicenses(); };
}

/**
 * The open-source notice: every crate and vendored script in the apps, with its
 * licence and its licence files word for word. The list (tools/licenses.mjs → web/third-party-licenses.json) is a
 * separate asset the build names in GLEANASH_LICENSES_JS, loaded as a script the first time (about 900 KB; the
 * desktop's CSP allows the page's own scripts, not a fetch from its own origin). An entry shows its texts when opened.
 */
let licensesLoad = null;
function loadLicenses() {
  if (window.GLEANASH_LICENSES) return Promise.resolve(window.GLEANASH_LICENSES);
  if (!licensesLoad) licensesLoad = new Promise((resolve, reject) => {
    if (typeof GLEANASH_LICENSES_JS === "undefined") { reject(new Error("no licences asset")); return; }
    const s = document.createElement("script");
    s.src = GLEANASH_LICENSES_JS;
    s.onload = () => (window.GLEANASH_LICENSES ? resolve(window.GLEANASH_LICENSES) : reject(new Error("empty")));
    s.onerror = () => reject(new Error("load failed"));
    document.head.append(s);
  }).catch((e) => { licensesLoad = null; throw e; });
  return licensesLoad;
}
async function openLicenses() {
  const sh = openSheet(`<h3>${esc(t("오픈소스 라이선스"))}</h3>
    <p class="body-text" style="margin:0 0 10px">${esc(t("{0}에는 아래 오픈소스 소프트웨어가 들어 있습니다. 이름을 누르면 저작권 표시와 라이선스 전문이 열립니다.", appName()))}</p>
    <input id="lic-q" type="search" class="lic-q" placeholder="${esc(t("이름으로 찾기"))}" aria-label="${esc(t("이름으로 찾기"))}">
    <div class="lic-list" id="lic-list"><p class="note-line">${esc(t("불러오는 중…"))}</p></div>`, null, { cls: "wide", label: t("오픈소스 라이선스") });
  sh.id = "licenses";
  let data;
  try { data = await loadLicenses(); } catch (_) {
    const l = $("#lic-list", sh);
    if (l) l.innerHTML = `<p class="note-line">${esc(t("목록을 불러오지 못했습니다. 인터넷에 연결된 뒤 다시 열어 주세요."))}</p>`;
    return;
  }
  const list = $("#lic-list", sh);
  if (!list) return; // closed while loading
  const linkAt = (u) => DESK() ? `data-open-url="${esc(u)}"` : `target="_blank" rel="noopener noreferrer"`;
  list.innerHTML = data.packages.map((p, i) => `<details class="lic" data-i="${i}" data-name="${esc(p.name.toLowerCase())}"><summary><span class="lic-name">${esc(p.name)}</span> <span class="lic-ver">${esc(p.version)}</span><span class="lic-id">${esc(p.license)}</span></summary></details>`).join("");
  // The texts go in when an entry opens: hundreds of licence texts at once would make a slow page.
  list.addEventListener("toggle", (e) => {
    const d = e.target;
    if (!d.open || d.dataset.filled) return;
    d.dataset.filled = "1";
    const p = data.packages[+d.dataset.i];
    const repo = /^https:\/\//.test(p.repository || "") ? `<a href="${esc(p.repository)}" ${linkAt(p.repository)}>${esc(p.repository)}</a>` : "";
    d.insertAdjacentHTML("beforeend", `<div class="lic-body">${repo ? `<p>${repo}</p>` : ""}${p.copyright ? `<p>${esc(p.copyright)}</p>` : ""}${p.files.map((f) =>
      `<p class="lic-file">${esc(f.name)}</p><pre class="lic-text copyable">${esc(data.texts[f.text] || "")}</pre>`).join("")}</div>`);
    d.querySelectorAll("[data-open-url]").forEach((a) => (a.onclick = (ev) => { ev.preventDefault(); DS.openUrl(a.dataset.openUrl).catch(() => toast(a.dataset.openUrl)); }));
  }, true);
  const q = $("#lic-q", sh);
  q.oninput = () => {
    const s = q.value.trim().toLowerCase();
    list.querySelectorAll(".lic").forEach((d) => (d.hidden = !!s && !d.dataset.name.includes(s)));
  };
}

/**
 * Called by the sync layer whenever the number of items that exist only on this device changes; `detail`: the
 * `syncLocalOnly()` result. The band's chip (below) follows it.
 */
function setLocalOnlyCount(n, detail) {
  n = Math.max(0, Math.floor(+n || 0));
  TEMP.localOnly = n;
  TEMP.onlyPictures = !detail || !(detail.edits || detail.addresses);
  // The steps depend on time as well (a day, a week): look again once a minute while the page is open.
  if (!TEMP.timer) TEMP.timer = setInterval(() => renderTempBanner(), 60000);
  renderTempBanner(detail);
  onlyHereSheetMaybe();
}

/** True when the gate must be shown instead of the first screen. */
function needsInstallGate() { return ENV.temporary && sessionStore.get("temporaryOk") !== "1"; }
const addLabel = () => (ENV.ios ? t("홈 화면에 추가") : t("Dock에 추가"));

// ---------------------------------------------------- illustrations (inline SVG, no image files)
function stepPictures() {
  // Colours from the theme tokens (presentation attributes cannot take var(), so the
  // drawing is made with placeholders and they are turned into style="fill/stroke: var(--…)").
  const T = (x, y, s, size = 11, fill = "#ink", anchor = "middle", weight = 600) =>
    `<text x="${x}" y="${y}" font-size="${size}" fill="${fill}" text-anchor="${anchor}" font-weight="${weight}" font-family="system-ui,-apple-system,sans-serif">${esc(s)}</text>`;
  const hi = "#hi", dim = "#dim", line = "#line";
  const frame = `<rect x="4" y="4" width="152" height="92" rx="12" fill="#frame" stroke="${dim}" stroke-width="2"/>`;
  const tok = { "#ink": "var(--ink)", "#hi": "var(--accent)", "#dim": "rgba(var(--ink-rgb),.22)", "#line": "var(--muted)", "#frame": "var(--card)", "#panel": "var(--fill-2)", "#on": "var(--on-accent)", "#muted": "var(--muted)", "#deep": "var(--base)" };
  const themed = (svg) => svg.replace(/<[^>]+>/g, (tag) => { let st = ""; const out = tag.replace(/ (fill|stroke)="(#[a-z]+)"/g, (m, k, v) => (tok[v] ? ((st += `${k}:${tok[v]};`), "") : m)); return st ? out.replace(/^<([a-z]+)/, `<$1 style="${st}"`) : out; });
  const sv = (body) => themed(`<svg viewBox="0 0 160 100" class="ill" aria-hidden="true">${frame}${body}</svg>`);
  if (ENV.ios) return [
    // 1. Safari's toolbar with the Share button
    sv(`<rect x="14" y="14" width="132" height="44" rx="6" fill="#panel"/><rect x="4" y="66" width="152" height="30" rx="0" fill="#panel"/>
      <path d="M24 81l-5-5 5-5M42 71l5 5-5 5" stroke="${line}" stroke-width="2.4" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
      <circle cx="80" cy="79" r="13" fill="${hi}"/><path d="M75 77v8h10v-8M80 71v10M76.5 74.5 80 71l3.5 3.5" stroke="#on" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
      <path d="M108 73h10v12h-10zM132 73h8v8h-8zM136 77h8v8h-8z" stroke="${line}" stroke-width="2" fill="none"/>`),
    // 2. the share sheet with "Add to Home Screen"
    sv(`<rect x="14" y="14" width="132" height="18" rx="5" fill="#panel"/><rect x="22" y="21" width="60" height="4" rx="2" fill="${dim}"/>
      <rect x="14" y="38" width="132" height="24" rx="6" fill="${hi}"/><rect x="22" y="44" width="12" height="12" rx="3" stroke="#on" stroke-width="1.8" fill="none"/><path d="M28 47v6M25 50h6" stroke="#on" stroke-width="1.8" stroke-linecap="round"/>
      ${T(40, 54, t("홈 화면에 추가"), 10.5, "#on", "start")}
      <rect x="14" y="68" width="132" height="18" rx="5" fill="#panel"/><rect x="22" y="75" width="48" height="4" rx="2" fill="${dim}"/>`),
    // 3. "Add" at the top right
    sv(`<rect x="4" y="4" width="152" height="26" rx="12" fill="#panel"/>${T(26, 22, t("취소"), 10, "#muted")}
      <rect x="108" y="9" width="42" height="17" rx="8" fill="${hi}"/>${T(129, 21.5, t("추가"), 10.5, "#on")}
      <rect x="18" y="42" width="34" height="34" rx="9" fill="#hi"/><rect x="25" y="50" width="20" height="17" rx="3" stroke="#on" stroke-width="2.4" fill="none"/>
      ${T(62, 58, appName(), 11, "#ink", "start")}<rect x="62" y="66" width="76" height="4" rx="2" fill="${dim}"/>`),
  ];
  return [
    // 1. the menu bar with "File"
    sv(`<rect x="4" y="4" width="152" height="20" rx="12" fill="#panel"/>${T(14, 18, "Safari", 9.5, "#ink", "start", 700)}
      <rect x="48" y="7" width="40" height="15" rx="4" fill="${hi}"/>${T(68, 18, t("파일"), 9.5, "#on")}
      <rect x="96" y="12" width="20" height="4" rx="2" fill="${dim}"/><rect x="122" y="12" width="20" height="4" rx="2" fill="${dim}"/>
      <rect x="14" y="34" width="132" height="54" rx="6" fill="#deep"/>`),
    // 2. the File menu with "Add to Dock…"
    sv(`<rect x="4" y="4" width="152" height="20" rx="12" fill="#panel"/><rect x="48" y="7" width="40" height="15" rx="4" fill="${dim}"/>${T(68, 18, t("파일"), 9.5, "#on")}
      <rect x="44" y="24" width="108" height="66" rx="6" fill="#panel" stroke="${dim}"/>
      <rect x="52" y="32" width="56" height="4" rx="2" fill="${dim}"/><rect x="52" y="42" width="44" height="4" rx="2" fill="${dim}"/>
      <rect x="48" y="52" width="100" height="18" rx="4" fill="${hi}"/>${T(54, 64.5, t("Dock에 추가…"), 9.5, "#on", "start")}
      <rect x="52" y="78" width="50" height="4" rx="2" fill="${dim}"/>`),
    // 3. the dialog with "Add"
    sv(`<rect x="22" y="14" width="116" height="74" rx="8" fill="#panel" stroke="${dim}"/>
      <rect x="32" y="24" width="24" height="24" rx="6" fill="#hi"/><rect x="37" y="30" width="14" height="12" rx="2" stroke="#on" stroke-width="2" fill="none"/>
      <rect x="62" y="28" width="66" height="16" rx="4" fill="#deep" stroke="${dim}"/>${T(66, 39.5, appName(), 9, "#ink", "start")}
      <rect x="58" y="62" width="34" height="16" rx="5" fill="#panel"/>${T(75, 73.5, t("취소"), 9, "#ink")}
      <rect x="96" y="62" width="34" height="16" rx="5" fill="${hi}"/>${T(113, 73.5, t("추가"), 9, "#on")}`),
  ];
}
function stepsHtml() {
  const caps = ENV.ios
    ? [t("공유 버튼을 누릅니다 (iPhone은 아래쪽, iPad는 위쪽. 안 보이면 ⋯ 안에 있습니다)"), t("목록을 내려 '홈 화면에 추가'를 누릅니다"), t("'추가'를 누르고, 홈 화면의 Gleanash Go 아이콘으로 엽니다")]
    : [t("메뉴 막대에서 '파일'을 엽니다"), t("'Dock에 추가…'를 고릅니다"), t("'추가'를 누르고, Dock의 Gleanash Go로 엽니다")];
  const pics = stepPictures();
  return `<ol class="steps">${caps.map((c, i) => `<li class="step">${pics[i]}<span><b>${i + 1}</b>${esc(c)}</span></li>`).join("")}</ol>`;
}
/** The one line on the first screen for a device whose data Safari may have deleted. */
function wipeHintHtml() {
  return ENV.temporary ? `<p class="wipe-hint" id="wipe-hint">${t("전에 쓰던 기기인데 비어 있나요? Safari가 데이터를 지웠을 수 있습니다. 다른 기기에서 '기기 추가'를 눌러 다시 연결하세요.")}</p>` : "";
}
/**
 * The app's name on screen: "Gleanash Go" in a browser (the web app keeps previews and
 * the originals you open), "Gleanash" in the native apps, which run the same bundle in a Tauri window.
 */
const appName = () => (NATIVE() ? "Gleanash" : "Gleanash Go");
const versionHtml = () => `<p class="build-id">${esc(appName())} ${esc(window.GLEANASH_VERSION)}</p>`;

// ---------------------------------------------------- the gate (before login / pairing)
function showInstallGate() {
  const code = pairCodeFromUrl();
  document.getElementById("app").innerHTML = `<div class="gate" id="gate"><div class="gate-in">
    <div class="mark">${ico("download")}</div>
    <h2>${ENV.ios ? t("먼저 홈 화면에 추가해 주세요") : t("먼저 Dock에 추가해 주세요")}</h2>
    <p class="gate-body">${t("Safari는 7일 동안 열지 않은 사이트의 데이터를 지웁니다. 이 기기에 저장된 스크랩북과 로그인 정보가 사라지고, 다른 기기로 아직 넘어가지 않은 사진은 되찾을 수 없습니다.")}
      ${ENV.ios ? t("홈 화면에 추가하면 지워질 위험이 줄지만 없어지지는 않습니다. 사진은 되도록 빨리 다른 기기로 넘기세요.") : t("Dock에 추가하면 지워질 위험이 줄지만 없어지지는 않습니다. 사진은 되도록 빨리 다른 기기로 넘기세요.")}</p>
    ${code ? `<div class="gate-code" id="gate-code"><p>${t("추가한 앱을 열고 이 코드를 넣으세요")}</p>
      <div class="code" id="gate-code-text">${esc(code)}</div>
      <button class="btn st" id="gate-copy">${ico("copy")}<span>${t("복사")}</span></button></div>` : ""}
    <div id="gate-steps" class="group" style="padding:12px" hidden>${stepsHtml()}</div>
    <button class="btn primary st" id="gate-how">${t("추가 방법 보기")}</button>
    <button class="btn ghost st" id="gate-temp">${t("이 브라우저에서 임시로 쓰기")}</button>
    ${wipeHintHtml()}${versionHtml()}
  </div></div>`;
  $("#gate-how").onclick = () => {
    $("#gate-steps").hidden = false;
    $("#gate-how").hidden = true;
    $("#gate-steps").scrollIntoView({ behavior: "smooth", block: "start" });
  };
  $("#gate-temp").onclick = () => {
    sessionStore.set("temporaryOk", "1"); // this session only: the gate comes back next time
    start();
  };
  const copy = $("#gate-copy");
  if (copy) copy.onclick = async () => {
    try { await navigator.clipboard.writeText(code); } catch (_) {
      const r = document.createRange(); r.selectNodeContents($("#gate-code-text"));
      const s = getSelection(); s.removeAllRanges(); s.addRange(r);
      try { document.execCommand("copy"); } catch (_) { /* selected for a manual copy */ }
    }
    copy.querySelector("span").textContent = t("복사했습니다");
  };
}

/** Add-to-Home-Screen steps in a sheet (from the banner and the menu). */
function openInstallHelp() {
  openSheet(`<h3>${addLabel()}</h3><p class="body-text">${ENV.ios ? t("홈 화면에 추가하면 지워질 위험이 줄지만 없어지지는 않습니다. 사진은 되도록 빨리 다른 기기로 넘기세요.") : t("Dock에 추가하면 지워질 위험이 줄지만 없어지지는 않습니다. 사진은 되도록 빨리 다른 기기로 넘기세요.")}</p>${stepsHtml()}`);
}

// ---------------------------------------------------- the top band: temporary mode, and the "only on this device" chip
// One band (#temp-banner), one function (`renderTempBanner`) for both, so they never show twice: in a Safari tab (temporary
// mode) the band cannot be closed and, when originals are only on this device, carries the chip after its words; elsewhere
// the band is just the chip.
const ONLY_HERE_DAY = 24 * 3600 * 1000, ONLY_HERE_WEEK = 7 * ONLY_HERE_DAY;
/**
 * How loudly to say that originals exist only on this device (§3 C). `lo`: `syncLocalOnly()` (read when omitted).
 * `stage`: 0 none; 1 info (a chip); 2 attention (the oldest has been here a day or more, the browser does not protect the data
 * (`L.persist` "no"; "unknown" never counts), or an archive is connected but cannot be sent large originals over the tunnel);
 * 3 risk (the oldest a week or more, or the scrapbook has other devices but no archive device). Nothing on an archive, in the demo, on a public PC.
 */
function onlyHereState(lo) {
  const none = { stage: 0, n: 0, bytes: 0, age: 0, blocked: 0, noArchive: false };
  if (DESK() || DS.isDemo() || publicPc() || !DS.ready() || (!NATIVE() && !L.store)) return none;
  lo = lo && lo.pictures !== undefined ? lo : NATIVE() ? DS.localOnly() : syncLocalOnly();
  const n = lo.pictures || 0;
  if (!n) return none;
  const age = lo.oldest ? Math.max(0, Date.now() - lo.oldest) : 0;
  const blocked = (lo.blocked && lo.blocked.n) || 0;
  // No archive device at all, once this device knows of another device (as 5g-safety.js: right after joining, the archive's
  // record may not have arrived yet; a scrapbook of this device alone is not asked about either).
  const noArchive = (NATIVE() || !!L.view) && DS.archives().length === 0 && DS.devices().length > 1;
  let stage = 1;
  if (age >= ONLY_HERE_DAY || L.persist === "no" || blocked > 0) stage = 2;
  if (age >= ONLY_HERE_WEEK || noArchive) stage = 3;
  return { stage, n, bytes: lo.bytes || 0, age, blocked, noArchive };
}
/** The words of step 2 (the device list's notice) and step 3 (the sheet); the sign of the cards is in them (`withIcon`). */
const onlyHereText = (os) => t("카드에 {2} 표시가 있는 사진 {0}개({1})가 아직 이 기기에만 있습니다. 보관 기기를 켜고 이 앱을 열어 두세요. 넘어가기 전에는 사진 앱에서 지우지 마세요.", os.n, fmtSize(os.bytes), ONLY_HERE_MARK);
/** The view of the originals only on this device: from the chip, the device list's line and notice, and the step 3 sheet. */
function openOnlyHereView() { setView("onlyhere"); }
/** The notice at the top of the device list from step 2 on. */
function onlyHereAlertHtml() {
  const os = onlyHereState();
  if (os.stage < 2) return "";
  return `<div class="notice warn" id="dev-only-here-alert" data-stage="${os.stage}" role="status">${ico("alert")}<div>${withIcon(onlyHereText(os))}<br><button class="btn sm st" id="dev-only-here-view">${t("이 사진 보기")}</button></div></div><div style="height:10px"></div>`;
}
function hideTempBanner() {
  TEMP.on = false;
  renderTempBanner();
}
function showTempBanner() {
  if (!ENV.temporary) return;
  TEMP.on = true;
  renderTempBanner();
}
function renderTempBanner(detail) {
  const os = onlyHereState(detail);
  TEMP.os = os;
  let b = document.getElementById("temp-banner");
  if (!TEMP.on && !os.stage) { // nothing to say: no band
    if (b) b.remove();
    document.documentElement.classList.remove("has-tb");
    return;
  }
  if (!b) {
    b = document.createElement("div");
    b.id = "temp-banner";
    b.className = "temp-banner";
    b.setAttribute("role", "status");
    document.body.prepend(b);
    document.documentElement.classList.add("has-tb");
    if (window.ResizeObserver) new ResizeObserver(fitTempBanner).observe(b);
  }
  const key = [TEMP.on ? 1 : 0, os.stage, os.n, LANG].join(":");
  if (b.dataset.key === key) return fitTempBanner();
  b.dataset.key = key;
  // The temporary-mode words; the count of the chip is not in them (it is its own button, shown from step 1).
  const temp = TEMP.on ? `<b>${t("임시 모드")}</b> · ${t("7일 동안 열지 않으면 이 기기의 데이터가 지워집니다")} · <button id="tb-add">${addLabel()}</button>` : "";
  const chip = os.stage ? `<button class="tb-chip" id="tb-only" data-stage="${os.stage}">${ico(os.stage >= 2 ? "alert" : "info")}${esc(t("이 기기에만 {0}개", os.n))}</button>` : "";
  b.innerHTML = temp && chip ? `${temp} · ${chip}` : temp || chip;
  b.classList.toggle("warn", os.stage >= 2);
  b.classList.toggle("tb-info", !TEMP.on && os.stage === 1);
  const add = $("#tb-add", b), only = $("#tb-only", b);
  if (add) add.onclick = openInstallHelp;
  if (only) only.onclick = () => openOnlyHereView();
  fitTempBanner();
}
function fitTempBanner() {
  const b = document.getElementById("temp-banner");
  if (b) document.documentElement.style.setProperty("--tbh", b.offsetHeight + "px");
}

// Step 3: a sheet that can be closed, at most once a day (the time it was shown is kept on this device).
const ONLY_HERE_SHEET_KEY = "onlyHereSheetAt";
/** Open it when step 3 holds, a day has passed since it was last shown, and nothing else is open on the scrapbook. */
function onlyHereSheetMaybe() {
  const os = TEMP.os;
  if (!os || os.stage < 3 || !document.getElementById("content") || layers.length) return;
  const at = +localStore.get(ONLY_HERE_SHEET_KEY) || 0, now = Date.now();
  if (at && at <= now && now - at < ONLY_HERE_DAY) return;
  localStore.set(ONLY_HERE_SHEET_KEY, String(now));
  const sh = openSheet(`<div class="dialog" id="only-here-sheet"><span class="dlg-ic warn">${ico("alert")}</span><h3>${t("아직 이 기기에만 있는 원본")}</h3>
    <p class="body-text">${withIcon(onlyHereText(os))}</p>
    <div class="stack"><button class="btn primary st" id="oh-how">${t("보관 기기 추가 방법")}</button><button class="btn st" id="oh-view">${t("이 사진 보기")}</button><button class="btn st" id="oh-close">${t("닫기")}</button></div></div>`,
  () => localStore.set(ONLY_HERE_SHEET_KEY, String(Date.now())), { cls: "dlg", label: t("아직 이 기기에만 있는 원본") });
  $("#oh-close", sh).onclick = () => closeTop();
  $("#oh-how", sh).onclick = () => { closeTop(); setTimeout(openAddDevice, 300); };
  $("#oh-view", sh).onclick = () => openOnlyHereView(); // (setView closes the sheet with the rest)
}

// Right after an add: with no archive connected, say once (the first 3 times on this device) that it is only here for now.
const ONLY_HERE_ADD_KEY = "onlyHereAddNotice", ONLY_HERE_ADD_MAX = 3;
let onlyHereAddTimer = 0;
/** An original was just kept only on this device (`addLocalFile`, `fillOriginal`; the iPhone app: 5k-app.js). A batch of adds says it once. */
function noteOnlyHereAdded() {
  if (DESK() || DS.isDemo() || publicPc() || (+localStore.get(ONLY_HERE_ADD_KEY) || 0) >= ONLY_HERE_ADD_MAX) return;
  clearTimeout(onlyHereAddTimer);
  onlyHereAddTimer = setTimeout(() => {
    onlyHereAddTimer = 0;
    const told = +localStore.get(ONLY_HERE_ADD_KEY) || 0;
    if (told >= ONLY_HERE_ADD_MAX || !DS.ready() || DS.devices().some((d) => d.role === "archive" && d.connected)) return;
    localStore.set(ONLY_HERE_ADD_KEY, String(told + 1));
    toast(t("카드에 {0} 표시가 있는 사진은 보관 기기가 받을 때까지 이 기기에만 있습니다. 사진 앱에서 지우지 마세요.", ONLY_HERE_MARK), "", 6000);
  }, 800);
}

/** In temporary mode the first picture added on this device is confirmed once. Resolves to true to go on. */
function confirmTemporaryAdd() {
  if (!ENV.temporary || publicPc() || L.demo || localStore.get("temporaryAddOk") === "1") return Promise.resolve(true);
  return new Promise((resolve) => {
    let yes = false;
    // Resolved when the sheet has closed, so the next sheet opens on a settled history.
    const sh = openSheet(`<div class="dialog"><span class="dlg-ic warn">${ico("alert")}</span><h3>${t("이 사진은 아직 이 기기에만 저장됩니다")}</h3>
      <p class="body-text">${t("임시 모드에서는 7일 동안 열지 않으면 Safari가 이 기기의 데이터를 지웁니다. 다른 기기로 넘어가기 전에 지워지면 이 사진은 되찾을 수 없습니다.")}</p>
      <div class="stack"><button class="btn primary st" id="ta-how">${addLabel()}</button><div class="actions" style="margin:0"><button class="btn st" id="ta-no">${t("취소")}</button><button class="btn st" id="ta-yes">${t("그래도 추가")}</button></div></div></div>`,
    () => setTimeout(() => resolve(yes), 280));
    sh.id = "temp-add-confirm";
    $("#ta-yes", sh).onclick = () => { yes = true; localStore.set("temporaryAddOk", "1"); closeTop(); };
    $("#ta-no", sh).onclick = () => closeTop();
    $("#ta-how", sh).onclick = () => { closeTop(); setTimeout(openInstallHelp, 300); };
  });
}

// ---------------------------------------------------- how an Apple (WebKit) device keeps the scrapbook
// WebKit may delete this site's data when the device runs very low on space and the page
// cannot tell in advance. Said once per device, when the installed app (Home Screen / Dock) is first entered; the same
// words stay under "this device" in the device list. A tab (temporary mode) has the gate and the banner instead.
const WEBKIT_NOTICE_KEY = "webkitStorageNotice";
/** What to call this device in the notice: [name, its system]. */
const webkitDevice = () => (ENV.ios ? (ENV.ipad ? ["iPad", "iPadOS"] : ["iPhone", "iOS"]) : ["Mac", "macOS"]);
/** The notice applies to this page: the web app on a WebKit device, not a public PC or the demo. */
const webkitNoticeApplies = () => !NATIVE() && ENV.webkit && !publicPc() && !L.demo;
function webkitNoticeHtml() {
  const [dev, os] = webkitDevice();
  const mac = !ENV.ios;
  return `<div class="dialog" id="webkit-notice"><span class="dlg-ic">${ico("info")}</span><h3>${esc(t("이 {0}에 저장되는 방식", dev))}</h3>
    <p class="body-text">${esc(t("스크랩북은 이 기기의 웹 앱 저장 공간에 저장됩니다. {0} 저장 공간이 아주 부족해지면 {1}가 이 데이터를 지울 수 있고, Gleanash Go는 이를 미리 알 수 없습니다.", dev, os))}</p>
    <p class="body-text" id="webkit-notice-only-here">${withIcon(t("이 기기에서 추가한 사진 중 카드에 {0} 표시가 있는 것은 보관 기기가 받아 갈 때까지 이 기기에만 있습니다. 그 전에 지워지면 사진 앱에 남은 원본을 다시 추가해야 되살릴 수 있습니다.", ONLY_HERE_MARK))}</p>
    <p class="body-text">${withIcon(t("사진을 추가한 뒤에는 보관 기기를 켜고 이 앱을 열어 두세요. {0} 표시가 사라질 때까지 사진 앱에서 지우지 마세요.", ONLY_HERE_MARK))}</p>
    ${mac ? `<p class="body-text" id="webkit-notice-mac">${esc(t("Mac에서는 Chrome이나 Edge에서 앱으로 설치하면 브라우저가 이 데이터를 지우지 않도록 보호하는지 확인할 수 있습니다."))}</p>` : ""}
    <div class="actions"><button class="btn primary st" id="webkit-notice-ok">${t("알겠습니다")}</button></div></div>`;
}
/** Open the notice (from the device list's row, or the first time in the app). */
function openWebkitNotice() {
  if (!webkitNoticeApplies()) return;
  localStore.set(WEBKIT_NOTICE_KEY, "1");
  const sh = openSheet(webkitNoticeHtml(), null, { cls: "dlg", label: t("이 {0}에 저장되는 방식", webkitDevice()[0]) });
  $("#webkit-notice-ok", sh).onclick = () => closeTop();
}
/**
 * The first time an installed WebKit app enters the scrapbook on this device (6-boot.js `enterLibrary`): the notice, once.
 * Not in a tab (temporary mode has its own gate, a 7-day banner and a confirmation of the first add). Waits until no other
 * sheet is open (a parked share asks first); when one stays open it comes back at the next start.
 */
function webkitNoticeOnEnter() {
  if (!webkitNoticeApplies() || !ENV.standalone || localStore.get(WEBKIT_NOTICE_KEY) === "1") return;
  let tries = 0;
  const go = () => {
    if (localStore.get(WEBKIT_NOTICE_KEY) === "1" || !webkitNoticeApplies()) return;
    if (layers.length && ++tries < 20) return void setTimeout(go, 1000);
    if (!layers.length) openWebkitNotice();
  };
  setTimeout(go, 600);
}
/** The device list's row "이 기기의 저장 방식" (nothing on a device that is not WebKit); it opens the same notice. */
function webkitStorageRowHtml() {
  if (!webkitNoticeApplies()) return "";
  return `<div class="list" style="margin-top:8px"><button class="nav st" id="dev-storage-mode">${ico("info")}<span class="lbl">${t("이 기기의 저장 방식")}</span></button></div>`;
}
/** The first screen's one line for a WebKit device, under the connect button (before the notice itself). */
function webkitConnectNoteHtml() {
  if (!webkitNoticeApplies()) return "";
  return `<p class="note-line" id="webkit-connect-note" style="margin-top:10px">${esc(t("이 기기 저장 공간이 아주 부족해지면 데이터가 지워질 수 있습니다. 이 기기에서 추가한 사진은 보관 기기로 넘어가기 전까지 사진 앱에서 지우지 마세요."))}</p>`;
}

// ---------------------------------------------------- installed apps and other browsers
// Whether the browser keeps this site's data under storage pressure (§3 A).
// `L.persist` is "yes" | "no" | "unknown", read by other files too (the storage line of the device list, the warning steps).
// "unknown": no API, a public-PC session or the demo, or WebKit answering false: WebKit's false cannot be trusted
// (WebKit bug 271401; every iOS browser is WebKit), so it is kept as the raw value in `L.persistRaw` and the console only.
/** The state for what `navigator.storage.persisted()` said (`raw`: true, false, or anything else for "no answer"). */
function persistState(raw) {
  if (raw === true) return "yes";
  if (raw === false && !ENV.webkit) return "no";
  return "unknown";
}
/** Read `persisted()` into `L.persist` (and the raw value, to the console as a diagnosis). Resolves to the state. */
async function readPersist() {
  let raw = null;
  if (!publicPc() && !L.demo && navigator.storage && navigator.storage.persisted) {
    try { raw = await navigator.storage.persisted(); } catch (_) { /* not supported here */ }
  }
  L.persistRaw = raw;
  L.persist = persistState(raw);
  console.info("persisted() =", raw, "→", L.persist, ENV.webkit ? "(WebKit)" : "");
  return L.persist;
}
/** Ask the browser to keep this site's data under storage pressure (installed apps, non-Safari browsers), then read the answer again. */
async function askPersistentStorage() {
  if (NATIVE()) return;
  await readPersist();
  if (ENV.temporary || publicPc() || !navigator.storage || !navigator.storage.persist) return;
  if (L.persistRaw === true) return;
  try { await navigator.storage.persist(); } catch (_) { /* not supported */ }
  await readPersist();
}
/**
 * The first add that leaves an original only on this device: ask again, now that the
 * person has done something (Firefox shows its question only inside a user action). Call it first thing in the add, not
 * after an await. Nothing when it is already granted, when this is not the first (something is only here already), or here
 * there is nothing to ask (a native app, the demo, a public PC, a temporary tab).
 */
function persistOnFirstAdd() {
  if (NATIVE() || L.demo || publicPc() || ENV.temporary || L.persist === "yes") return;
  if (!navigator.storage || !navigator.storage.persist || syncLocalOnly().pictures > 0) return;
  let asked;
  try { asked = navigator.storage.persist(); } catch (_) { return; }
  Promise.resolve(asked).catch(() => {}).then(() => readPersist()).catch(() => {});
}
let installPrompt = null;
window.addEventListener("beforeinstallprompt", (e) => { installPrompt = e; });
window.addEventListener("appinstalled", () => { installPrompt = null; });

/** The menu's "new version" row (the phone's more sheet, the desktop's settings): only while an update waits. */
function updateRowHtml() {
  const m = updateOffer();
  return m ? `<button class="nav st" id="d-update">${ico("download")}<span class="lbl">${t("새 버전이 있습니다")}</span><span class="cnt">${esc(m.action.label)}</span></button>` : "";
}
/** Extra rows for the menu: update, add to Home Screen / install. */
function installRowsHtml() {
  if (publicPc() || NATIVE() || L.demo) return ""; // nothing is kept here: no install offer (the demo is not kept by installing), and an update would end the session
  let h = updateRowHtml();
  if (ENV.temporary) h += `<button class="nav st" id="d-addhome">${ico("plus")}<span class="lbl">${addLabel()}</span></button>`;
  else if (ENV.chromium && !ENV.standalone) h += `<button class="nav st" id="d-install">${ico("download")}<span class="lbl">${t("앱으로 설치")}<br><small>${t("설치하면 브라우저가 데이터를 지울 위험이 줄어듭니다")}</small></span></button>`;
  return h;
}
function bindUpdateRow(d) {
  const u = $("#d-update", d), m = updateOffer();
  if (u && m) u.onclick = m.action.run;
}
function bindInstallRows(d) {
  const a = $("#d-addhome", d), i = $("#d-install", d);
  bindUpdateRow(d);
  if (a) a.onclick = () => { closeTop(); setTimeout(openInstallHelp, 300); };
  if (i) i.onclick = installApp;
}
/** "Install as an app" (Chromium): the browser's own prompt, when it offered one. */
async function installApp() {
  if (installPrompt) { const p = installPrompt; installPrompt = null; try { await p.prompt(); } catch (_) { /* dismissed */ } }
  else toast(t("설치하면 브라우저가 데이터를 지울 위험이 줄어듭니다"));
}

// ---------------------------------------------------- app updates: downloaded, switched on "Update" (or when every window was closed)
// One band (#update-bar) for both apps. What it says comes from `updateBand()`: in the browser the waiting service
// worker (below), in the Windows app the backend's update status (7e-update.js, docs/DESKTOP_UPDATE.md §4-3).
const UPD = { waiting: null, version: "", applying: false, hadController: !!(navigator.serviceWorker && navigator.serviceWorker.controller) };
function registerServiceWorker() {
  if (!("serviceWorker" in navigator)) return;
  navigator.serviceWorker.addEventListener("controllerchange", () => {
    // First install takes control silently; afterwards a new controller means
    // the user tapped "Update" (here or in another tab): load the new version.
    // (a public-PC session goes on: a reload would end it)
    if (!(UPD.applying || UPD.hadController) || UPD.reloading || publicPc() || L.demo) return;
    UPD.reloading = true;
    location.reload();
  });
  navigator.serviceWorker.register("/sw.js").then((reg) => {
    if (reg.waiting && navigator.serviceWorker.controller) offerUpdate(reg.waiting);
    reg.addEventListener("updatefound", () => {
      const w = reg.installing;
      if (w) w.addEventListener("statechange", () => { if (w.state === "installed" && navigator.serviceWorker.controller) offerUpdate(w); });
    });
    document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") reg.update().catch(() => {}); });
  }).catch(() => {});
}
function offerUpdate(worker) {
  UPD.waiting = worker;
  const ch = new MessageChannel();
  ch.port1.onmessage = (e) => { UPD.version = String(e.data || ""); renderUpdateBar(); };
  try { worker.postMessage({ type: "version" }, [ch.port2]); } catch (_) { /* old worker */ }
  renderUpdateBar();
}
/**
 * What the band shows now: null (no band), or
 * `{key, text, small?, action?: {label, run, id?}, more?: {label, run, id}, close?: fn}`. `key` changes when the band's
 * words change (the draw is skipped while neither it nor the text did, so a download's percent does not rebuild the
 * buttons). `close`: the person may dismiss it (a function that does).
 */
function updateBand() {
  if (DESK()) return deskUpdateBand();
  if (!UPD.waiting || publicPc() || L.demo) return null; // (an update reloads: it would end a demo too)
  return { key: "ready", text: t("새 버전이 있습니다"), small: UPD.version, action: { label: t("업데이트"), run: applyUpdate, id: "update-go" } };
}
/** The offer the menu row follows: the band's action while the band says "new version" (not the other states). */
function updateOffer() {
  const m = DESK() ? deskUpdateOffer() : UPD.waiting ? updateBand() : null;
  return m && m.action ? m : null;
}
function renderUpdateBar() {
  let b = document.getElementById("update-bar");
  const m = updateBand();
  if (!m) { if (b) b.remove(); document.documentElement.classList.remove("upd-applying"); return; }
  if (!b) { b = document.createElement("div"); b.id = "update-bar"; b.className = "update-bar"; document.body.append(b); }
  b.setAttribute("role", "status");
  b.dataset.state = m.key;
  const html = `<span>${esc(m.text)}${m.small ? ` <small>${esc(m.small)}</small>` : ""}</span>`
    + (m.more ? `<button class="btn st" id="${m.more.id}">${esc(m.more.label)}</button>` : "")
    + (m.action ? `<button class="btn primary st" id="${m.action.id || "update-go"}">${esc(m.action.label)}</button>` : "")
    + (m.close ? `<button class="btn ghost st upd-x" id="update-x" aria-label="${esc(t("닫기"))}" title="${esc(t("닫기"))}">${ico("close")}</button>` : "");
  if (b.dataset.sig !== html) {
    b.dataset.sig = html;
    b.innerHTML = html;
    if (m.more) $("#" + m.more.id, b).onclick = m.more.run;
    if (m.action) $("#" + (m.action.id || "update-go"), b).onclick = m.action.run;
    if (m.close) $("#update-x", b).onclick = m.close;
  }
}
function applyUpdate() {
  if (!UPD.waiting) return;
  UPD.applying = true;
  UPD.waiting.postMessage({ type: "skipWaiting" });
}
