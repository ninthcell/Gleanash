// ------------------------------------------------------------------ the public-PC session
// Connected with "공용 PC · 이 기기를 기억하지 않음": the library is a memory store (1a-store.js `mode: "memory"`), and what this
// page would otherwise put on disk stays in memory too (localStorage, sessionStorage). Nothing of it outlives the page: a
// reload or a closed tab ends the session. Only one tab of a browser is such a session at a time.
const PUB = {
  on: false, // this page is the public-PC session (from just before its store is made until the page goes)
  release: null, // lets the one tab's place go; resolves once it is gone
  real: null, // localStorage / sessionStorage as the browser had them
  base: null, // {device, counter} after the connect's own writes (5i-publicpc.js `publicPcUnsent`)
  noteClosed: false, // the "this tab may be discarded" line was closed
};
const PUB_LOCK = "gleanash-public";
/** The memory the session may spend on files, in place of the shares of a disk quota. */
const PUBLIC_PC_BUDGETS = { thumbBudget: 150 * 1024 * 1024, originalBudget: 300 * 1024 * 1024 };
const publicPc = () => PUB.on;

/** A Storage in memory that starts as a copy of `from`: language, theme and view settings read as before, nothing goes back. */
function memoryStorage(from) {
  const m = new Map();
  try { for (let i = 0; i < from.length; i++) m.set(from.key(i), from.getItem(from.key(i))); } catch (_) { /* blocked or none */ }
  return {
    get length() { return m.size; },
    key: (i) => [...m.keys()][i] ?? null,
    getItem: (k) => (m.has(String(k)) ? m.get(String(k)) : null),
    setItem: (k, v) => { m.set(String(k), String(v)); },
    removeItem: (k) => { m.delete(String(k)); },
    clear: () => m.clear(),
  };
}
/** Every use of `localStorage` and `sessionStorage` in this page, here and anywhere else, goes to memory from now on. */
function storagesToMemory() {
  const real = {};
  for (const name of ["localStorage", "sessionStorage"]) {
    let from = null;
    try { from = window[name]; } catch (_) { /* blocked */ }
    const mem = memoryStorage(from);
    real[name] = Object.getOwnPropertyDescriptor(window, name);
    Object.defineProperty(window, name, { configurable: true, get: () => mem });
  }
  return real;
}

/** Take the one public-PC tab's place; false when another tab has it. A browser without Web Locks cannot tell: true. */
function claimPublicTab() {
  if (!(navigator.locks && navigator.locks.request)) return Promise.resolve(true);
  return new Promise((resolve, reject) => {
    const request = navigator.locks.request(PUB_LOCK, { ifAvailable: true }, (lock) => {
      resolve(!!lock);
      // Held until the page goes; `request` settles once the lock is released.
      return lock ? new Promise((release) => { PUB.release = () => { release(); return request; }; }) : null;
    });
    request.catch(reject);
  });
}
/** Is another tab of this browser a public-PC session? */
async function publicPcElsewhere() {
  if (PUB.on || !(navigator.locks && navigator.locks.query)) return false;
  try { return (await navigator.locks.query()).held.some((l) => l.name === PUB_LOCK); } catch (_) { return false; }
}
const publicPcElsewhereText = () => t("공용 PC 세션이 다른 탭에서 열려 있습니다. 그 탭을 쓰세요.");

/** Reload, close or leave: the session ends with it, so ask once. */
function publicPcAsk(e) {
  if (!L.store) return; // ended already
  e.preventDefault();
  e.returnValue = "";
}
/** Into the back-forward cache the page would keep the keys: forget them, and show nothing of the library. */
function publicPcLeave() {
  clearPublicPcMemory();
  document.body.replaceChildren();
}
function publicPcBack(e) { if (e.persisted) location.replace("/"); }

/** Before the memory store is made: this page becomes the public-PC session. Throws when another tab is one. */
async function beginPublicPc() {
  if (!(await claimPublicTab())) throw new Error(publicPcElsewhereText());
  PUB.real = storagesToMemory();
  PUB.on = true;
  cacheChannelOff();
  addEventListener("beforeunload", publicPcAsk);
  addEventListener("pagehide", publicPcLeave);
  addEventListener("pageshow", publicPcBack);
  hideTempBanner(); // Safari's "add to Home Screen" talk is about data kept on this device
  renderUpdateBar(); // an update reloads, which would end the session
}
/** The connect failed after beginPublicPc(): the page as it was. */
async function abortPublicPc() {
  clearPublicPcMemory();
  removeEventListener("beforeunload", publicPcAsk);
  removeEventListener("pagehide", publicPcLeave);
  removeEventListener("pageshow", publicPcBack);
  for (const [name, d] of Object.entries(PUB.real)) { if (d) Object.defineProperty(window, name, d); else delete window[name]; }
  PUB.on = false;
  cacheChannel();
  showTempBanner();
  renderUpdateBar();
  const release = PUB.release;
  PUB.release = PUB.real = null;
  if (release) await release(); // gone before anyone asks "another tab?", or this one would count
}

/**
 * Forget what the session holds: connections, keys, identity, the store and its replica, decrypted previews. What JS cannot
 * overwrite goes with the page, so the caller leaves it. Nothing on disk is touched.
 */
function clearPublicPcMemory() {
  publicPcUiStop();
  syncStop();
  clearTimeout(hkTimer);
  if (L.store) L.store.close(); // the memory database and the replica go with it
  L.store = null;
  HStore.wipe({ mode: "memory" }).catch(() => {}); // one made and not opened
  K.dk = null;
  K.vaults.clear();
  L.keys = L.view = S.lib = MB.m = null;
  for (const url of thumbCache.values()) URL.revokeObjectURL(url);
  thumbCache.clear();
}
/** End the session: forget its memory and load the first screen anew, with the end's three lines (5i-publicpc.js). */
function endPublicPc() {
  clearPublicPcMemory();
  document.body.replaceChildren(); // nothing of the library stays on screen while the page loads
  location.replace("/?ended");
}
