// ------------------------------------------------------------------ interface languages
// Texts are written in Korean and wrapped: t("폴더"), t("{0}개 선택", n).
// English, Japanese and Chinese come from i18n/strings.json (shared with the
// desktop app), which the server puts in front of this file as `I18N`.
const LANGS = { ko: "한국어", en: "English", ja: "日本語", zh: "简体中文" };

function pickLang() {
  try { const saved = localStorage.getItem("lang"); if (saved && LANGS[saved]) return saved; } catch (_) { /* private mode */ }
  for (const l of navigator.languages || [navigator.language || ""]) {
    const base = String(l).toLowerCase().split(/[-_]/)[0];
    if (LANGS[base]) return base;
  }
  return "en";
}
const LANG = pickLang();
document.documentElement.lang = LANG === "zh" ? "zh-CN" : LANG;
// The static build has one install manifest per language (names in that language).
{ const m = document.querySelector('link[rel="manifest"][data-per-lang]'); if (m) m.href = "/manifest-" + LANG + ".webmanifest"; }

/**
 * The platform the shell says it runs on (`window.__GL_PLATFORM__`, the shell's init script: "mac", "win", "ios"); "" in a browser and
 * in the Node tests. The page lays its window frame out (traffic lights, no caption buttons) and writes its shortcuts by it.
 */
const GL_PLATFORM = (typeof window !== "undefined" && window.__GL_PLATFORM__) || "";
const MAC = GL_PLATFORM === "mac";
/** A native app on WebKit (Mac, iPhone, iPad): a page of `tauri://localhost` whose webview decodes what the system does. */
const APPLE_APP = MAC || GL_PLATFORM === "ios";
/**
 * A shortcut as the platform writes it. Everywhere else as given ("Ctrl+Shift+Z"); on the Mac in symbols, in the system's order
 * (⌃⌥⇧⌘): the page takes ⌘ where the Windows app takes Ctrl, so Ctrl is ⌘ here, and "Ctrl+Alt+Shift+↑" is "⌥⇧⌘↑".
 */
function keyHint(s, mac = MAC) {
  if (!mac) return s;
  const parts = String(s).split("+"), key = parts.pop(), has = (m) => parts.includes(m);
  return (has("Alt") ? "⌥" : "") + (has("Shift") ? "⇧" : "") + (has("Ctrl") ? "⌘" : "") + key;
}
/** Shortcuts written into a sentence ("… Ctrl+V …"), as [`keyHint`] writes them. */
const KEY_IN_TEXT = /(?:(?:Ctrl|Alt|Shift)\+)+(?:Enter|Esc|Space|[A-Za-z0-9←→↑↓])/g;

/** The text in the current language (English, then Korean, when a translation is missing), with {0}, {1}… filled in. */
function t(ko, ...args) {
  const row = LANG !== "ko" && typeof I18N !== "undefined" ? I18N[ko] : null;
  let s = (row && (row[LANG] || row.en)) || ko;
  if (MAC) s = s.replace(KEY_IN_TEXT, (k) => keyHint(k));
  return args.length ? s.replace(/\{(\d+)\}/g, (m, i) => (+i < args.length ? String(args[+i]) : m)) : s;
}

/** Change the language (remembered on this device); the page reloads in it. */
function setLang(code) {
  try { localStorage.setItem("lang", code); } catch (_) { /* private mode */ }
  location.reload();
}
