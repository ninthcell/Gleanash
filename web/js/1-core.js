"use strict";
// ------------------------------------------------------------------ icons
// Line icons on a 24 grid, stroke 1.6, round caps. Every icon of the page is defined here, and each one has one meaning:
// a glyph that stands for two different things (back / close, undo / reload, delete / take off a board) gets two
// drawings. "New X" and "add to X" draw X with a plus (`folderPlus`). Signs inside text (badges, notices) are
// drawn with these too, never typed as characters (✂ ▶ ♪ ⚠ ✓ look different in each font and turn into emoji).
const P = {
  all: '<rect x="4" y="4" width="7" height="7" rx="2"/><rect x="13" y="4" width="7" height="7" rx="2"/><rect x="4" y="13" width="7" height="7" rx="2"/><rect x="13" y="13" width="7" height="7" rx="2"/>',
  search: '<circle cx="11" cy="11" r="6.5"/><path d="m16 16 4 4"/>',
  toc: '<path d="M9 6h11M9 12h11M9 18h11"/><path d="M4 6h.01M4 12h.01M4 18h.01" style="stroke-width:2.6"/>',
  menu: '<path d="M4 7h16M4 12h16M4 17h16"/>',
  more: '<path d="M6 12h.01M12 12h.01M18 12h.01" style="stroke-width:2.6"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  minus: '<path d="M5 12h14"/>',
  close: '<path d="m6.5 6.5 11 11m0-11-11 11"/>',
  // `back`: leave a screen for the one under it (the phone's viewer, a step of the start screen); `chev`: opens
  // something further (a row, a tree node). Moving through a history is `arrowLeft` / `arrowRight`; closing an
  // overlay on the desktop is `close`.
  back: '<path d="m14.5 6-6 6 6 6"/>',
  chev: '<path d="m9 6 6 6-6 6"/>',
  arrowLeft: '<path d="M19 12H5m0 0 6-6m-6 6 6 6"/>',
  arrowRight: '<path d="M5 12h14m0 0-6-6m6 6-6 6"/>',
  levelUp: '<path d="m5 9 4-4 4 4"/><path d="M9 5v9.5a4.5 4.5 0 0 0 4.5 4.5H19"/>',
  uncat: '<path d="M4 13h4l1.5 3h5L16 13h4M4 13l2.5-8h11L20 13v6H4z"/>',
  untag: '<path d="M4 12.5V5.5A1.5 1.5 0 0 1 5.5 4h7l7.5 7.5-8.5 8.5z"/><path d="m15 15 5 5m0-5-5 5"/>',
  clock: '<circle cx="12" cy="12" r="8"/><path d="M12 8v4l2.5 2"/>',
  shuffle: '<path d="M4 7h3c4 0 6 10 10 10h3M4 17h3c1.6 0 2.8-1.6 4-3.6M13 9.6C14.2 8.2 15.5 7 17 7h3"/><path d="m18 4 3 3-3 3M18 14l3 3-3 3"/>',
  tag: '<path d="M4 11.5V5.5A1.5 1.5 0 0 1 5.5 4h6l7.5 7.5-7.5 7.5z"/><circle cx="8.5" cy="8.5" r="1.2"/>',
  trash: '<path d="M5 7h14M9 7V5h6v2m-8 0 1 12h8l1-12"/>',
  folder: '<path d="M4 7.5A1.5 1.5 0 0 1 5.5 6H10l2 2h6.5A1.5 1.5 0 0 1 20 9.5v8a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z"/>',
  folderPlus: '<path d="M4 7.5A1.5 1.5 0 0 1 5.5 6H10l2 2h6.5A1.5 1.5 0 0 1 20 9.5v8a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z"/><path d="M12 11v5M9.5 13.5h5"/>',
  folderMinus: '<path d="M4 7.5A1.5 1.5 0 0 1 5.5 6H10l2 2h6.5A1.5 1.5 0 0 1 20 9.5v8a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z"/><path d="M9.5 13.5h5"/>',
  folderMove: '<path d="M4 7.5A1.5 1.5 0 0 1 5.5 6H10l2 2h6.5A1.5 1.5 0 0 1 20 9.5v8a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z"/><path d="M9 13.5h6m-2.5-2.5 2.5 2.5-2.5 2.5"/>',
  star: '<path d="M12 3.5l2.63 5.33 5.87.85-4.25 4.14 1 5.85L12 16.9l-5.25 2.77 1-5.85L3.5 9.68l5.87-.85z"/>',
  chat: '<path d="M5 6.5A1.5 1.5 0 0 1 6.5 5h11A1.5 1.5 0 0 1 19 6.5v8a1.5 1.5 0 0 1-1.5 1.5H11l-4 3.5V16h-.5A1.5 1.5 0 0 1 5 14.5z"/><path d="M9 10.5h.01M12 10.5h.01M15 10.5h.01"/>',
  info: '<circle cx="12" cy="12" r="8"/><path d="M12 11v5M12 8v.01"/>',
  // "Only on this device": a database cylinder crossed by a slash ("not stored elsewhere"); the slash leaves a gap in the
  // cylinder (a mask, one id per drawing: see `ico`). Not an upload arrow and not a cloud (the product has no cloud).
  onlyHere: '<mask id="ohm__ID__" maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24"><rect width="24" height="24" fill="#fff" stroke="none"/><path d="M3.5 3.5 20.5 20.5" stroke="#000" stroke-width="4.6"/></mask><g mask="url(#ohm__ID__)"><ellipse cx="12" cy="6" rx="7" ry="2.5"/><path d="M5 6v12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5V6M5 12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5"/></g><path d="M3.5 3.5 20.5 20.5"/>',
  // `share`: the system's share sheet only; opening in another app is `openExternal`.
  share: '<path d="M12 15V4m0 0-4 4m4-4 4 4M5 13v6h14v-6"/>',
  openExternal: '<path d="M13 5h6v6M19 5l-8 8"/><path d="M17 14v3.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 5 17.5v-9A1.5 1.5 0 0 1 6.5 7H10"/>',
  // `devices`: the device list; `connect`: joining or re-joining a scrapbook from another device.
  devices: '<path d="M13.5 16h-8A1.5 1.5 0 0 1 4 14.5v-8A1.5 1.5 0 0 1 5.5 5h11A1.5 1.5 0 0 1 18 6.5V9M7 19.5h6.5M9.5 16v3.5"/><rect x="15" y="11" width="6" height="9" rx="1.5"/>',
  connect: '<circle cx="6.5" cy="12" r="3.5"/><circle cx="17.5" cy="12" r="3.5"/><path d="M10 12h4"/>',
  desktop: '<rect x="3.5" y="4.5" width="17" height="11.5" rx="2"/><path d="M8.5 19.5h7M12 16v3.5"/>',
  phone: '<rect x="7" y="3.5" width="10" height="17" rx="2.5"/><path d="M11 17.5h2"/>',
  download: '<path d="M12 4v11m0 0-4-4m4 4 4-4M5 14v5h14v-5"/>',
  upload: '<path d="M12 19V8m0 0-4 4m4-4 4 4M5 5h14"/>',
  // `restore` (counter-clockwise): bring back, undo, reset. `refresh` (clockwise): load or compare again.
  // `history`: the recently deleted list.
  restore: '<path d="M5 12a7 7 0 1 0 2.2-5.1"/><path d="M5 4.5v4h4"/>',
  refresh: '<path d="M19 12a7 7 0 1 1-2.2-5.1"/><path d="M19 4.5v4h-4"/>',
  history: '<path d="M5 12a7 7 0 1 0 2.2-5.1"/><path d="M5 4.5v4h4"/><path d="M12 8.5V12l2.5 2"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>',
  check: '<path d="m5.5 12.5 4 4 9-9.5"/>',
  // `image`: pictures and files; looking at an entry (the viewer) is `eye`.
  image: '<rect x="4" y="5" width="16" height="14" rx="3"/><circle cx="9.5" cy="10" r="1.6"/><path d="m20 15.5-4.5-4.5L7 19"/>',
  eye: '<path d="M3 12s3.5-6 9-6 9 6 9 6-3.5 6-9 6-9-6-9-6z"/><circle cx="12" cy="12" r="2.6"/>',
  logout: '<path d="M14 5h3.5A1.5 1.5 0 0 1 19 6.5v11a1.5 1.5 0 0 1-1.5 1.5H14M10 16l-4-4 4-4M6 12h10"/>',
  edit: '<path d="M5 19h3.5L18 9.5 14.5 6 5 15.5z"/>',
  // `select`: start choosing entries; `selectAll`: choose every one.
  select: '<rect x="4" y="4" width="16" height="16" rx="4"/><path d="m8.5 12 2.5 2.5 4.5-5"/>',
  selectAll: '<rect x="8" y="8" width="12" height="12" rx="3"/><path d="M16 6A2 2 0 0 0 14 4H6.5A2.5 2.5 0 0 0 4 6.5V14a2 2 0 0 0 2 2"/><path d="m11 14 2 2 3.5-4"/>',
  // `remove`: take off (a board) without deleting; deleting is `trash`.
  remove: '<circle cx="12" cy="12" r="8"/><path d="M8.5 12h7"/>',
  // `lock`: something locked or to lock (a locked folder, an encrypted archive, the board's canvas); a password
  // to set, change or type is `key`.
  lock: '<rect x="6" y="11" width="12" height="9" rx="2.5"/><path d="M8.5 11V8a3.5 3.5 0 0 1 7 0v3"/>',
  unlock: '<rect x="6" y="11" width="12" height="9" rx="2.5"/><path d="M8.5 11V8a3.5 3.5 0 0 1 6.8-1.2"/>',
  key: '<circle cx="8" cy="15.5" r="3.5"/><path d="m10.5 13 8.5-8.5M16 7.5l2.5 2.5M13.5 10l2 2"/>',
  globe: '<circle cx="12" cy="12" r="8"/><path d="M4 12h16M12 4c2.2 2.4 3.3 5 3.3 8s-1.1 5.6-3.3 8c-2.2-2.4-3.3-5-3.3-8S9.8 6.4 12 4z"/>',
  copy: '<rect x="8" y="8" width="12" height="12" rx="2.5"/><path d="M16 8V6.5A2.5 2.5 0 0 0 13.5 4h-7A2.5 2.5 0 0 0 4 6.5v7A2.5 2.5 0 0 0 6.5 16H8"/>',
  paste: '<path d="M9 4h6v3H9z"/><path d="M15 5.5h1.5A2.5 2.5 0 0 1 19 8v10.5a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 18.5V8a2.5 2.5 0 0 1 2.5-2.5H9"/><path d="M12 10.5v6m-2.5-2.5 2.5 2.5 2.5-2.5"/>',
  // `sort`: an order (the board's "by name"); the view options (sort, size, what the cards show) are `sliders`.
  sort: '<path d="M5 8h14M8 12h8M10.5 16h3"/>',
  sliders: '<path d="M4 7.5h9M17 7.5h3M4 16.5h3M11 16.5h9"/><circle cx="15" cy="7.5" r="2"/><circle cx="9" cy="16.5" r="2"/>',
  filter: '<path d="M4.5 5.5h15l-5.75 7v5.25l-3.5 1.75v-7z"/>',
  gear: '<path d="M17.82 10.56 20.04 10.37 20.04 13.63 17.82 13.44 17.14 15.1 18.83 16.53 16.53 18.83 15.1 17.14 13.44 17.82 13.63 20.04 10.37 20.04 10.56 17.82 8.9 17.14 7.47 18.83 5.17 16.53 6.86 15.1 6.18 13.44 3.96 13.63 3.96 10.37 6.18 10.56 6.86 8.9 5.17 7.47 7.47 5.17 8.9 6.86 10.56 6.18 10.37 3.96 13.63 3.96 13.44 6.18 15.1 6.86 16.53 5.17 18.83 7.47 17.14 8.9z"/><circle cx="12" cy="12" r="2.6"/>',
  // The theme and black-and-white: one half filled.
  contrast: '<circle cx="12" cy="12" r="7.5"/><path d="M12 4.5v15a7.5 7.5 0 0 0 0-15z" style="fill:currentColor"/>',
  alert: '<path d="M12 4.5 20 19H4z"/><path d="M12 10v4M12 16.5v.01"/>',
  qr: '<rect x="4" y="4" width="6" height="6" rx="1.5"/><rect x="14" y="4" width="6" height="6" rx="1.5"/><rect x="4" y="14" width="6" height="6" rx="1.5"/><path d="M14 14h2v2M20 14v.01M18 18h2v2M14 20h.01M16 18v2"/>',
  play: '<path d="M8.5 5.5v13l10-6.5z" style="fill:currentColor"/>',
  pause: '<path d="M8.5 6v12M15.5 6v12" style="stroke-width:3"/>',
  volume: '<path d="M5 9.5h3l4-3.5v12l-4-3.5H5z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"/>',
  volumeOff: '<path d="M5 9.5h3l4-3.5v12l-4-3.5H5z"/><path d="m16 9.5 5 5m0-5-5 5"/>',
  expand: '<path d="M5 9V5h4M19 9V5h-4M5 15v4h4M19 15v4h-4"/>',
  shrink: '<path d="M9 5v4H5M15 5v4h4M9 19v-4H5M15 19v-4h4"/>',
  // `expand` / `shrink`: full screen; `fit`: zoom the board to what is there or chosen.
  fit: '<path d="M4 8.5v-3A1.5 1.5 0 0 1 5.5 4h3M15.5 4h3A1.5 1.5 0 0 1 20 5.5v3M20 15.5v3a1.5 1.5 0 0 1-1.5 1.5h-3M8.5 20h-3A1.5 1.5 0 0 1 4 18.5v-3"/><rect x="8.5" y="8.5" width="7" height="7" rx="1.5"/>',
  loop: '<path d="M5 11V9.5A2.5 2.5 0 0 1 7.5 7H18m0 0-2.5-2.5M18 7l-2.5 2.5M19 13v1.5a2.5 2.5 0 0 1-2.5 2.5H6m0 0 2.5 2.5M6 17l2.5-2.5"/>',
  clip: '<circle cx="7" cy="7" r="2.5"/><circle cx="7" cy="17" r="2.5"/><path d="M9 8.6 20 18M9 15.4 20 6"/>',
  camera: '<path d="M6 7.5h2.2L9.8 5h4.4l1.6 2.5H18a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V9.5a2 2 0 0 1 2-2z"/><circle cx="12" cy="13" r="3.2"/>',
  music: '<path d="M9 17.5V6l10-2v11.5"/><circle cx="6.5" cy="17.5" r="2.5"/><circle cx="16.5" cy="15.5" r="2.5"/>',
  board: '<rect x="4" y="4" width="9" height="11" rx="2"/><rect x="15" y="4" width="5" height="6" rx="1.5"/><rect x="15" y="12" width="5" height="8" rx="1.5"/><rect x="4" y="17" width="9" height="3" rx="1.2"/>',
  undo: '<path d="m8.5 5-4 4 4 4"/><path d="M4.5 9H14a5 5 0 0 1 0 10h-3"/>',
  redo: '<path d="m15.5 5 4 4-4 4"/><path d="M19.5 9H10a5 5 0 0 0 0 10h3"/>',
  toFront: '<rect x="9" y="9" width="11" height="11" rx="2.5" style="fill:currentColor"/><path d="M15 6V5.5A1.5 1.5 0 0 0 13.5 4h-8A1.5 1.5 0 0 0 4 5.5v8A1.5 1.5 0 0 0 5.5 15H6"/>',
  toBack: '<rect x="9" y="9" width="11" height="11" rx="2.5"/><path d="M15 6V5.5A1.5 1.5 0 0 0 13.5 4h-8A1.5 1.5 0 0 0 4 5.5v8A1.5 1.5 0 0 0 5.5 15H6V9.5A3.5 3.5 0 0 1 9.5 6z" style="fill:currentColor"/>',
  crop: '<path d="M6 3v13a2 2 0 0 0 2 2h13M3 6h13a2 2 0 0 1 2 2v13"/>',
  flipH: '<path d="M12 4v16" stroke-dasharray="2.5 3"/><path d="M8.5 8 4 16h4.5z" style="fill:currentColor"/><path d="M15.5 8 20 16h-4.5z"/>',
  flipV: '<path d="M4 12h16" stroke-dasharray="2.5 3"/><path d="M8 8.5 16 4v4.5z" style="fill:currentColor"/><path d="M8 15.5 16 20v-4.5z"/>',
  alignLeft: '<path d="M4 4v16"/><rect x="7" y="6" width="13" height="4.5" rx="1.5"/><rect x="7" y="13.5" width="8" height="4.5" rx="1.5"/>',
  alignRight: '<path d="M20 4v16"/><rect x="4" y="6" width="13" height="4.5" rx="1.5"/><rect x="9" y="13.5" width="8" height="4.5" rx="1.5"/>',
  alignTop: '<path d="M4 4h16"/><rect x="6" y="7" width="4.5" height="13" rx="1.5"/><rect x="13.5" y="7" width="4.5" height="8" rx="1.5"/>',
  alignBottom: '<path d="M4 20h16"/><rect x="6" y="4" width="4.5" height="13" rx="1.5"/><rect x="13.5" y="9" width="4.5" height="8" rx="1.5"/>',
  stack: '<rect x="8" y="8" width="12" height="12" rx="2.5"/><path d="M6 16a2 2 0 0 1-1-1.8V6.5A1.5 1.5 0 0 1 6.5 5h7.7A2 2 0 0 1 16 6"/>',
  lineRow: '<rect x="3.5" y="8" width="4.5" height="8" rx="1.5"/><rect x="9.75" y="8" width="4.5" height="8" rx="1.5"/><rect x="16" y="8" width="4.5" height="8" rx="1.5"/>',
  lineColumn: '<rect x="8" y="3.5" width="8" height="4.5" rx="1.5"/><rect x="8" y="9.75" width="8" height="4.5" rx="1.5"/><rect x="8" y="16" width="8" height="4.5" rx="1.5"/>',
  arrange: '<rect x="4" y="4" width="10" height="7" rx="2"/><rect x="16" y="4" width="4" height="7" rx="1.5"/><rect x="4" y="13" width="6" height="7" rx="2"/><rect x="12" y="13" width="8" height="7" rx="2"/>',
  group: '<path d="M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16"/><rect x="7.5" y="7.5" width="6" height="6" rx="1.5"/><rect x="10.5" y="10.5" width="6" height="6" rx="1.5"/>',
  ungroup: '<rect x="4" y="4" width="9" height="9" rx="2"/><rect x="11" y="11" width="9" height="9" rx="2" stroke-dasharray="3 3"/>',
  textAdd: '<path d="M5.5 7.5V5h13v2.5M12 5v14M9 19h6"/>',
  // The desktop window and its settings.
  side: '<rect x="4" y="5" width="16" height="14" rx="3"/><path d="M9.5 5v14"/>',
  pin: '<path d="M9 4h6l-1 5 3 3v1.5H7V12l3-3z"/><path d="M12 13.5V20"/>',
  through: '<path d="M7 4.5v12l3.2-2.8 2 5 2.4-1-2-4.9h4.4z"/><path d="M18 4.5h2m-2 4h2" />',
  merge: '<path d="M7 4v5a5 5 0 0 0 5 5h0a5 5 0 0 1 5 5v1M17 4v5a5 5 0 0 1-2 4"/>',
  backup: '<rect x="4" y="5" width="16" height="4.5" rx="1.5"/><path d="M5.5 9.5v9h13v-9M10 13.5h4"/>',
};
let icoSeq = 0;
const ico = (n) => `<svg viewBox="0 0 24 24" aria-hidden="true" data-i="${n}">${(P[n] || "").replace(/__ID__/g, () => ++icoSeq)}</svg>`; // (`__ID__`: an id that must differ in each drawing; `data-i`: which icon, for the tests)
/**
 * The "only on this device" icon inside a sentence: a text carries `ONLY_HERE_MARK` where the icon goes
 * (the text is then written like any other, with the mark as its argument); `withIcon(text)` is that text as HTML (escaped), the mark drawn.
 * A person can then match the words with the sign on the cards.
 */
const ONLY_HERE_MARK = "\uE000";
const onlyHereIcon = () => `<span class="oh-ic" role="img" aria-label="${esc(t("이 기기에만 있음"))}">${ico("onlyHere")}</span>`;
const withIcon = (text) => esc(text).split(ONLY_HERE_MARK).join(onlyHereIcon());
/**
 * An original whose sealed file is over 4 GiB (the sync engine's `MAX_ORIGINAL`) is refused by every other device: it stays
 * only on the device that added it. `size`: the plain file's size, as items and `File`s carry it.
 */
const SEND_MAX = 4 * 2 ** 30;
const tooBigToSend = (size) => size > 0 && HCrypto.sealedLength(size) > SEND_MAX;
const tooBigText = () => t("4GiB가 넘어 다른 기기로 보낼 수 없음");
/** First letter of a name (device avatars). */
const initial = (s) => { const c = [...String(s || "?").trim()][0] || "?"; return c.toUpperCase(); };

/**
 * Put a value on the clipboard and say so: an address, a path, an id shown in
 * full in a row. `btn`: its icon turns into a check for a moment. Clipboard
 * access can be refused (an insecure context): the toast then says so.
 */
function copyText(text, btn) {
  const v = String(text == null ? "" : text).trim();
  if (!v) return;
  const done = () => { toast(t("복사했습니다")); if (btn) copied(btn); };
  const fail = () => toast(t("복사하지 못했습니다"), "err");
  try { navigator.clipboard.writeText(v).then(done, fail); } catch (_) { fail(); }
}
/** The copy button shows a check for a moment (the value went to the clipboard). */
function copied(btn) {
  if (btn._copyTimer) return;
  btn._copyIcon = btn.innerHTML;
  btn.innerHTML = ico("check");
  btn.classList.add("done");
  btn._copyTimer = setTimeout(() => {
    btn.innerHTML = btn._copyIcon;
    btn.classList.remove("done");
    btn._copyTimer = 0;
  }, 1400);
}

// ------------------------------------------------------------------ theme: system (default), light or dark; stored per device
// The OS status bar above the app (Chrome on Android, standalone) is painted
// with theme-color, so it must be the colour of the page's top edge or the
// seam shows: --bg-0, the first stop of the window gradient (style.css §3).
// The full-screen viewer covers that edge in --viewer-bg.
const THEME_COLORS = { light: "#eef0f2", dark: "#3a3b3e" };
const VIEWER_THEME_COLORS = { light: "#14161a", dark: "#111214" };
let themeColorViewer = false;
const themeChoice = () => { try { return localStorage.getItem("theme") || "system"; } catch (_) { return "system"; } };
const darkQuery = window.matchMedia ? matchMedia("(prefers-color-scheme: dark)") : null;
const themeNow = () => { const c = themeChoice(); return c === "system" ? (darkQuery && darkQuery.matches ? "dark" : "light") : c; };
function applyTheme() {
  const c = themeChoice(), root = document.documentElement;
  if (c === "light" || c === "dark") root.dataset.theme = c; else delete root.dataset.theme;
  // The browser chrome follows: both media variants carry the manual choice when there is one.
  const colors = themeColorViewer ? VIEWER_THEME_COLORS : THEME_COLORS;
  document.querySelectorAll('meta[name="theme-color"]').forEach((m) => {
    const want = c === "system" ? (m.media.includes("dark") ? "dark" : "light") : c;
    m.content = colors[want];
  });
}
/** The viewer covers the window: the status bar takes the viewer's black too. */
function setThemeColorViewer(on) { themeColorViewer = on; applyTheme(); }
function setTheme(c) { try { localStorage.setItem("theme", c); } catch (_) { /* private mode */ } applyTheme(); }
applyTheme();
if (darkQuery && darkQuery.addEventListener) darkQuery.addEventListener("change", applyTheme);

// ------------------------------------------------------------------ the platform
// The Tauri shells name theirs (`window.__GLEANASH_SHELL__.platform`, set before
// this script); in a browser the user agent decides. The phone's drawer is the
// same on all of them.
const SHELL_PLATFORM = (() => {
  const sh = window.__GLEANASH_SHELL__;
  if (sh && sh.platform) return String(sh.platform);
  const ua = navigator.userAgent || "";
  if (/iPhone|iPad|iPod/.test(ua) || (navigator.platform === "MacIntel" && (navigator.maxTouchPoints || 0) > 1)) return "ios";
  if (/Android/i.test(ua)) return "android";
  return "web";
})();
// An installed iOS app keeps its top buttons below the blur the system draws
// over the top of the screen (style.css, html.ios-app).
// A Safari tab, Android and the desktop window keep their own chrome; in the iPhone app the blur ends with the safe area.
if (SHELL_PLATFORM === "ios" && (navigator.standalone === true ||
  !!(window.matchMedia && matchMedia("(display-mode: standalone)").matches))) document.documentElement.classList.add("ios-app");
const $ = (sel, el = document) => el.querySelector(sel);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
/** A folder's colour as a style attribute; nothing unless it is `#rrggbb` (the core's `safe_color`). */
const folderColorStyle = (c) => (/^#[0-9a-f]{6}$/i.test(c || "") ? `style="color:${c}"` : "");
const fmtSize = (n) => n < 1024 ? n + " B" : n < 1048576 ? (n / 1024).toFixed(1) + " KB" : n < 1073741824 ? (n / 1048576).toFixed(1) + " MB" : (n / 1073741824).toFixed(2) + " GB";
const fmtDate = (ms) => { const d = new Date(ms); const p = (x) => String(x).padStart(2, "0"); return `${d.getFullYear()}/${p(d.getMonth() + 1)}/${p(d.getDate())} ${d.getHours()}:${p(d.getMinutes())}`; };
const hex = (c) => "#" + c.map((x) => x.toString(16).padStart(2, "0")).join("");
const cleanTag = (t) => t.trim().replace(/^#+/, "").trim().split(/\s+/).join(" ");
const isVideo = (it) => (it.mime || "").startsWith("video/");
/** Audio (mp3, wav, ogg ...): played in the viewer with the same bar and loop as a video. */
const isAudio = (it) => (it.mime || "").startsWith("audio/");
/** A PDF document: its card and board element show the first page's preview and a PDF badge. */
const isPdf = (it) => (it.mime || "") === "application/pdf";
/** Has a timeline: the viewer shows it with the player bar. */
const isMedia = (it) => isVideo(it) || isAudio(it);
/** Video types by file extension (shared/src/lib.rs mime_for_ext): a browser gives some of these files
 *  an empty type, or none of its own (a Windows machine without a codec pack names no .mkv, .avi, .wmv). */
const VIDEO_MIME = { mp4: "video/mp4", m4v: "video/mp4", webm: "video/webm", mov: "video/quicktime", mkv: "video/x-matroska", avi: "video/x-msvideo", wmv: "video/x-ms-wmv", asf: "video/x-ms-asf", flv: "video/x-flv", mpg: "video/mpeg", mpeg: "video/mpeg", "3gp": "video/3gpp", "3g2": "video/3gpp2", ogv: "video/ogg", mts: "video/mp2t", m2ts: "video/mp2t" };
/** Audio types by file extension (shared/src/lib.rs mime_for_ext): the same, for a browser that names none. */
const AUDIO_MIME = { mp3: "audio/mpeg", wav: "audio/wav", ogg: "audio/ogg", oga: "audio/ogg", opus: "audio/ogg", m4a: "audio/mp4", aac: "audio/aac", flac: "audio/flac", wma: "audio/x-ms-wma" };
/** A File's type: the browser's when it gave a specific one, else a video or audio type from the name's extension, else "". */
function fileType(file) {
  const t = file.type || "";
  if (t && t !== "application/octet-stream") return t;
  const m = /.([a-z0-9]{2,4})$/i.exec(file.name || "");
  return (m && (VIDEO_MIME[m[1].toLowerCase()] || AUDIO_MIME[m[1].toLowerCase()])) || t;
}
/** The name of a file or folder in the form a person types it: macOS takes the letters apart ("é" is an "e" and an accent,
 *  "글" its three jamo), and typing such a name finds nothing. What macOS leaves alone stays (src/names.rs `composed`). */
const composedName = (s) => String(s || "").replace(/[^\u2000-\u2FFF\uF900-\uFAFF\u{2F800}-\u{2FAFF}]+/gu, (run) => run.normalize("NFC"));

// ------------------------------------------------------------------ link addresses
// The twin of core/src/embedlink.rs: the same rules and results; web/tests/embed_links.json tests both.
// The address is split by hand, not with `new URL`, which rewrites backslashes, percent escapes and host names.
/** An address the app may open: `http://` or `https://`, no space or control character, at most 2,000 characters.
 *  Only such an address is opened or made a link: an item's `url` is a field any device of the library can write. */
function webUrl(u) {
  return typeof u === "string" && /^https?:\/\//.test(u) && !/[\s\p{Cc}]/u.test(u) && [...u].length <= 2000;
}
/** A link item or an address-only entry: it has no original, the web page at `url` is the content. */
const isLink = (it) => it.ext === "url";
/** A host must be one of these exactly (ASCII case aside): a port, a `user@` or a `\` in it matches nothing. */
const YOUTUBE_HOSTS = ["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com"];
const BILIBILI_HOSTS = ["bilibili.com", "www.bilibili.com", "m.bilibili.com"];
const VIMEO_HOSTS = ["vimeo.com", "www.vimeo.com"];
const X_HOSTS = ["x.com", "www.x.com", "mobile.x.com", "twitter.com", "www.twitter.com", "mobile.twitter.com"];
/** A start time: `90`, `90s`, `1m30s`, `1h2m3s` (`90.5`: whole seconds); anything else is 0. */
function startSeconds(v) {
  const m = /^(?:(\d{1,6})h)?(?:(\d{1,6})m)?(?:(\d{1,6})(?:s|\.\d*)?)?$/.exec(v || "");
  return m ? +(m[1] || 0) * 3600 + +(m[2] || 0) * 60 + +(m[3] || 0) : 0;
}
/**
 * A video or post address with an official embed: {site, id, start, page, embed, canonical, shorts?}, or null.
 * `page` is the part number of a Bilibili video (1 elsewhere). `embed` is built from the checked id and numbers
 * only; the given address never goes into it. `canonical` names the content (the start time is not part of it).
 */
function embedLink(u) {
  if (!webUrl(u)) return null;
  const [, authority, path, search, fragment] = /^https?:\/\/([^/?#]*)([^?#]*)(?:\?([^#]*))?(?:#(.*))?/.exec(u);
  const host = authority.replace(/[A-Z]+/g, (s) => s.toLowerCase());
  const seg = path.split("/").slice(1);
  if (seg.length && seg[seg.length - 1] === "") seg.pop();
  /** The first `name=` of the query, as written (null: none). */
  const first = (part) => (name) => {
    const p = (part || "").split("&").find((x) => x.startsWith(name + "="));
    return p === undefined ? null : p.slice(name.length + 1);
  };
  const query = first(search);
  /** The same in the fragment (Vimeo's start time is `#t=`). */
  const hashPart = first(fragment);

  if (host === "youtu.be" || YOUTUBE_HOSTS.includes(host)) {
    let id = "", shorts = false;
    if (host === "youtu.be") { if (seg.length === 1) id = seg[0]; }
    else if (seg.length === 1 && seg[0] === "watch") id = query("v") || "";
    else if (seg.length === 2 && ["shorts", "live", "embed"].includes(seg[0])) { id = seg[1]; shorts = seg[0] === "shorts"; }
    // `videoseries` (a playlist) and `live_stream` (a channel) are 11 characters but name no video.
    if (!/^[A-Za-z0-9_-]{11}$/.test(id) || id === "videoseries" || id === "live_stream") return null;
    const start = startSeconds(query("t") ?? query("start"));
    const embed = `https://www.youtube-nocookie.com/embed/${id}?${start ? `start=${start}&` : ""}playsinline=1&rel=0`;
    return { site: "youtube", id, start, page: 1, embed, canonical: `youtube:${id}`, ...(shorts ? { shorts } : {}) };
  }
  if (BILIBILI_HOSTS.includes(host)) {
    const id = seg.length === 2 && seg[0] === "video" ? seg[1] : "";
    if (!/^(BV[0-9A-Za-z]{10}|av\d+)$/.test(id)) return null;
    const p = query("p") || "";
    const page = (/^\d{1,6}$/.test(p) && +p) || 1;
    const start = startSeconds(query("t"));
    const video = id.startsWith("av") ? `aid=${id.slice(2)}` : `bvid=${id}`;
    const embed = `https://player.bilibili.com/player.html?${video}&p=${page}&t=${start}&high_quality=1&autoplay=0`;
    return { site: "bilibili", id, start, page, embed, canonical: `bilibili:${id}:${page}` };
  }
  if (host === "player.vimeo.com" || VIMEO_HOSTS.includes(host)) {
    // An unlisted video needs its key (`h`) as well as its number.
    const n = seg.length, num = (s) => /^\d+$/.test(s);
    let id = "", key = null;
    if (host === "player.vimeo.com") { if (n === 2 && seg[0] === "video") { id = seg[1]; key = query("h"); } }
    else if (n === 1) id = seg[0];
    else if (n === 2 && num(seg[0])) { id = seg[0]; key = seg[1]; }
    else if (n === 3 && seg[0] === "channels" && seg[1]) id = seg[2];
    else if (n === 4 && seg[1] && ((seg[0] === "groups" && seg[2] === "videos") || ((seg[0] === "showcase" || seg[0] === "album") && seg[2] === "video"))) id = seg[3];
    if (!/^\d{1,20}$/.test(id) || (key !== null && !/^[0-9a-f]{1,20}$/.test(key))) return null;
    const start = startSeconds(hashPart("t"));
    const embed = `https://player.vimeo.com/video/${id}?${key !== null ? `h=${key}&` : ""}dnt=1${start ? `#t=${start}s` : ""}`;
    return { site: "vimeo", id, start, page: 1, embed, canonical: `vimeo:${id}` };
  }
  if (X_HOSTS.includes(host)) {
    // <user>/status/<id>, and after it nothing or one photo / video of the post.
    const tail = seg.length === 3 || (seg.length === 5 && (seg[3] === "photo" || seg[3] === "video") && /^\d+$/.test(seg[4]));
    const id = tail && seg[0] && seg[1] === "status" ? seg[2] : "";
    if (!/^\d{1,20}$/.test(id)) return null;
    // The viewer adds the theme and the language.
    return { site: "x", id, start: 0, page: 1, embed: `https://platform.twitter.com/embed/Tweet.html?id=${id}&dnt=true`, canonical: `x:${id}` };
  }
  return null;
}
/**
 * `embedLink` where this app can show the player (▶), else null. The Mac and iPhone apps cannot show YouTube's: a frame in a page
 * of `tauri://localhost` sends no Referer, and without one YouTube refuses to play (error 153). Its items open in the browser.
 */
function playableLink(u) {
  const e = embedLink(u);
  return e && APPLE_APP && e.site === "youtube" ? null : e;
}

// ------------------------------------------------------------------ opening an original with the default app
// The twin of `OPENABLE_EXTS` and `openable` (src/backend.rs; a test there keeps the lists equal): the desktop hands
// only these to the default app. Anything else (a program, script, shortcut, page, macro document, ...) would be run,
// not opened; it goes out with "export". The backend refuses the rest whatever the page shows.
const OPENABLE_EXTS = new Set([
  "jpg", "jpeg", "jpe", "jfif", "png", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif", "jxl", "ico", "psd",
  "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2",
  "mp4", "m4v", "mov", "avi", "mkv", "webm", "wmv", "mpg", "mpeg", "m2ts", "mts", "3gp", "ogv",
  "mp3", "wav", "flac", "aac", "m4a", "ogg", "oga", "opus", "wma", "aif", "aiff",
  "pdf", "txt", "md", "docx", "xlsx", "pptx", "odt", "ods", "odp",
]);
/** May "open with the default app" be offered for `it`? An address item opens its web address; a clip opens its original (a video or audio file). */
function openableItem(it) {
  if (!it) return false;
  if (it.ext === "url" || it.clip) return true;
  const e = String(it.ext || "").replace(/[^A-Za-z0-9]/g, "").slice(0, 10).toLowerCase();
  return OPENABLE_EXTS.has(e);
}

// ------------------------------------------------------------------ state
/** The shapes of the filter (listing::ShapeFilter). */
const SHAPES = ["landscape", "portrait", "square", "panorama"];
// (Declared before S: `loadFilters` reads them while S is being made.)
/** The kinds the filter popover offers (listing::KindFilter; "" = every kind). */
const KINDS = ["image", "video", "audio", "link", "board"];
/** The date filter's modes (listing::DateFilter::by). Declared before S too: `loadFilters` reads it while S is being made. */
const DATE_BYS = ["added", "modified", "taken"];

// ------------------------------------------------------------------ the colour filter's colour space and rule
// listing.rs's twin. "OkHsv" here: h = OKLCH hue in degrees, s = chroma / the chroma of
// the hue's cusp, v = OKLab L (s and v 0..1). Not Ottosson's Okhsv: v is L itself.
/** The default half-widths: hue in degrees, saturation and value in percent. */
const COLOR_RANGES = { dh: 30, ds: 35, dv: 35 };
/** Less OKLab chroma than this: no hue for the filter (grey, white, black). */
const GREY_CHROMA = 0.02;
/** The share of the picture (percent) that must be inside the ranges. */
const COLOR_COVERAGE_MIN = 20;
/** The weights of a palette without recorded shares, by rank (the palette is stored most-used first). */
const RANK_WEIGHTS = [40, 22, 15, 10, 8, 5];
const srgbLinear = (c) => (c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));
const srgbGamma = (c) => (c <= 0.0031308 ? c * 12.92 : 1.055 * Math.pow(c, 1 / 2.4) - 0.055);
/** Linear sRGB (0..1) to OKLab [L, a, b] (Björn Ottosson's matrices). */
function linearToOklab(r, g, b) {
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s];
}
/** OKLab to linear sRGB; channels outside 0..1 are outside the sRGB gamut. */
function oklabToLinear(L, a, b) {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s];
}
/** Linear sRGB to OKLCH {L, C, h} (h in degrees 0..360). */
function linearToOklch(r, g, b) {
  const [L, a, bb] = linearToOklab(r, g, b);
  return { L, C: Math.hypot(a, bb), h: ((Math.atan2(bb, a) * 180) / Math.PI + 360) % 360 };
}
let okCuspTable = null; // (declared before S, like the rest: `loadFilters` gets here while S is being made)
/**
 * The cusp of an OKLCH hue: {L, C} of the most colourful sRGB colour of that hue. Every cusp is a pure HSV colour
 * (s = v = 1), so the table is the HSV ring walked in 0.1° steps, sorted by OKLCH hue, and interpolated (listing::ok_cusp).
 * Next to pure blue the OKLCH hue turns back for a few degrees of the ring: those less colourful points are left out
 * (walking the ring downwards, a point is kept only if its hue is below the last one kept).
 */
function okCusp(h) {
  if (!okCuspTable) {
    const ring = Array.from({ length: 3600 }, (_, k) => {
      const x = k / 10 / 60, i = Math.floor(x), f = x - i;
      const rgb = [[1, f, 0], [1 - f, 1, 0], [0, 1, f], [0, 1 - f, 1], [f, 0, 1], [1, 0, 1 - f]][i];
      return linearToOklch(...rgb.map(srgbLinear));
    });
    const red = ring[0].h;
    let last = 360;
    okCuspTable = ring.reverse().filter((e) => {
      const fromRed = (e.h - red + 360) % 360, keep = fromRed < last;
      if (keep) last = fromRed;
      return keep;
    }).sort((a, b) => a.h - b.h);
  }
  const t = okCuspTable, n = t.length;
  h = ((h % 360) + 360) % 360;
  let i = 0, end = n; // i: the first entry with a hue above h
  while (i < end) { const mid = (i + end) >> 1; if (t[mid].h <= h) i = mid + 1; else end = mid; }
  const lo = t[(i + n - 1) % n], hi = t[i % n], span = (hi.h - lo.h + 360) % 360;
  const f = span > 0 ? ((h - lo.h + 360) % 360) / span : 0;
  return { L: lo.L + (hi.L - lo.L) * f, C: lo.C + (hi.C - lo.C) * f };
}
/**
 * [r, g, b] (0..255) to {h, s, v, c}: c is the OKLab chroma (for GREY_CHROMA). A grey (r = g = b) has no hue: `h0`.
 */
function rgbToOkHsv(rgb, h0 = 0) {
  const x = linearToOklch(...rgb.map((v) => srgbLinear(v / 255)));
  const grey = rgb[0] === rgb[1] && rgb[1] === rgb[2];
  return { h: grey ? h0 : x.h, s: Math.min(1, x.C / okCusp(x.h).C), v: Math.max(0, Math.min(1, x.L)), c: x.C };
}
/** (h, s, v) to [r, g, b] in 0..1. Outside the sRGB gamut the lightness is kept and the chroma reduced. */
function okHsvToRgbF(h, s, v) {
  const rad = (h * Math.PI) / 180, cos = Math.cos(rad), sin = Math.sin(rad);
  // 0.001 (linear light) over an edge is clipped, not pulled in: near blue (hue 264°) red dips that far below 0 and comes
  // back, and a strict test would give every saturation above about 0.9 the same colour.
  const at = (C) => oklabToLinear(v, C * cos, C * sin), inside = (rgb) => rgb.every((x) => x >= -0.001 && x <= 1.001);
  const C = s * okCusp(h).C;
  let rgb = at(C);
  if (!inside(rgb)) {
    let lo = 0, hi = C;
    for (let i = 0; i < 20; i++) { const mid = (lo + hi) / 2; if (inside(at(mid))) lo = mid; else hi = mid; }
    rgb = at(lo);
  }
  return rgb.map((x) => srgbGamma(Math.max(0, Math.min(1, x))));
}
/** The same in whole numbers 0..255. */
const okHsvToRgb = (h, s, v) => okHsvToRgbF(h, s, v).map((x) => Math.round(x * 255));
/** The distance of two hues round the circle, 0..180. */
const hueDistance = (a, b) => { const d = (((a - b) % 360) + 360) % 360; return Math.min(d, 360 - d); };
// One axis of the rule each (for the judging and for drawing the ranges). `color`: the filter value; h in degrees, c the
// OKLab chroma, s and v 0..1. An axis at its maximum takes everything; a grey passes the hue only then.
const hueInRange = (color, h, c) => color.dh >= 180 || (c >= GREY_CHROMA && hueDistance(h, color.h) <= color.dh);
const satInRange = (color, s) => color.ds >= 100 || Math.abs(s - color.s / 100) <= color.ds / 100;
const valInRange = (color, v) => color.dv >= 100 || Math.abs(v - color.v / 100) <= color.dv / 100;
/** Whether one colour [r, g, b] is inside the three ranges (listing::ColorFilter::in_range). */
function colorInRange(color, rgb) {
  const x = rgbToOkHsv(rgb);
  return hueInRange(color, x.h, x.c) && satInRange(color, x.s) && valInRange(color, x.v);
}
/**
 * The share (percent, summing to 100) of each colour of `palette` in the RGBA bytes `px`, for a record's `palette_w`
 * (demo::palette_weights): every pixel with alpha >= 128 goes to the nearest colour (RGB L1; the first of equals);
 * rounding by largest remainder (down, then one more to the largest remainders, the first of equals).
 */
function paletteWeights(px, palette) {
  const count = palette.map(() => 0);
  let n = 0;
  for (let i = 0; i < px.length && palette.length; i += 4) {
    if (px[i + 3] < 128) continue;
    let best = 0, near = Infinity;
    palette.forEach((p, k) => {
      const d = Math.abs(p[0] - px[i]) + Math.abs(p[1] - px[i + 1]) + Math.abs(p[2] - px[i + 2]);
      if (d < near) { near = d; best = k; }
    });
    count[best]++; n++;
  }
  if (!n) return [];
  const out = count.map((c) => Math.floor((c * 100) / n));
  const left = 100 - out.reduce((a, b) => a + b, 0);
  const order = count.map((_, k) => k).sort((a, b) => ((count[b] * 100) % n) - ((count[a] * 100) % n) || a - b);
  for (let i = 0; i < left; i++) out[order[i]]++;
  return out;
}
/**
 * The rule of listing::ColorFilter::matches: the palette colours inside the ranges weigh at least COLOR_COVERAGE_MIN
 * percent of the palette. `weights`: the recorded share of each colour (`palette_w`); without them (none, another
 * length than the palette, all zero) the weights go by rank. An empty palette never matches. `color`: a value from `cleanColor`.
 */
function colorMatches(color, palette, weights) {
  const p = palette || [], w = weights && weights.length === p.length && weights.some((x) => x > 0) ? weights : RANK_WEIGHTS;
  let inside = 0, total = 0;
  for (let i = 0; i < p.length; i++) {
    const wi = w[i] || 0;
    total += wi;
    if (wi && colorInRange(color, p[i])) inside += wi;
  }
  return total > 0 && inside * 100 >= COLOR_COVERAGE_MIN * total;
}
// The order of the list: a field and a direction, chosen apart (the view button's menu).
const SORT_FIELDS = ["added", "name", "size", "star", "modified", "pixels", "taken"];
/** The field of a remembered or asked order ("old", the former "oldest added", is the date added). */
const sortField = (k) => (SORT_FIELDS.includes(k) ? k : "added");
/**
 * The direction of an order: `dir` ("asc" | "desc") when there is one, else the field's own default
 * (A to Z for the name, largest or newest first for the rest; "old" is the date added ascending).
 */
const sortDesc = (k, dir) => (dir === "asc" ? false : dir === "desc" ? true : k !== "name" && k !== "old");
const S = {
  lib: null,
  view: localStorage.getItem("view") || "all",
  search: "",
  searchOpen: false,
  sort: sortField(localStorage.getItem("sort")),
  desc: sortDesc(localStorage.getItem("sort"), localStorage.getItem("sortDir")),
  size: +(localStorage.getItem("size") || 1), // 0 small, 1 normal, 2 large
  names: localStorage.getItem("names") === "1", // the mockup shows thumbnails without names
  badges: localStorage.getItem("badges") === "1", // view option: rating and state marks on the cards (off: the quiet grid)
  selecting: false,
  sel: new Set(),
  list: [],
  openFolders: new Set(JSON.parse(localStorage.getItem("openFolders") || "[]")),
  seed: Math.random(),
  // The filter popover (tags, folders, shapes, rating, file types; all combined), remembered on this device.
  filters: loadFilters(),
};
/** The empty filter set, and the remembered one (unknown or broken values dropped). */
function noFilters() { return { tags: [], folders: [], shapes: [], min_star: 0, exts: [], kind: "", color: null, date: null }; }
/**
 * A colour filter value from anything stored or typed: {h, s, v, dh, ds, dv} in range (listing::ColorFilter), or null.
 * h (degrees, kept to 0.000001), s and v (percent, to 0.001) give back the very colour that was picked (the cusp table
 * is steep just below pure blue, hence the hue's places); the half-widths are whole numbers. The old {rgb: [r, g, b], acc} becomes that colour with the default ranges (`acc` is dropped).
 */
function cleanColor(c) {
  if (!c) return null;
  const clamp = (x, max) => Math.max(0, Math.min(max, x)), round = (x, k) => Math.round(x * k) / k;
  const half = (x, max, d) => (Number.isFinite(x) ? clamp(Math.round(x), max) : d);
  const colour = (h, s, v) => ({ h: round(((h % 360) + 360) % 360, 1e6) % 360, s: round(clamp(s, 100), 1e3), v: round(clamp(v, 100), 1e3) });
  if ([c.h, c.s, c.v].every(Number.isFinite)) {
    const R = COLOR_RANGES;
    return { ...colour(c.h, c.s, c.v), dh: half(c.dh, 180, R.dh), ds: half(c.ds, 100, R.ds), dv: half(c.dv, 100, R.dv) };
  }
  if (!Array.isArray(c.rgb) || c.rgb.length !== 3) return null;
  const rgb = c.rgb.map((v) => Math.round(+v));
  if (rgb.some((v) => !(v >= 0 && v <= 255))) return null;
  const x = rgbToOkHsv(rgb);
  return { ...colour(x.h, x.s * 100, x.v * 100), ...COLOR_RANGES };
}
// ------------------------------------------------------------------ the date filter (listing::DateFilter)
// S.filters.date = {by: "added"|"modified"|"taken", from: "YYYY-MM-DD"|"", to: "YYYY-MM-DD"|""} | null.
// A calendar day; "" is an open end. The dispatcher (and the phone's select) get
// [from 00:00, the day after to 00:00) in ms from `dateBounds`; Rust knows no time zone.
// `added` and `modified` are local calendar days; `taken` is floating wall-clock time
// written as if UTC, so its days are UTC days (`Date.UTC`, UTC getters) in every time zone.
/** Whether a date mode's days are UTC days (`taken`: floating wall-clock time). */
const dateUtc = (by) => by === "taken";
/** A "YYYY-MM-DD" local day as {y, m, d} when it names a real day, else null. */
function parseDay(day) {
  if (typeof day !== "string") return null;
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (!m) return null;
  const y = +m[1], mo = +m[2], d = +m[3];
  if (mo < 1 || mo > 12 || d < 1 || d > 31) return null;
  const dt = new Date(y, mo - 1, d);
  if (y < 100) dt.setFullYear(y);
  return dt.getFullYear() === y && dt.getMonth() === mo - 1 && dt.getDate() === d ? { y, m: mo, d } : null;
}
/** The midnight (ms) of a calendar day (calendar components: DST-safe): local, or UTC for `taken`. */
function dayStart(p, by) {
  if (dateUtc(by)) {
    const dt = new Date(Date.UTC(p.y, p.m - 1, p.d));
    if (p.y < 100) dt.setUTCFullYear(p.y);
    return dt.getTime();
  }
  const dt = new Date(p.y, p.m - 1, p.d);
  if (p.y < 100) dt.setFullYear(p.y);
  return dt.getTime();
}
/** The day "YYYY-MM-DD" of a timestamp (ms): local, or the UTC day for `taken`. */
function dayKey(ms, by) {
  const d = new Date(ms), p = (x) => String(x).padStart(2, "0");
  if (dateUtc(by)) return `${String(d.getUTCFullYear()).padStart(4, "0")}-${p(d.getUTCMonth() + 1)}-${p(d.getUTCDate())}`;
  return `${String(d.getFullYear()).padStart(4, "0")}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}
/** What `loadFilters` keeps of a stored date filter (broken values and empty ranges: null). */
function cleanDate(d) {
  if (!d || typeof d !== "object" || !DATE_BYS.includes(d.by)) return null;
  const from = d.from == null ? "" : d.from, to = d.to == null ? "" : d.to;
  if (typeof from !== "string" || typeof to !== "string") return null;
  if ((from && !parseDay(from)) || (to && !parseDay(to))) return null;
  return (from || to) ? { by: d.by, from, to } : null;
}
/**
 * S.filters.date as the wire (`listing::DateFilter`) and the phone's `select` use it:
 * {by, from: ms|null, to: ms|null}, the half-open range [from 00:00, day after to 00:00)
 * in local time for `added`/`modified`, or UTC for `taken` (floating wall clock;
 * the end day is included; calendar components, DST-safe).
 * null when there is no date filter. The fixed vectors are in web/tests/fixtures/date_vectors.json.
 */
function dateBounds(d) {
  if (!d || typeof d !== "object" || !DATE_BYS.includes(d.by)) return null;
  const from = d.from == null ? "" : d.from, to = d.to == null ? "" : d.to;
  if (typeof from !== "string" || typeof to !== "string") return null;
  const p1 = from ? parseDay(from) : null, p2 = to ? parseDay(to) : null;
  if ((from && !p1) || (to && !p2) || (!p1 && !p2)) return null;
  return { by: d.by, from: p1 ? dayStart(p1, d.by) : null, to: p2 ? dayStart({ y: p2.y, m: p2.m, d: p2.d + 1 }, d.by) : null };
}
function loadFilters() {
  const f = noFilters();
  try {
    const x = JSON.parse(localStorage.getItem("filters") || "{}") || {};
    for (const k of ["tags", "folders", "exts"]) if (Array.isArray(x[k])) f[k] = x[k].filter((v) => typeof v === "string");
    if (Array.isArray(x.shapes)) f.shapes = x.shapes.filter((v) => SHAPES.includes(v));
    f.min_star = Math.max(0, Math.min(5, x.min_star | 0));
    if (KINDS.includes(x.kind)) f.kind = x.kind;
    f.color = cleanColor(x.color);
    f.date = cleanDate(x.date);
  } catch (_) { /* none */ }
  return f;
}
/** How many filters are on (the toolbar button's badge). */
const filterCount = (f = S.filters) => f.tags.length + f.folders.length + f.shapes.length + f.exts.length + (f.min_star ? 1 : 0) + (f.kind ? 1 : 0) + (f.color ? 1 : 0) + (f.date ? 1 : 0);
/** The same rule as listing::KindFilter::matches: an image is every file that is no video, no audio, no address-only entry and no mood board. */
function kindMatches(k, it) {
  const link = it.ext === "url" || (!it.fk && !!it.url);
  const video = (it.mime || "").startsWith("video/"), audio = (it.mime || "").startsWith("audio/");
  return k === "image" ? !link && !video && !audio && !it.board : k === "video" ? video : k === "audio" ? audio : k === "link" ? link : k === "board" ? !!it.board : true;
}
/** The same rule as listing::ShapeFilter::matches. */
function shapeMatches(s, it) {
  if (!it.width || !it.height) return false;
  const r = it.width / it.height;
  return s === "landscape" ? r > 1.05 : s === "portrait" ? r < 0.95 : s === "square" ? r >= 0.95 && r <= 1.05 : s === "panorama" ? r >= 2 : false;
}

// ------------------------------------------------------------------ what the screens read (through the data source, 1f-source.js)
/** A folder as the data source shows it: {id, name, parent, color, created, locked, open}. */
const folderOf = (id) => DS.folders().find((f) => f.id === id);
/** An entry as last seen (after merges: follow the id first). */
const entryOf = (id) => DS.get(id);
/** The nearest locked folder not open here: the folder itself or one above it (parent links, each folder once), or null. */
const closedLockOf = (id) => {
  const seen = new Set();
  for (let f = folderOf(id); f && !seen.has(f.id); f = f.parent ? folderOf(f.parent) : null) {
    seen.add(f.id);
    if (f.locked && !f.open) return f;
  }
  return null;
};
/** A locked folder whose password is not open here, or a folder inside one. */
const isClosed = (id) => !!closedLockOf(id);
/** The folders shown under `pid` (null: the top). A closed locked folder shows none: its folder tree stays hidden until it is opened. */
const childrenOf = (pid) => (pid && isClosed(pid) ? [] : DS.folders().filter((f) => (f.parent || null) === pid).sort((a, b) => a.name.localeCompare(b.name, "ko")));
const tagCounts = () => DS.counts().tags;
const folderCount = (id) => DS.counts().folders[id] || 0;

// ------------------------------------------------------------------ views and the list query
function viewName(v = S.view) {
  if (v === "uncat") return t("분류되지 않음");
  if (v === "untagged") return t("태그 없음");
  if (v === "recent") return t("최근 추가");
  if (v === "random") return t("무작위");
  if (v === "tags") return t("모든 태그");
  if (v === "trash") return t("휴지통");
  if (v === "onlyhere") return t("이 기기에만 있음");
  if (v.startsWith("folder:")) return (folderOf(v.slice(7)) || {}).name || t("폴더");
  if (v.startsWith("tag:")) return "#" + v.slice(4);
  return t("전체");
}
/** The grid's query (the data source's form). */
const currentQuery = () => ({ view: S.view, search: S.search.trim(), sort: S.sort, desc: S.desc, seed: S.seed, filters: S.filters });

// ------------------------------------------------------------------ the list: pages from the data source, kept up to date by its events
// One model for both platforms (the phone pages from memory, the desktop over
// the command surface): ask every page at once (≤ 1,000 each), then apply
// `library` events — in place at once (an edit shows without waiting), and the
// list asked again shortly after (membership and order may have changed).
const LM = {
  key: "", rev: -1, total: 0, loading: null, again: false, timer: 0, gen: 0,
  /** Ask the whole list again; `then` runs once it is in S.list (synchronously when the source answers at once). */
  load(then) {
    const q = currentQuery(), key = JSON.stringify(q), gen = ++LM.gen;
    const first = DS.list(q, 0, 1000);
    const done = (pages) => {
      if (gen !== LM.gen) return;
      const items = [];
      for (const p of pages) for (const it of p.items) items.push(it);
      LM.key = key; LM.rev = pages[0].rev; LM.total = pages[0].total;
      S.list = S.viewerKeep ? S.viewerKeep(items) : items; // the open viewer keeps its clips next to their originals and its place (4-viewer.js)
      if (then) then();
    };
    const rest = (p0) => {
      const more = [];
      for (let off = 1000; off < p0.total; off += 1000) more.push(DS.list(q, off, 1000));
      if (!more.some((x) => x && typeof x.then === "function")) return done([p0, ...more]);
      return Promise.all(more).then((ps) => done([p0, ...ps]));
    };
    if (first && typeof first.then === "function") return first.then(rest).catch((e) => { if (e.code !== "no_library") console.warn(e); });
    return rest(first);
  },
  /** A `library` event: apply it in place, then ask again (soon, coalesced). */
  onLibrary(ev, redraw) {
    if (!ev.full) {
      const at = new Map(S.list.map((x, i) => [x.id, i]));
      for (const it of ev.items || []) { const i = at.get(it.id); if (i !== undefined) S.list[i] = it; }
      const gone = new Set(ev.removed || []);
      if (gone.size) S.list = S.list.filter((x) => !gone.has(x.id));
      for (const [a, b] of ev.replaced || []) { const i = at.get(a); const n = DS.get(b); if (i !== undefined && n) S.list[i] = n; }
      redraw(true);
      clearTimeout(LM.timer);
      LM.timer = setTimeout(() => LM.load(() => redraw(true)), 120);
      return;
    }
    LM.load(() => redraw(false));
  },
};
