// ------------------------------------------------------------------ page zoom
// The app is drawn for the screen it is on, so the page itself does not zoom:
// a pinch or a quick double tap here must not scale the whole UI. The picture
// viewer keeps its own pinch and double tap (4-viewer.js): it sets
// `touch-action: none` (.viewer) and handles the touches in pointer events, and
// the listeners below let gestures through inside it.
// index.html's viewport (`user-scalable=no`, `maximum-scale=1`) and the
// `touch-action: pan-x pan-y` on <html> cover Chrome/Android; iOS Safari
// ignores `user-scalable=no`, hence the listeners.
(() => {
  const ownZoom = (e) => !!(e.target && e.target.closest && e.target.closest(".viewer, .mboard")); // the picture viewer and the mood board (8-board.js)
  // iOS: Safari's own gesture events for a two-finger pinch of the page
  document.addEventListener("gesturestart", (e) => { if (!ownZoom(e)) e.preventDefault(); }, { passive: false });
  document.addEventListener("gesturechange", (e) => { if (!ownZoom(e)) e.preventDefault(); }, { passive: false });
  // A second finger anywhere but the viewer: never zoom. One finger is left
  // alone, so scrolling stays the browser's (passive listeners cost more).
  document.addEventListener("touchmove", (e) => { if (e.touches.length > 1 && !ownZoom(e)) e.preventDefault(); }, { passive: false });
  // A quick second tap would zoom the page. Two taps at nearly the same spot
  // only: two quick taps on different buttons are both wanted. A text field
  // keeps its own second tap (word selection), and the viewer its double tap.
  let last = null;
  document.addEventListener("touchend", (e) => {
    const t = e.changedTouches || [];
    if (e.touches.length || t.length !== 1 || ownZoom(e) || (e.target.closest && e.target.closest("input, textarea, [contenteditable]"))) return;
    const now = Date.now();
    if (last && now - last.t < 300 && Math.hypot(t[0].clientX - last.x, t[0].clientY - last.y) < 24) { e.preventDefault(); last = null; }
    else last = { t: now, x: t[0].clientX, y: t[0].clientY };
  }, { passive: false });
})();
