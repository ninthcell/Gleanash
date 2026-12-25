// ------------------------------------------------------------------ clipboard and drag & drop (like the desktop app)
// Ctrl/⌘+V adds what is on the clipboard to the folder being viewed: files
// (or folders, where the browser passes them) copied in Explorer/Finder, a
// copied picture (screenshot, "Copy image" in a browser: the original file is
// kept with its address; of a GIF the GIF itself, where its site allows it), or web addresses (saved as address-only items). A
// picture that comes as an address only (dragged from another tab) is fetched
// first, where its site allows it.
// Without a keyboard (tablet): the add button (＋) → "붙여넣기" reads the clipboard on request.
// Ctrl/⌘+C copies one picture (browsers only allow a single PNG picture, or text).

/** Web addresses in pasted text (same rules as the desktop app). */
function urlsIn(text) {
  const out = [];
  for (let w of String(text || "").split(/[\s<>"'(\[]+/)) {
    w = w.replace(/[)\],.;!?]+$/, "");
    if (/^https?:\/\//i.test(w) && w.length > 10 && !out.includes(w)) out.push(w);
    if (out.length >= 50) break;
  }
  return out;
}

/** The address of the first picture in copied web content. */
function imgSrc(html) {
  if (!html) return null;
  const im = new DOMParser().parseFromString(html, "text/html").querySelector("img[src]");
  const s = im && im.getAttribute("src");
  return s && /^https?:\/\//i.test(s) ? s : null;
}

function pastedName(type) {
  const d = new Date(), p = (x) => String(x).padStart(2, "0");
  const ext = ({ "image/png": "png", "image/jpeg": "jpg", "image/gif": "gif", "image/webp": "webp" })[type] || "png";
  return t("붙여넣은 이미지 {0}.png", `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`).replace(/\.png$/, "." + ext);
}

/** The first web address of a `text/uri-list` (its comment lines start with "#"), or "". */
const linkIn = (list) => String(list || "").split(/\r?\n/).map((s) => s.trim()).find((s) => /^https?:\/\//i.test(s)) || "";

const PICTURE_NAME = /\.(jpe?g|png|gif|webp|avif|bmp|heic|heif|tiff?|svg)$/i;
/** `u` if it is a web address whose path names a picture file, else "". */
const pictureUrl = (u) => (u && /^https?:\/\/[^/?#]+\//i.test(u) && PICTURE_NAME.test(u.split(/[?#]/)[0]) ? u : "");

/** How long fetching a dropped picture may take, and how large it may be. */
const PICTURE_FETCH_MS = 5000;
const PICTURE_FETCH_MAX = 64 * 1024 * 1024;

/** The name a fetched picture gets: the last part of its address (with the type's extension if it has no picture one). */
function fetchedName(url, type) {
  let name = "";
  try { name = decodeURIComponent(new URL(url).pathname.split("/").pop()).replace(/[\p{Cc}\\/]/gu, "").trim(); } catch (_) { /* a broken escape */ }
  if (!name) return pastedName(type);
  const ext = ({ "image/jpeg": "jpg", "image/png": "png", "image/gif": "gif", "image/webp": "webp", "image/avif": "avif", "image/bmp": "bmp", "image/svg+xml": "svg" })[type];
  return ext && !PICTURE_NAME.test(name) ? name + "." + ext : name;
}

/** The picture at `url` as a File, or null: its site refuses (CORS), it is too slow or too large, or not a picture.
 *  The request carries no cookies and no referrer. */
async function fetchPicture(url) {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), PICTURE_FETCH_MS);
  try {
    const r = await fetch(url, { mode: "cors", credentials: "omit", referrerPolicy: "no-referrer", signal: stop.signal });
    const type = (r.headers.get("Content-Type") || "").split(";")[0].trim().toLowerCase();
    if (!r.ok || !type.startsWith("image/") || Number(r.headers.get("Content-Length")) > PICTURE_FETCH_MAX) return null;
    const parts = [];
    let size = 0;
    for (const reader = r.body.getReader(); ;) {
      const { done, value } = await reader.read();
      if (done) break;
      if ((size += value.length) > PICTURE_FETCH_MAX) return null;
      parts.push(value);
    }
    return size ? new File(parts, fetchedName(url, type), { type }) : null;
  } catch (_) {
    return null;
  } finally {
    clearTimeout(timer);
    stop.abort(); // a refused answer is not downloaded to its end
  }
}

/** Width × height of a picture file, or null. */
async function pictureSize(file) {
  try { const b = await createImageBitmap(file); const s = [b.width, b.height]; if (b.close) b.close(); return s; } catch (_) { return null; }
}

/**
 * "Copy image" of a GIF on a web page puts a PNG of the frame on screen on the clipboard, with the GIF's address in
 * the copied HTML. The GIF at that address (`src` names a `.gif`), when its site gives it to this page and it is as
 * large as the pasted picture, is what the person copied: that file, else null. `receiving` as in pastedContent.
 */
async function pastedGif(still, src, receiving) {
  if (still.type !== "image/png" || !/\.gif$/i.test(src.split(/[?#]/)[0])) return null;
  const done = receiving && receiving();
  const gif = await fetchPicture(src);
  if (done) await done();
  if (!gif || gif.type !== "image/gif") return null;
  const [a, b] = await Promise.all([pictureSize(still), pictureSize(gif)]);
  return a && b && a[0] === b[0] && a[1] === b[1] ? gif : null;
}

function isTyping(t) {
  return !!(t && t.closest && t.closest("input, textarea, select, [contenteditable='true'], [contenteditable=''], [contenteditable='plaintext-only']"));
}

/** Where new pictures can go right now (not the trash, not a closed locked folder, not a sheet). */
function canAddHere(quiet) {
  if (!DS.ready() || layers.length || S.selecting) return false;
  if (S.view === "trash" || (S.view.startsWith("folder:") && isClosed(S.view.slice(7)))) {
    if (!quiet) toast(S.view === "trash" ? t("휴지통에는 붙여넣을 수 없습니다") : t("잠긴 폴더를 먼저 열어 주세요"));
    return false;
  }
  return true;
}

/** Files of dropped / pasted folders (browsers that expose them). */
async function filesOfEntry(entry, out) {
  if (out.length >= 5000) return;
  if (entry.isFile) {
    const f = await new Promise((res) => entry.file(res, () => res(null)));
    if (f && !f.name.startsWith(".")) out.push(f);
  } else if (entry.isDirectory) {
    const reader = entry.createReader();
    for (;;) {
      const batch = await new Promise((res) => reader.readEntries(res, () => res([])));
      if (!batch.length) break;
      for (const e of batch.sort((a, b) => a.name.localeCompare(b.name))) await filesOfEntry(e, out);
    }
  }
}

/** Everything a DataTransfer (paste or drop) carries, read synchronously first (it is only valid during the event). */
function snapshot(dt) {
  const items = [...(dt.items || [])];
  const entries = items.filter((i) => i.kind === "file" && i.webkitGetAsEntry).map((i) => i.webkitGetAsEntry()).filter(Boolean);
  const list = dt.getData("text/uri-list");
  return { files: [...(dt.files || [])], entries, html: dt.getData("text/html"), text: dt.getData("text/plain") || list, link: linkIn(list) };
}

/**
 * What was pasted or dropped: {files} (folders walked, pasted pictures named; a picture that came as an address only
 * is fetched), else {urls} (web addresses). `receiving`: called when a picture is about to be fetched; it returns what
 * to call (and wait for) once that is over. `link`: the dragged link's address (it only decides the video-page case).
 */
async function pastedContent({ files = [], entries = [], html = "", text = "", link = "" }, receiving) {
  if (entries.some((e) => e.isDirectory)) {
    const all = [];
    for (const e of entries) await filesOfEntry(e, all);
    files = all;
  }
  const src = imgSrc(html);
  if (files.length) {
    let named = files.map((f) => (f.name && !/^image\.(png|jpe?g|gif|webp)$/i.test(f.name) ? f : new File([f], pastedName(f.type), { type: f.type || "image/png" })));
    // A GIF copied from a web page comes as a still of one frame: the GIF itself, where its site gives it.
    if (src && named.length === 1) { const gif = await pastedGif(named[0], src, receiving); if (gif) named = [gif]; }
    // One picture copied or dragged from a web page keeps its address.
    if (src && named.length === 1) named[0].sourceUrl = src;
    return { files: named, urls: [] };
  }
  const urls = urlsIn(text);
  if (!urls.length && src) urls.push(src);
  // One picture's address (several addresses are a list of links, kept as they are).
  const picture = urls.length <= 1 ? src || pictureUrl(urls[0]) : "";
  if (picture && !NATIVE()) { // (a native app's backend fetches an address itself, whatever its site says to a page)
    // A video page stays a link, whatever thumbnail was dragged.
    const page = [link, urls[0]].find((u) => embedLink(u));
    if (page) return { files: [], urls: [page] };
    const done = receiving && receiving();
    const file = await fetchPicture(picture);
    if (done) await done();
    if (file) {
      file.sourceUrl = picture; // the picture's own address, as for a drag with its file
      return { files: [file], urls: [] };
    }
  }
  return { files: [], urls };
}

/** The library's progress sheet while a dropped picture is fetched (like an upload's: only when it takes a while). */
function receivingPicture() {
  const pr = lateProgress({ title: "u-title", bar: "u-bar", name: "u-name" }, 1, () => t("그림 받는 중…"));
  return async () => { if (await pr.done()) await new Promise((r) => setTimeout(r, 300)); }; // (it slides out first)
}

/** Add what was pasted or dropped to the library, into the view on screen. */
async function addFromClipboard(snap) {
  if (publicAddRefused()) return;
  const meta = uploadDefaults();
  const { files, urls } = await pastedContent(snap, receivingPicture);
  if (files.length) return uploadFiles(files, meta);
  if (!urls.length) return toast(t("클립보드에 붙여넣을 그림, 파일, 웹 주소가 없습니다"));
  if (NATIVE()) return appAddAddresses(urls, meta); // 5k-app.js
  // Web addresses become address-only items; a desktop downloads the pictures later.
  if (urls.length === 1) return importUrl(urls[0], "", "", meta);
  if (!(await confirmTemporaryAdd())) return;
  const ids = [];
  for (const u of urls) ids.push(await DS.addAddress(u, meta));
  await DS.reload();
  toast(t("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다"));
  setTimeout(() => openSavedSheet(ids, {}), 300);
}

document.addEventListener("paste", (e) => {
  if (DESK()) return; // the desktop reads the OS clipboard itself (Ctrl+V, 7-desktop.js)
  if (isTyping(e.target) || document.querySelector(".viewer, .mboard") || !canAddHere(false)) return;
  const snap = snapshot(e.clipboardData || new DataTransfer());
  e.preventDefault();
  addFromClipboard(snap).catch((err) => toast(err.message));
});

/** The paste button (phones and tablets without a keyboard, iOS and Android).
 * Reads the clipboard directly where the browser allows it: Chrome asks for
 * permission once, Safari shows its own small "Paste" bubble to tap. Where
 * that is refused or not supported, a box opens to long-press and paste into,
 * which works in every mobile browser. */
function pasteButton() {
  if (!canAddHere(false) || publicAddRefused()) return;
  pasteInto(addFromClipboard);
}
/** Read the clipboard (call inside the tap) and hand what it holds to `take`. */
function pasteInto(take) {
  if (!navigator.clipboard || !navigator.clipboard.read) return openPasteBox(take);
  // read() has to start inside the tap itself (Safari), so no await before it.
  navigator.clipboard.read().then(async (items) => {
    const snap = { files: [], html: "", text: "" };
    for (const it of items) {
      const pic = it.types.find((ty) => ty.startsWith("image/"));
      if (pic) { const b = await it.getType(pic); snap.files.push(new File([b], pastedName(b.type), { type: b.type })); }
      if (it.types.includes("text/html")) snap.html = await (await it.getType("text/html")).text();
      if (it.types.includes("text/plain")) snap.text = await (await it.getType("text/plain")).text();
      else if (it.types.includes("text/uri-list")) snap.text = await (await it.getType("text/uri-list")).text();
    }
    await take(snap);
  }, () => openPasteBox(take)).catch((e) => toast(e.message));
}

/** Fallback: a box to long-press → "Paste" (the system's own paste, always allowed). */
function openPasteBox(into = addFromClipboard) {
  const sh = openSheet(`<h3>${t("붙여넣기")}</h3>
    <p class="body-text">${t("아래 칸을 길게 눌러 '붙여넣기'를 고르세요")}</p>
    <div class="paste-box" id="paste-box" contenteditable="true" inputmode="none" data-ph="${esc(t("여기에 붙여넣기"))}"></div>`);
  const box = $("#paste-box", sh);
  let done = false;
  // The sheet closes first (history step), then the pictures are added.
  const take = (snap) => { if (done) return; done = true; closeTop(); setTimeout(() => Promise.resolve(into(snap)).catch((e) => toast(e.message)), 350); };
  box.addEventListener("paste", (e) => {
    e.preventDefault();
    e.stopPropagation();
    take(snapshot(e.clipboardData || new DataTransfer()));
  });
  // Some keyboards (e.g. a clipboard strip) insert text without a paste event.
  box.addEventListener("input", () => {
    const text = box.innerText || "";
    const img = box.querySelector("img[src^='http']");
    if (urlsIn(text).length || img) take({ text, html: img ? box.innerHTML : "" });
  });
  setTimeout(() => box.focus(), 300);
}

// Drag & drop from Explorer / Finder / another browser tab (desktop browsers, tablets).
let dragDepth = 0;
const dropHint = () => $("#drop-hint");
document.addEventListener("dragenter", (e) => {
  if (DESK()) return; // the shell hands drops over as paths (7-desktop.js)
  if (!e.dataTransfer || !canAddHere(true) || publicAddOff()) return; // a drop still says why (addFromClipboard)
  dragDepth++;
  if (dragDepth === 1 && dropHint()) { dropHint().textContent = S.view.startsWith("folder:") ? t("'{0}' 폴더에 추가", viewName()) : t("스크랩북에 추가"); dropHint().classList.add("on"); }
});
document.addEventListener("dragover", (e) => { if (DESK()) return; if (e.dataTransfer && canAddHere(true)) { e.preventDefault(); e.dataTransfer.dropEffect = "copy"; } });
document.addEventListener("dragleave", () => { if (DESK()) return; if (dragDepth > 0 && --dragDepth === 0 && dropHint()) dropHint().classList.remove("on"); });
document.addEventListener("drop", (e) => {
  if (DESK()) return;
  dragDepth = 0;
  if (dropHint()) dropHint().classList.remove("on");
  if (!e.dataTransfer || !canAddHere(false)) return;
  e.preventDefault();
  addFromClipboard(snapshot(e.dataTransfer)).catch((err) => toast(err.message));
});

// ---- Ctrl/⌘+C: one picture as PNG (what browsers allow), a bookmark as its address
async function asPng(blob) {
  if (blob.type === "image/png") return blob;
  const bmp = await createImageBitmap(blob, { imageOrientation: "from-image" });
  const c = document.createElement("canvas");
  c.width = bmp.width; c.height = bmp.height;
  c.getContext("2d").drawImage(bmp, 0, 0);
  if (bmp.close) bmp.close();
  return new Promise((res, rej) => c.toBlob((b) => (b ? res(b) : rej(new Error(t("그림을 바꾸지 못했습니다")))), "image/png"));
}

/** Copy one item. Must be called inside the key press / click (browsers require it). */
function copyItem(it) {
  if (!it) return;
  if (it.ext === "url" || !(it.mime || "").startsWith("image/") || ["heic", "heif", "tif", "tiff", "svg"].includes(it.ext)) {
    if (it.url && navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(it.url).then(() => toast(t("주소를 복사했습니다")), () => toast(t("복사하지 못했습니다")));
    } else toast(APP() ? t("그림만 복사할 수 있습니다") : t("웹에서는 그림만 복사할 수 있습니다"));
    return;
  }
  if (!navigator.clipboard || !navigator.clipboard.write || typeof ClipboardItem === "undefined") return toast(t("이 브라우저는 그림 복사를 지원하지 않습니다"));
  // The picture is still being decrypted: hand the browser a promise right away.
  const png = (NATIVE() ? appPicture(it) : originalBlob(it)).then(asPng); // the phone source's own copy (HWasmSource.copy)
  navigator.clipboard.write([new ClipboardItem({ "image/png": png })]).then(
    () => toast(t("'{0}'을(를) 복사했습니다", it.name)),
    (e) => toast(t("복사하지 못했습니다: {0}", e && e.message ? e.message : e)),
  );
}

const copyOneText = () => (APP() ? t("한 번에 한 장만 복사할 수 있습니다") : t("웹에서는 한 번에 한 장만 복사할 수 있습니다"));
/** The picture Ctrl/⌘+C applies to: the one in the large view, else a single selected one. */
function copyTarget() {
  const v = document.querySelector(".viewer");
  if (v && v.dataset.id) return entryOf(v.dataset.id);
  if (S.selecting && S.sel.size === 1) return entryOf([...S.sel][0]);
  if (S.selecting && S.sel.size > 1) { toast(copyOneText()); return null; }
  return null;
}

document.addEventListener("copy", (e) => {
  if (DESK()) return; // the desktop copies the files themselves (Ctrl+C, 7-desktop.js)
  if (isTyping(e.target) || String(window.getSelection() || "")) return;
  const it = copyTarget();
  if (!it) return;
  e.preventDefault();
  copyItem(it);
});
