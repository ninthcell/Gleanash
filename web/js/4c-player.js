// ------------------------------------------------------------------ video player bar (C1)
// The viewer's video has no browser controls; this bar is drawn by the app, over the bottom of the slide.
//
// Structure (what the AB loop of C2 builds on):
//   .vbar                          the bar; `.on` = visible. Created by playerBar(), appended to the slide of the video.
//     button.vb-play, .vb-time     play / pause; "cur / duration"
//     .vb-scrub[role=slider]       the scrub bar's touch target (44 px high, the whole width between the time and the buttons)
//       .vb-track                  the scale 0..duration as 0%..100% of its width: everything that has a place on the time
//                                  line is positioned here with `left: <fraction>%` (the playing position, the buffered ranges)
//         .vb-rail > .vb-bufs, .vb-fill      the line, the ranges that are loaded, the part played
//         vb-over                 the layer over the rail (absolute, inset 0, pointer-events none) of the AB loop (C2):
//                                  .vb-sh.l / .vb-sh.r dim the rail outside [A, B], .vb-band marks the part inside,
//                                  .vb-h.a / .vb-h.b are the handles (a handle takes pointer events itself; .vb-hb is the
//                                  drawn [ or ] whose outer face is the exact A or B), .vb-off.l / .vb-off.r mark
//                                  an end past which a zoomed bar has a handle
//         .vb-knob                 the playing position (a vertical line)
//     .vb-extra                    between the scrub bar and the mute button: button.vb-rate (the speed, "1×"), button.vb-loop
//                                  (loop toggle); the viewer adds button.vb-frame (save the frame on screen) after them
//     vb-cap                      the range's capsule, `.on` while the loop is on and the range is not the whole video:
//                                  button.vb-reset (↺) and .vb-clip (an EMPTY slot: C4's "add clip" button goes in here). It is
//                                  not in the bar's row, so that the scrub bar is as wide with it as without: it floats right of
//                                  the bar, or (`.vbar.cap-up`: the slide has no room there) above the bar's right end
//     .vb-range, .vb-tip           above the bar: "range 0:12.0–0:18.4 (6.4 s)"; the bubble over what is held (a handle or the
//                                  playing position), with its time to a tenth of a second
//     vb-ruler                    above the bar while something is held (`.vbar.vb-hold`, §14.2): ticks and time labels,
//                                  as wide as .vb-track, and a line at what is held
//     vb-rates[role=radiogroup]   above the bar while open: the speeds as one row of .vb-rt[role=radio];
//     .vb-say                      the bubble over button.vb-rate after a speed key
//     button.vb-mute, button.vb-full
// A pointer that rests while it holds zooms the track around what it holds until it is let go: `view` is the
// range the track shows then, `.vbar.zl` / `.zr` that the video goes on past an end of it.
// On a phone (a coarse pointer or a narrow window; video only, not the desktop app) the controls are an overlay that a tap on the
// screen shows and hides: button.vb-play leaves the bar for the middle of the slide (`.vb-center`, `.on` with the bar)
// and the bar (`.ov`) draws button.vb-full above its right end; the bar keeps one row of buttons under the scrub bar.
// The returned controller gives the pieces (`track`, `over`, `extra`, `clip`), `fracOf(sec)` / `timeAt(clientX)`, the two
// conversions between a time and a place on the track (both through the range in view, `view`), and the loop:
// `getLoop()` / `setLoop(a, b)` (ms), `setLoopOn(on)`,
// `resetLoop()`, `view()` (the zoomed range), the speed `getRate()` / `setRate(r)`, `key(e)` (the desktop keys),
// `ratesKey(e)` (the keys of the open speed strip, on every viewer). `opts.onLoop(state)` is called whenever the loop (on / range) changes;
// `opts.onShown(on)` whenever the phone's overlay shows or hides.
//
// The loop: on by default and remembered on this device (`vloop` in localStorage); the
// range [A, B] is the item's own for this run (PLAYER_LOOPS, keyed by `opts.key`), never written to the record. While playing
// and past B the video goes back to A (checked on every frame); a whole-video range is the browser's own `loop`.
//
// The speed is one of PLAYER_RATES, 1× unless chosen; like the range it is the item's own for this run, never written
// to the record.
const PLAYER_HIDE_MS = 3000;   // a playing video hides the bar after this long without any movement
const LOOP_MIN = 0.5;          // the shortest range, seconds
const LOOP_EDGE = 0.1;         // a range this close to the start and the end still counts as the whole video
const LOOP_SNAP = 0.05;        // a handle this close to its end of the bar sits on it
const PLAYER_PHONE = "(pointer: coarse), (max-width: 520px)"; // where play and full screen are an overlay on the video
const PLAYER_LOOPS = new Map(); // item id -> { a, b, rate } of this run (a, b seconds; b: null = to the end); nothing is kept for the whole video at 1×
const PLAYER_RATES = [0.25, 0.5, 1, 1.5, 2, 4];
const RATE_SAY_MS = 800;       // how long the bubble of a speed key stays
// The ruler: a press this long, or a move this far, is a hold
const HOLD_MS = 150;
const HOLD_PX = 4;
// The zoom: a hold that stays within DWELL_PX this long zooms until one pixel of the track is ZOOM_SPP seconds
const ZOOM_DWELL_MS = 500;
const DWELL_PX = 6;
const ZOOM_SPP = 0.1;
const ZOOM_MIN = 1.5;          // no zoom that would be less than this many times
const ZOOM_IN_MS = 260;
const ZOOM_OUT_MS = 200;
const EDGE_DESK = 24;          // the zone at each end of a zoomed track where it flows that way (a mouse or a pen; a finger below)
const EDGE_TOUCH = 32;
const SCROLL_RATE = 0.6;       // ranges in view a second at an end of the track; with the square of the depth, up to twice as deep
// [labelled step, small step] in seconds, from the finest; the first whose labels are far enough apart is taken
const RULER_STEPS = [[0.5, 0.1], [1, 0.2], [2, 0.5], [5, 1], [10, 2], [15, 5], [30, 5], [60, 10], [120, 30], [300, 60], [600, 120], [900, 300], [1800, 300], [3600, 600], [7200, 1800]];
const TICK_MIN_PX = 8;         // small ticks closer than this are not drawn
const LABEL_PX = 48;           // the least distance between two labels
const LABEL_PX_LONG = 64;      // …of a video of an hour or more ("1:02:05")
const LABEL_HALF_CH = 3.3;     // half the width of a character of a label (11 px, tabular numbers)
// Mute: a video starts muted until the person turns the sound on, and the choice is kept on this device (`vmuted`
// in localStorage). Audio is something one presses play on: it starts with sound and its mute lasts until the page is left.
const videoMutedPref = () => { try { return localStorage.getItem("vmuted") !== "0"; } catch (_) { return true; } };
const setVideoMutedPref = (on) => { try { localStorage.setItem("vmuted", on ? "1" : "0"); } catch (_) { /* private mode */ } };
let audioMuted = false;
const loopPref = () => { try { return localStorage.getItem("vloop") !== "0"; } catch (_) { return true; } };
const setLoopPref = (on) => { try { localStorage.setItem("vloop", on ? "1" : "0"); } catch (_) { /* private mode */ } };

/** The range an item's bar will open with (ms, as `setLoop` takes them; b null = to the end) and the loop on: "open the original at the clip's A and B". */
function playerPresetLoop(key, aMs, bMs) {
  PLAYER_LOOPS.set(key, { ...PLAYER_LOOPS.get(key), a: Math.max(0, aMs) / 1000, b: bMs == null ? null : bMs / 1000 });
  setLoopPref(true);
}

/** 0:07.4, 1:02:03.0 (one decimal: the loop's handles are placed to a tenth of a second). */
const fmtTenth = (sec) => {
  const s = Math.max(0, Math.round((sec || 0) * 10) / 10), w = Math.floor(s);
  return fmtClock(w) + "." + Math.round((s - w) * 10);
};

/** 0:07, 12:03, 1:02:03; "--:--" when the length is not known. */
const fmtClock = (sec) => {
  if (!(sec >= 0) || !isFinite(sec)) return "--:--";
  const s = Math.floor(sec), h = Math.floor(s / 3600), m = Math.floor(s % 3600 / 60), r = s % 60;
  const two = (n) => String(n).padStart(2, "0");
  return h ? `${h}:${two(m)}:${two(r)}` : `${m}:${two(r)}`;
};

/**
 * What the ruler draws for the range [v0, v0 + w] (seconds) of a video `len` seconds long on a track `px` pixels wide:
 * {major, minor, ticks: [{t, x, M, label?}]}. Ticks sit at multiples of the step counted from 0; `M` marks a labelled step;
 * a label that would cross an end of the ruler is left out. `minor` is `major` when the small ticks would be too close.
 */
function rulerTicks(v0, w, px, len) {
  if (!(w > 0) || !(px > 0)) return { major: 0, minor: 0, ticks: [] };
  const pps = px / w, gap = len >= 3600 ? LABEL_PX_LONG : LABEL_PX;
  const [major, small] = RULER_STEPS.find(([M]) => M * pps >= gap - 1e-6) || RULER_STEPS[RULER_STEPS.length - 1];
  const minor = small * pps >= TICK_MIN_PX - 1e-6 ? small : major;
  const every = Math.round(major / minor), end = Math.min(v0 + w, len), ticks = [];
  for (let i = Math.ceil(v0 / minor - 1e-6); i * minor <= end + 1e-6; i++) {
    const at = Math.round(i * minor * 1000) / 1000, x = (at - v0) * pps, tick = { t: at, x, M: i % every === 0 };
    if (tick.M) {
      const label = major < 1 ? fmtTenth(at) : fmtClock(at), half = label.length * LABEL_HALF_CH;
      if (x - half >= 0 && x + half <= px) tick.label = label;
    }
    ticks.push(tick);
  }
  return { major, minor, ticks };
}

/**
 * The bar of video `el` (in `slide`). It stays hidden until the video has its metadata (and again when the video is
 * emptied, e.g. the early stream failed and the slide waits for the whole file), so it never sits over the "getting…" pill.
 * `opts.desk`: the desktop viewer (a mouse; no full screen button: the viewer is the whole window).
 * `opts.key`: the item's id (the loop range is kept per item for this run). `opts.onLoop(state)`: the loop changed.
 * `opts.window` ({a, b}, ms of the file): the bar shows and plays only that part of the video, as if it were the whole of it
 * (a clip): every time on the bar, in `getLoop()` and in `setLoop()` counts from 0 at `a`; `controller.origin` is `a` (ms),
 * what has to be added to go back to the file's own time. The whole window always repeats while the loop is on and ends
 * (pauses) at its end while it is off. `opts.start` (seconds from the window's start): where a window begins. `opts.autoplay`:
 * it plays by itself once it has its metadata (again if the source is loaded anew), until the person pauses it; a video whose
 * sound is on but which the browser will not start that way without a tap starts muted.
 * Returns {el, track, over, extra, clip, video, origin, toggle, poke, show, hide, held, paint, dur, fracOf, timeAt, view, rulerTicks,
 * getLoop, setLoop, setLoopOn, resetLoop, getRate, setRate, key, ratesKey, destroy}.
 */
function playerBar(slide, el, opts = {}) {
  // An `<audio>` takes the same bar and loop: nothing to see, so the bar stays on screen
  // (no auto-hide; except on the desktop), no full-screen button, `,` / `.` step 0.1 s instead of a frame, and the frame check runs on a timer.
  const isAud = el.tagName === "AUDIO";
  el.controls = false;
  el.removeAttribute("controls");
  const mutedPref = () => (isAud ? audioMuted : videoMutedPref());
  el.muted = mutedPref();
  // (iOS: an element loaded during a tap may play with sound later, after the source has arrived)
  if (opts.autoplay) el.load();
  const bar = document.createElement("div");
  bar.className = "vbar";
  bar.hidden = true;
  bar.setAttribute("role", "group");
  bar.setAttribute("aria-label", t("재생 막대"));
  const canFull = !isAud && !opts.desk && !!(slide.requestFullscreen || slide.webkitRequestFullscreen || el.webkitEnterFullscreen);
  bar.innerHTML = `
    <button type="button" class="vb-btn st vb-play" aria-label="${t("재생")}">${ico("play")}</button>
    <span class="vb-time"><span class="vb-cur">0:00</span> / <span class="vb-dur">--:--</span></span>
    <div class="vb-scrub" role="slider" tabindex="0" aria-label="${t("재생 위치")}" aria-valuemin="0" aria-valuemax="0" aria-valuenow="0" aria-valuetext="0:00">
      <div class="vb-track"><div class="vb-rail"><span class="vb-bufs"></span><i class="vb-fill"></i></div>
        <span class="vb-over"><i class="vb-sh l"></i><i class="vb-sh r"></i><i class="vb-band"></i><span class="vb-h a" data-h="a" role="slider" aria-label="${t("구간 시작 (A)")}"><i class="vb-hb"></i></span><span class="vb-h b" data-h="b" role="slider" aria-label="${t("구간 끝 (B)")}"><i class="vb-hb"></i></span><i class="vb-off l"></i><i class="vb-off r"></i></span>
        <b class="vb-knob"></b></div>
    </div>
    <span class="vb-extra">
      <button type="button" class="vb-btn st vb-rate" aria-haspopup="true" aria-expanded="false" aria-label="${t("재생 속도")}">1×</button>
      <button type="button" class="vb-btn st vb-loop" aria-pressed="true" aria-label="${t("구간 반복")}">${ico("loop")}</button>
    </span>
    <button type="button" class="vb-btn st vb-mute" aria-label="${t("음소거")}">${ico("volume")}</button>
    ${canFull ? `<button type="button" class="vb-btn st vb-full" aria-label="${t("전체 화면")}">${ico("expand")}</button>` : ""}
    <span class="vb-cap"><button type="button" class="vb-btn st vb-reset" aria-label="${t("구간 초기화")}">${ico("restore")}</button><span class="vb-clip"></span></span>
    <span class="vb-range" aria-live="off"></span><span class="vb-ruler" aria-hidden="true"></span><span class="vb-tip"></span><span class="vb-say" role="status"></span>
    <span class="vb-rates" role="radiogroup" aria-label="${t("재생 속도")}" hidden>${PLAYER_RATES.map((r) => `<button type="button" class="vb-rt st" role="radio" aria-checked="${r === 1}" data-r="${r}">${r}</button>`).join("")}</span>`;
  slide.appendChild(bar);
  const q = (s) => bar.querySelector(s);
  const playB = q(".vb-play"), muteB = q(".vb-mute"), fullB = q(".vb-full"), scrub = q(".vb-scrub"), track = q(".vb-track");
  const curT = q(".vb-cur"), durT = q(".vb-dur"), fill = q(".vb-fill"), knob = q(".vb-knob"), bufs = q(".vb-bufs");
  const loopB = q(".vb-loop"), resetB = q(".vb-reset"), clipSlot = q(".vb-clip"), cap = q(".vb-cap"), rangeT = q(".vb-range"), tip = q(".vb-tip");
  const shL = q(".vb-sh.l"), shR = q(".vb-sh.r"), band = q(".vb-band"), hA = q(".vb-h.a"), hB = q(".vb-h.b");
  const offL = q(".vb-off.l"), offR = q(".vb-off.r");
  const rateB = q(".vb-rate"), rates = q(".vb-rates"), cells = [...rates.children], say = q(".vb-say"), ruler = q(".vb-ruler");

  let on = false, hideT = 0, hover = false, drag = null, raf = 0, dead = false, seekWant = null, lastPoke = 0, mouseLast = false;
  let shownPaused = null, shownMuted = null, shownFull = null;
  let rate = 1, ratesOpen = false, sayT = 0, dismissed = null, eatClick = false;
  const clamp = (x, a, b) => Math.min(b, Math.max(a, x));
  /** The length of the video; while the browser does not know it (a stream that is still arriving), the end of what can be sought. */
  const fileDur = () => {
    const d = el.duration;
    if (isFinite(d) && d > 0) return d;
    const s = el.seekable;
    if (s && s.length) { const e = s.end(s.length - 1); if (isFinite(e) && e > 0) return e; }
    return 0;
  };
  // A window (a clip): the bar's time 0 is the file's `T0`, its length `WL`. Without one these are the file's own.
  const inWin = !!opts.window, T0 = inWin ? opts.window.a / 1000 : 0, WL = inWin ? Math.max(0, (opts.window.b - opts.window.a) / 1000) : 0;
  const dur = () => {
    if (!inWin) return fileDur();
    const f = fileDur();
    return f ? Math.max(0, Math.min(WL, f - T0)) : WL;
  };
  /** The playing position on the bar's time (seconds), and moving it there. */
  const pos = () => (inWin ? clamp(el.currentTime - T0, 0, dur()) : el.currentTime);
  const jump = (s) => { try { el.currentTime = s + T0; } catch (_) { /* no source */ } };
  // A time and a place on the track are converted through the range in view: {v0, w} (seconds of the bar's time), null = the
  // whole video. Zoomed it is a part of it; `tween` is on its way there or back.
  let view = null, tween = null, zraf = 0;
  const win = () => view || { v0: 0, w: dur() };
  const fracIn = (sec) => { const v = win(); return v.w ? (sec - v.v0) / v.w : 0; }; // outside 0..1 when not in view
  const fracOf = (sec) => clamp(fracIn(sec), 0, 1);
  const timeAt = (clientX) => { const r = track.getBoundingClientRect(), v = win(); return r.width ? v.v0 + clamp((clientX - r.left) / r.width, 0, 1) * v.w : 0; };
  const outOfView = (f) => f < -0.001 || f > 1.001; // a fraction of the track (fracIn)
  const ready = () => el.readyState >= 1;

  // ---- the loop range. `la` / `lb` are what was asked for (seconds; lb null = to the end); A() / B() are what they come to for
  // the length the video has now: at least LOOP_MIN apart, inside the video. The length may still grow (a stream that arrives).
  let loopOn = loopPref(), la = 0, lb = null, loopKey = "", lastTap = null, lastState = "";
  const saved = opts.key != null ? PLAYER_LOOPS.get(opts.key) : null;
  if (saved) { la = saved.a; lb = saved.b; rate = saved.rate || 1; }
  const B = () => { const d = dur(); return !d ? 0 : lb == null ? d : clamp(lb, Math.min(LOOP_MIN, d), d); };
  const A = () => clamp(la, 0, Math.max(0, B() - LOOP_MIN));
  const narrow = () => { const d = dur(); return d > 0 && (A() > LOOP_EDGE || B() < d - LOOP_EDGE); };
  const getLoop = () => ({ on: loopOn, a: Math.round(A() * 1000), b: Math.round(B() * 1000), dur: Math.round(dur() * 1000), narrow: narrow() });
  const remember = () => {
    if (opts.key == null) return;
    if (la > 0 || lb != null || rate !== 1) PLAYER_LOOPS.set(opts.key, { a: la, b: lb, rate }); else PLAYER_LOOPS.delete(opts.key);
  };
  /** Whole video = the browser's own loop (gapless); a narrower range is looped by the frame check below. */
  const applyLoop = () => { el.loop = !inWin && loopOn && !narrow(); };
  const notify = () => {
    const s = JSON.stringify(getLoop());
    if (s === lastState) return;
    lastState = s;
    if (opts.onLoop) { try { opts.onLoop(getLoop()); } catch (_) { /* the caller's */ } }
  };
  /** While playing the position stays inside [A, B): when it is not (a handle moved, the loop came on), go to A. */
  const rangeOn = () => loopOn || inWin; // something keeps the position inside a range (a window always does)
  const R0 = () => (loopOn ? A() : 0), R1 = () => (loopOn ? B() : dur());
  const intoRange = () => {
    if (!rangeOn() || !dur() || el.seeking) return;
    const c = inWin ? el.currentTime - T0 : el.currentTime;
    if (c < R0() - 0.05 || c >= R1() - 0.001) { seekWant = null; jump(R0()); }
  };
  /** Ask for a range (seconds; null = the start / the end). The ends stick to the bar's ends, the range is kept LOOP_MIN long. */
  const setRange = (a, b) => {
    const d = dur();
    let na = a == null ? 0 : Math.max(0, a), nb = b == null ? null : b;
    if (d) {
      if (na <= LOOP_SNAP) na = 0;
      if (nb != null && nb >= d - LOOP_SNAP) nb = null;
      const eb = nb == null ? d : nb;
      if (eb - na < LOOP_MIN) { if (na + LOOP_MIN <= d) nb = na + LOOP_MIN; else { na = Math.max(0, d - LOOP_MIN); nb = null; } }
    }
    la = na; lb = nb;
    remember();
    applyLoop();
    if (!el.paused) intoRange();
    paint();
    notify();
  };
  const setLoopOn = (v) => {
    v = !!v;
    if (v === loopOn) return;
    loopOn = v;
    setLoopPref(v);
    applyLoop();
    if (v && !el.paused) intoRange();
    paint();
    notify();
    poke();
  };

  const paintBuf = () => {
    const d = dur(), b = el.buffered;
    let h = "";
    if (d && b) for (let i = 0; i < b.length; i++) {
      const s0 = Math.max(0, b.start(i) - T0), e0 = Math.min(d, b.end(i) - T0);
      if (e0 > s0) h += `<i style="left:${(fracOf(s0) * 100).toFixed(2)}%;width:${((fracOf(e0) - fracOf(s0)) * 100).toFixed(2)}%"></i>`;
    }
    if (bufs.innerHTML !== h) bufs.innerHTML = h;
  };
  const pct = (f) => (f * 100).toFixed(2) + "%";
  const paintLoop = () => {
    const d = dur(), a = A(), b = B(), nar = narrow(), dh = drag && drag.h ? drag.h : "";
    const v = win(), k = [loopOn, a, b, d, dh, nar, v.v0, v.w].join();
    if (k === loopKey) return;
    loopKey = k;
    bar.classList.toggle("lp-on", loopOn);
    bar.classList.toggle("lp-nar", loopOn && nar);
    loopB.setAttribute("aria-pressed", loopOn ? "true" : "false");
    loopB.classList.toggle("on", loopOn);
    cap.classList.toggle("on", loopOn && nar);
    if (!d) return;
    const fa = fracOf(a), fb = fracOf(b), ia = fracIn(a), ib = fracIn(b);
    hA.style.left = pct(ia);
    hB.style.left = pct(ib);
    // zoomed: a handle out of view is gone (an arrow at that end says where), and an end the video goes on past fades
    hA.hidden = outOfView(ia);
    hB.hidden = outOfView(ib);
    offL.classList.toggle("on", ia < -0.001 || ib < -0.001);
    offR.classList.toggle("on", ia > 1.001 || ib > 1.001);
    bar.classList.toggle("zl", v.v0 > 0.001);
    bar.classList.toggle("zr", v.v0 + v.w < d - 0.001);
    shL.style.width = pct(fa);
    shR.style.left = pct(fb);
    shR.style.width = pct(1 - fb);
    band.style.left = pct(fa);
    band.style.width = pct(fb - fa);
    hA.setAttribute("aria-valuetext", fmtTenth(a));
    hB.setAttribute("aria-valuetext", fmtTenth(b));
    rangeT.textContent = t("구간 {0}–{1} ({2}초)", fmtTenth(a), fmtTenth(b), (b - a).toFixed(1));
  };
  // ---- while something is held: the ruler, and the bubble with the exact time
  let rulerKey = "";
  const paintRuler = () => {
    if (!drag || !drag.hold) return; // (after the release the ruler keeps what it shows while it fades out)
    const d = dur(), v = win(), tr = track.getBoundingClientRect(), br = bar.getBoundingClientRect();
    const left = tr.left - br.left - bar.clientLeft, x = tr.width * fracOf(drag.t);
    tip.textContent = fmtTenth(drag.t);
    if (view) {
      const times = document.createElement("span");
      times.className = "z";
      times.textContent = "×" + Math.round(d / view.w);
      tip.appendChild(times);
    }
    const half = tip.offsetWidth / 2;
    tip.style.left = clamp(left + x, half, Math.max(half, bar.clientWidth - half)) + "px";
    const k = [v.v0, v.w, d, left, tr.width, x, drag.h].join();
    if (k === rulerKey) return;
    rulerKey = k;
    ruler.style.left = left + "px";
    ruler.style.width = tr.width + "px";
    let h = "";
    for (const c of rulerTicks(v.v0, v.w, tr.width, d).ticks) {
      const at = c.x.toFixed(1);
      h += `<i${c.M ? ' class="M"' : ""} style="left:${at}px"></i>`;
      if (c.label) h += `<span style="left:${at}px">${c.label}</span>`;
    }
    ruler.innerHTML = h + `<b class="at${drag.h ? "" : " p"}" style="left:${x.toFixed(1)}px"></b>`;
  };
  /** The press became a hold: HOLD_MS passed, or it moved more than HOLD_PX. */
  const holdOn = () => {
    if (!drag || drag.hold) return;
    drag.hold = true;
    clearTimeout(drag.holdT);
    bar.classList.add("vb-hold");
    paint();
  };
  const holdOff = (d) => { clearTimeout(d.holdT); bar.classList.remove("vb-hold"); };
  const paint = () => {
    if (dead) return;
    const d = dur(), cur = drag ? drag.t : pos(), f = fracIn(cur);
    fill.style.width = pct(fracOf(cur));
    knob.style.left = pct(clamp(f, 0, 1));
    knob.hidden = outOfView(f);
    curT.textContent = fmtClock(cur);
    durT.textContent = d ? fmtClock(d) : "--:--";
    scrub.setAttribute("aria-valuemax", String(Math.round(d)));
    scrub.setAttribute("aria-valuenow", String(Math.round(cur)));
    scrub.setAttribute("aria-valuetext", `${fmtClock(cur)} / ${fmtClock(d)}`);
    paintLoop();
    playB.classList.toggle("vb-away", !!drag); // (the centred button is out of the way of the frame being sought)
    if (shownPaused !== el.paused) {
      shownPaused = el.paused;
      playB.innerHTML = ico(el.paused ? "play" : "pause");
      playB.setAttribute("aria-label", el.paused ? t("재생") : t("일시정지"));
    }
    if (shownMuted !== el.muted) {
      shownMuted = el.muted;
      muteB.innerHTML = ico(el.muted ? "volumeOff" : "volume");
      muteB.setAttribute("aria-label", el.muted ? t("음소거 해제") : t("음소거"));
    }
    if (fullB) {
      const f2 = !!(document.fullscreenElement || document.webkitFullscreenElement);
      if (shownFull !== f2) { shownFull = f2; fullB.innerHTML = ico(f2 ? "shrink" : "expand"); fullB.setAttribute("aria-label", f2 ? t("전체 화면 끝내기") : t("전체 화면")); }
    }
    paintRuler();
  };
  // The position moves smoothly while the bar is on and the video plays (timeupdate comes about four times a second).
  const loop = () => { raf = 0; paint(); if (!dead && on && !el.paused) raf = requestAnimationFrame(loop); };
  const kick = () => { if (!raf && !dead) raf = requestAnimationFrame(loop); };

  // ---- the speed
  /** Give the element speed `r`; false when the browser would not take it. `load()` puts `playbackRate` back to the default one: both are set. */
  const putRate = (r) => {
    try { el.defaultPlaybackRate = r; el.playbackRate = r; } catch (_) { /* NotSupportedError */ }
    return el.playbackRate === r;
  };
  const paintRate = () => {
    rateB.textContent = rate + "×";
    rateB.classList.toggle("on", rate !== 1);
    for (const c of cells) c.setAttribute("aria-checked", String(Number(c.dataset.r) === rate));
  };
  /** Play at `r` (one of PLAYER_RATES). A speed the browser refuses is dimmed in the strip and the one before stays. */
  const setRate = (r) => {
    const i = PLAYER_RATES.indexOf(r);
    if (i < 0) return false;
    const ok = putRate(r);
    cells[i].classList.toggle("no", !ok);
    if (ok) { rate = r; remember(); } else { cells[i].setAttribute("aria-disabled", "true"); putRate(rate); }
    paintRate();
    return ok;
  };
  putRate(rate);
  paintRate();
  /** The strip above the rate button; on a phone (`.ov`, or 520 px and narrower) it is as wide as the bar (style.css). */
  const placeRates = () => {
    rates.style.left = "";
    if (bar.classList.contains("ov") || (window.matchMedia && matchMedia("(max-width: 520px)").matches)) return;
    rates.style.left = clamp(rateB.offsetLeft + rateB.offsetWidth / 2 - rates.offsetWidth / 2, 0, Math.max(0, bar.clientWidth - rates.offsetWidth)) + "px";
  };
  const sayOff = () => { clearTimeout(sayT); sayT = 0; say.classList.remove("on"); };
  /** The bubble over the rate button: what a speed key changed to. */
  const sayRate = () => {
    sayOff();
    if (ratesOpen) return; // (the strip shows it)
    say.textContent = rate + "×";
    say.style.left = (rateB.offsetLeft + rateB.offsetWidth / 2) + "px";
    say.classList.add("on");
    sayT = setTimeout(sayOff, RATE_SAY_MS);
  };
  // a press anywhere else closes the strip (on the video it does only that: no play / pause, no hiding of the bar)
  const outside = (e) => {
    if (rates.contains(e.target) || rateB.contains(e.target)) return;
    dismissed = e;
    closeRates();
  };
  const openRates = () => {
    sayOff();
    ratesOpen = true;
    rates.hidden = false;
    bar.classList.add("rt-open");
    rateB.setAttribute("aria-expanded", "true");
    placeRates();
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("resize", placeRates);
  };
  /** Close the strip; the countdown to hide the bar starts again (unless the bar is going away itself: `hiding`). */
  const closeRates = (hiding) => {
    if (!ratesOpen) return;
    ratesOpen = false;
    if (rates.contains(document.activeElement)) rateB.focus({ preventScroll: true });
    rates.hidden = true;
    bar.classList.remove("rt-open");
    rateB.setAttribute("aria-expanded", "false");
    document.removeEventListener("pointerdown", outside, true);
    window.removeEventListener("resize", placeRates);
    if (!hiding) arm();
  };

  // ---- the range's capsule: right of the bar when the slide has the room there, else above the bar's right end (style.css).
  // It has its size while it is not shown, so the side is settled before it comes.
  const placeCap = () => {
    if (bar.offsetWidth) bar.classList.toggle("cap-up", (slide.clientWidth - bar.offsetWidth) / 2 < cap.offsetWidth + 16);
  };
  const capSizes = window.ResizeObserver ? new ResizeObserver(placeCap) : null;
  if (capSizes) for (const x of [slide, bar, cap]) capSizes.observe(x);

  // ---- show and hide: a playing video hides the bar after PLAYER_HIDE_MS; a paused one keeps it. The desktop: the
  // viewer says when its controls show (`held`, 7-desktop.js deskViewerUi); what the bar does itself (a key, play / pause)
  // shows it for BOARD_BAR_MS, paused or not, audio too.
  let uiOn = false, curIdle = 0;
  /** The mouse pointer goes from a playing video with no bar (the desktop: once the mouse has rested too). */
  const idleCursor = () => slide.classList.toggle("vp-idle", !on && !el.paused && !curIdle);
  const setOn = (v) => {
    on = v;
    if (!v) { closeRates(true); sayOff(); }
    bar.classList.toggle("on", v);
    playB.classList.toggle("on", v);
    idleCursor();
    if (v) { paint(); kick(); }
    // the phone's overlay: the viewer's top bar and the clip's pill come and go with it, by a tap or its own timer
    if (opts.onShown && bar.classList.contains("ov")) { try { opts.onShown(v); } catch (_) { /* the caller's */ } }
  };
  const keyFocus = () => { try { return !!bar.querySelector(":focus-visible") || playB.matches(":focus-visible"); } catch (_) { return false; } };
  const arm = () => {
    clearTimeout(hideT);
    hideT = 0;
    const stays = () => (!opts.desk && (isAud || el.paused)) || drag || hover || ratesOpen || keyFocus() || dead;
    if (stays()) return;
    hideT = setTimeout(() => { hideT = 0; if (!stays() && !uiOn) setOn(false); }, opts.desk ? BOARD_BAR_MS : PLAYER_HIDE_MS);
  };
  /** The viewer's controls came (`v`) or went. A bar still counting down after its own action goes when that ends. */
  const held = (v) => {
    uiOn = v;
    if (v) { if (ready() && !dead) setOn(true); }
    else if (!hideT && !drag && !hover && !ratesOpen && !keyFocus()) setOn(false);
  };
  /** Something happened (mouse moved, a tap, a key, play / pause): show the bar and start the countdown again. */
  const poke = () => { if (dead) return; lastPoke = Date.now(); if (ready()) setOn(true); arm(); };
  const hide = () => { clearTimeout(hideT); hideT = 0; setOn(false); };
  let wasReady = false;
  const sync = () => {
    const r = ready();
    bar.hidden = !r;
    playB.hidden = !r;
    if (!r) { closeRates(true); sayOff(); clearTimeout(hideT); hideT = 0; hover = false; on = false; bar.classList.remove("on"); playB.classList.remove("on"); slide.classList.remove("vp-idle"); }
    else if (!wasReady) poke(); // the first moment there is something to show: the bar comes with it
    wasReady = r;
    applyLoop();
    paint();
    paintBuf();
    notify();
  };

  // ---- seeking: one request at a time while dragging; the last wanted time goes out when the one in flight is done
  const seekTo = (s) => {
    if (el.seeking) { seekWant = s; return; }
    seekWant = null;
    try { if (drag && el.fastSeek) el.fastSeek(s + T0); else el.currentTime = s + T0; } catch (_) { /* no source */ }
  };
  el.addEventListener("seeked", () => {
    lastPF = 0;
    if (seekWant != null) { const s = seekWant; seekWant = null; jump(s); }
    paint(); paintBuf();
  });

  const play = () => { const p = el.play(); if (p && p.catch) p.catch(() => {}); };
  const toggle = () => {
    if (!ready()) return false;
    if (el.paused) { intoRange(); play(); } else { autoPlay = false; el.pause(); }
    poke();
    return true;
  };

  // ---- the loop while playing: every presented frame (requestVideoFrameCallback; requestAnimationFrame where there is none)
  // is checked against B. The frame that would be shown at or after B is not: the video goes back to A one frame early.
  // The length of a frame comes from the video's own frame times (1/30 s until it has played), measured at 1× and slower only:
  // faster than that the screen skips frames, and two presented in a row are further apart than a frame.
  let fd = 1 / 30, lastMT = -1, lastPF = 0, wid = 0;
  const hasVFC = !isAud && typeof el.requestVideoFrameCallback === "function";
  const unit = isAud ? 0.1 : null; // what `,` and `.` move by: 0.1 s on audio (the length of a frame, `fd`, on video)
  const checkLoop = (m) => {
    if (!rangeOn() || el.loop || el.paused || el.seeking || drag || !dur()) return;
    if (m - T0 + fd >= R1() - 0.0005) {
      if (loopOn) { seekWant = null; jump(A()); }
      else { el.pause(); jump(R1()); } // a window without the loop ends at its end
    }
  };
  const tick = (now, meta) => {
    wid = 0;
    if (dead) return;
    if (meta) {
      if (lastPF && meta.presentedFrames - lastPF === 1 && el.playbackRate <= 1) { const dt = meta.mediaTime - lastMT; if (dt > 0.004 && dt < 0.25) fd = dt; }
      lastMT = meta.mediaTime; lastPF = meta.presentedFrames;
    }
    checkLoop(meta ? meta.mediaTime : el.currentTime);
    watch();
  };
  // (audio: a timer, 20 ms; it also goes on while the page is hidden, slowed by the browser, and `timeupdate` is the net below that)
  const watch = () => {
    if (wid || dead || el.paused) return;
    wid = isAud ? setTimeout(tick, 20) : hasVFC ? el.requestVideoFrameCallback(tick) : requestAnimationFrame(tick);
  };
  const unwatch = () => {
    if (!wid) return;
    if (isAud) clearTimeout(wid); else if (hasVFC) el.cancelVideoFrameCallback(wid); else cancelAnimationFrame(wid);
    wid = 0;
  };

  // A window starts where it was asked to (once; again from its start when the source was loaded anew)
  let firstStart = opts.start > 0 ? opts.start : 0, autoPlay = !!opts.autoplay;
  const winStart = () => {
    jump(clamp(firstStart, 0, Math.max(0, dur() - 0.05)));
    firstStart = 0;
    paint();
  };
  /** Play without a tap on play. Refused for want of a tap (a phone), a video goes on muted: the mute button gives the sound. */
  const playByItself = () => {
    const p = el.play();
    if (p && p.catch) p.catch((e) => {
      if (dead || isAud || el.muted || !e || e.name !== "NotAllowedError") return;
      el.muted = true; // (not saved: the person did not ask for it, the next video tries with sound)
      const q = el.play();
      if (q && q.catch) q.catch(() => { el.muted = mutedPref(); });
    });
  };
  const evs = {
    loadedmetadata: () => { sync(); if (inWin) winStart(); if (autoPlay) playByItself(); }, emptied: sync, error: sync, durationchange: sync, loadeddata: sync,
    play: () => { intoRange(); paint(); poke(); kick(); watch(); }, pause: () => { paint(); poke(); }, ended: () => {
      // (a whole-video range loops in the browser and does not get here)
      if (loopOn && dur()) { seekWant = null; jump(A()); play(); }
      paint(); poke();
    },
    timeupdate: () => { if (!raf) paint(); checkLoop(el.currentTime); }, progress: paintBuf, volumechange: paint,
  };
  for (const k of Object.keys(evs)) el.addEventListener(k, evs[k]);
  sync();
  if (!el.paused) watch();

  // ---- the zoom
  const reducedMotion = () => !!(window.matchMedia && matchMedia("(prefers-reduced-motion: reduce)").matches);
  /**
   * Go to the range `to` (null: the whole video) in `ms`, the time `th` keeping its place on the track (on the way back that
   * place moves to where `th` is on the whole bar). The width goes by a factor, not a difference: a ×100 zoom would otherwise
   * be nearly over in its first frames.
   */
  const startTween = (to, th, ms) => {
    const d = dur(), from = win();
    tween = null;
    if (!d || reducedMotion()) { view = to; return; }
    const f0 = fracOf(th);
    tween = { from, to, th, f0, f1: to ? f0 : clamp(th / d, 0, 1), t0: performance.now(), ms };
    view = { v0: from.v0, w: from.w };
  };
  const stepTween = (now) => {
    const m = tween, d = dur(), e = clamp((now - m.t0) / m.ms, 0, 1);
    if (e >= 1 || !d) { view = d ? m.to : null; tween = null; return; }
    const k = 1 - (1 - e) ** 3, w = m.from.w * ((m.to ? m.to.w : d) / m.from.w) ** k, f = m.f0 + (m.f1 - m.f0) * k;
    view = { v0: clamp(m.th - f * w, 0, Math.max(0, d - w)), w };
  };
  /** The end of the track whose zone the pointer is in (-1, 1; 0: neither) and how deep: 0 at the inner side, 1 at the end. */
  const edgeAt = () => {
    const r = track.getBoundingClientRect(), zone = drag.type === "touch" ? EDGE_TOUCH : EDGE_DESK;
    const l = (r.left + zone - drag.x) / zone, rt = (drag.x - (r.right - zone)) / zone, depth = Math.max(l, rt);
    return { side: depth <= 0 ? 0 : rt > l ? 1 : -1, depth };
  };
  /** Zoom around what is held; false when the video is too short for it. */
  const zoomIn = () => {
    const d = dur(), w = track.getBoundingClientRect().width * ZOOM_SPP;
    if (!w || d / w < ZOOM_MIN) return false;
    holdOn();
    drag.zx = drag.x;
    drag.edge0 = edgeAt().side;
    startTween({ v0: clamp(drag.t - fracOf(drag.t) * w, 0, d - w), w }, drag.t, ZOOM_IN_MS);
    if (drag.type !== "mouse" && navigator.vibrate) { try { navigator.vibrate(10); } catch (_) { /* refused */ } }
    return true;
  };
  /** A zoomed bar flows toward the end the pointer is at or past; true when the range moved. */
  const flow = (now) => {
    const { side, depth } = edgeAt();
    if (side !== drag.edge0) drag.edge0 = 0;
    // (a pointer that was in the zone when the bar zoomed rests there: it flows only once it is pushed further that way)
    if (!side || (side === drag.edge0 && side * (drag.x - drag.zx) <= DWELL_PX)) return false;
    const d = dur(), r = track.getBoundingClientRect(), k = Math.min(depth, 2), dt = clamp((now - drag.lastF) / 1000, 0, 0.05);
    const at = clamp((drag.x + drag.offX - r.left) / r.width, 0, 1), to = view.v0 + side * SCROLL_RATE * view.w * k * k * dt;
    // it stops at the video's ends, and where what is held can go no further (a handle LOOP_MIN from the other one)
    const lo = drag.h === "b" ? Math.min(d, A() + LOOP_MIN) : 0, hi = drag.h === "a" ? Math.max(0, B() - LOOP_MIN) : d;
    const v0 = side > 0 ? Math.max(view.v0, Math.min(to, hi - at * view.w, d - view.w)) : Math.min(view.v0, Math.max(to, lo - at * view.w, 0));
    if (v0 === view.v0) return false;
    view = { v0, w: view.w };
    return true;
  };
  /** Put what is held where the pointer is, through the range in view. */
  const place = () => {
    const x = timeAt(drag.x + drag.offX), was = drag.t;
    if (drag.h === "a") { setRange(clamp(x, 0, Math.max(0, B() - LOOP_MIN)), lb); drag.t = A(); }
    else if (drag.h === "b") { const d = dur(); setRange(la, clamp(x, Math.min(d, A() + LOOP_MIN), d)); drag.t = B(); }
    else drag.t = x;
    if (Math.abs(drag.t - was) >= 0.001) seekTo(drag.t);
  };
  // Every frame while something is held that may still zoom, and while the range is on its way: the pointer may rest (to zoom,
  // or at an end to flow) and sends nothing then.
  const frame = (now) => {
    zraf = 0;
    if (dead) return;
    let moved = false;
    if (drag && !drag.zoomed && now - drag.dwellT >= ZOOM_DWELL_MS) { drag.zoomed = zoomIn() ? true : "never"; moved = drag.zoomed === true; }
    if (tween) { stepTween(now); moved = true; }
    else if (drag && view) moved = flow(now) || moved;
    if (drag) drag.lastF = now;
    if (moved) {
      if (drag) place();
      paintBuf();
      paint();
    }
    if (tween || (drag && drag.zoomed !== "never")) run();
  };
  const run = () => { if (!zraf && !dead) zraf = requestAnimationFrame(frame); };

  // ---- the scrub bar: a click moves, a drag scrubs (the video shows the frame under the finger / pointer);
  // a drag that starts on a handle (A / B, while the loop is on) moves that end of the range, the video showing its frame
  scrub.addEventListener("pointerdown", (e) => {
    if (e.button > 0 || !dur() || drag) return;
    const he = loopOn && e.target.closest ? e.target.closest(".vb-h") : null, h = he ? he.dataset.h : null;
    if (h && lastTap && lastTap.h === h && Date.now() - lastTap.t < 400) { // a second tap: that end goes back to the end of the bar
      lastTap = null;
      if (h === "a") setRange(null, lb); else setRange(la, null);
      poke();
      return;
    }
    scrub.setPointerCapture(e.pointerId);
    if (view) { view = tween = null; paintBuf(); paint(); } // pressed on the way back: the whole bar at once
    const now = performance.now();
    drag = { id: e.pointerId, h, type: e.pointerType, x0: e.clientX, x: e.clientX, offX: 0, moved: false, hold: false, was: !el.paused,
      zoomed: false, dwellX: e.clientX, dwellT: now, lastF: now };
    if (h) {
      drag.t = h === "a" ? A() : B();
      const r = track.getBoundingClientRect();
      drag.offX = r.left + r.width * fracIn(drag.t) - e.clientX; // where on the handle it was taken, in px: it stays under the pointer
    } else drag.t = timeAt(e.clientX);
    ruler.textContent = rulerKey = "";
    drag.holdT = setTimeout(holdOn, HOLD_MS);
    if (drag.was) el.pause();
    seekTo(drag.t);
    paint();
    poke();
    run();
  });
  scrub.addEventListener("pointermove", (e) => {
    if (!drag || drag.id !== e.pointerId) return;
    drag.x = e.clientX;
    if (Math.abs(e.clientX - drag.x0) > HOLD_PX) { drag.moved = true; holdOn(); }
    if (Math.abs(e.clientX - drag.dwellX) > DWELL_PX) { drag.dwellX = e.clientX; drag.dwellT = performance.now(); }
    place();
    paint();
  });
  const dragEnd = (e) => {
    if (!drag || drag.id !== e.pointerId) return;
    const d = drag;
    drag = null;
    holdOff(d);
    const up = e.type === "pointerup";
    if (d.h) {
      if (up && !d.moved && d.zoomed !== true) lastTap = { h: d.h, t: Date.now() }; // (a press that zoomed is not a tap)
      seekWant = null;
      if (d.was) { jump(A()); play(); } // it played before: from A
      else if (up) jump(d.t);           // it was paused: the frame of the handle stays
    } else {
      if (up) { seekWant = null; jump(d.t); }
      // a place outside [A, B) shows that frame and stays paused; Play goes to A
      if (d.was && (!loopOn || (d.t >= A() - 0.05 && d.t < B()))) play();
    }
    if (e.pointerType === "mouse") { scrub.blur(); if (document.activeElement && bar.contains(document.activeElement)) document.activeElement.blur(); } // the arrows go back to "previous / next item"
    if (view) { startTween(null, d.t, ZOOM_OUT_MS); paintBuf(); run(); }
    paint();
    poke();
  };
  scrub.addEventListener("pointerup", dragEnd);
  scrub.addEventListener("pointercancel", dragEnd);
  scrub.addEventListener("contextmenu", (e) => e.preventDefault()); // (a long press here is a hold, not a menu)
  scrub.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -5, ArrowDown: -5, ArrowRight: 5, ArrowUp: 5 }[e.key];
    let to = null;
    if (step !== undefined) to = pos() + step; else if (e.key === "Home") to = 0; else if (e.key === "End") to = dur();
    if (to === null || !dur()) return;
    e.preventDefault();
    e.stopPropagation();
    seekTo(clamp(to, 0, dur()));
    poke();
  });

  // ---- buttons
  const press = (b, fn) => {
    b.addEventListener("click", (e) => { fn(e); poke(); if (e.detail > 0) b.blur(); }); // after a mouse click the keys are the viewer's again
    b.addEventListener("keyup", (e) => { if (e.key === " ") e.preventDefault(); });      // Space is the viewer's play / pause; a button must not click on it too
  };
  press(playB, toggle);
  press(muteB, () => { el.muted = !el.muted; if (isAud) audioMuted = el.muted; else setVideoMutedPref(el.muted); });
  // (`detail` 0 = from the keyboard: the focus goes into the strip, and back to the button after a choice)
  press(rateB, (e) => {
    if (ratesOpen) return closeRates();
    openRates();
    if (e.detail === 0) cells[PLAYER_RATES.indexOf(rate)].focus({ preventScroll: true });
  });
  for (const c of cells) press(c, (e) => {
    if (!setRate(Number(c.dataset.r))) return;
    closeRates();
    if (e.detail > 0) rateB.blur();
  });
  press(loopB, () => setLoopOn(!loopOn));
  const resetLoop = () => setRange(null, null);
  press(resetB, resetLoop);
  const full = () => {
    if (document.fullscreenElement || document.webkitFullscreenElement) { (document.exitFullscreen || document.webkitExitFullscreen).call(document); return; }
    if (slide.requestFullscreen) { const p = slide.requestFullscreen(); if (p && p.catch) p.catch(() => {}); }
    else if (slide.webkitRequestFullscreen) slide.webkitRequestFullscreen();
    else if (el.webkitEnterFullscreen) el.webkitEnterFullscreen(); // iPhone: only the video itself
  };
  if (fullB) press(fullB, full);
  const onFull = () => paint();
  document.addEventListener("fullscreenchange", onFull);
  document.addEventListener("webkitfullscreenchange", onFull);

  // ---- the desktop keys (the viewer passes them on): I / O put A / B at the position, L the loop, Backspace the whole video,
  // , and . one frame (paused), < and > (Shift with them) one speed slower / faster, Shift+← / → one second.
  // Returns true when the key was this bar's.
  const stepBy = (dt, stay) => {
    const d = dur(), base = seekWant != null ? seekWant : pos();
    if (!d) return;
    let lo = 0, hi = d;
    if (stay && loopOn && base >= A() - 0.05 && base < B()) { lo = A(); hi = Math.max(A(), B() - fd); } // a second step stays inside the range
    seekTo(clamp(base + dt, lo, hi));
  };
  const key = (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey || !ready() || !dur()) return false;
    const k = e.key;
    if (e.shiftKey && (k === "ArrowLeft" || k === "ArrowRight")) { stepBy(k === "ArrowRight" ? 1 : -1, true); poke(); return true; }
    // (the key's own character tells Shift+, from a frame step: "<", not ",")
    if (k === "<" || k === ">") {
      if (e.repeat) return true;
      const to = PLAYER_RATES[PLAYER_RATES.indexOf(rate) + (k === ">" ? 1 : -1)];
      if (to !== undefined && setRate(to)) { poke(); sayRate(); }
      return true;
    }
    if (k === "," || k === ".") { autoPlay = false; if (!el.paused) el.pause(); const u = unit || fd; stepBy(k === "." ? u : -u, false); poke(); return true; }
    const lk = k.length === 1 ? k.toLowerCase() : k;
    if (lk !== "i" && lk !== "o" && lk !== "l" && lk !== "Backspace") return false;
    if (e.repeat) return true;
    if (lk === "l") setLoopOn(!loopOn);
    else if (lk === "Backspace") resetLoop();
    else {
      const c = pos();
      if (!loopOn) setLoopOn(true); // placing an end asks for a loop
      if (lk === "i") setRange(Math.min(c, Math.max(0, B() - LOOP_MIN)), lb); else setRange(la, Math.max(c, Math.min(dur(), A() + LOOP_MIN)));
    }
    poke();
    return true;
  };

  /** The open speed strip's keys, on any viewer (before the viewer's own): Esc closes it; the arrows move inside it. */
  const ratesKey = (e) => {
    if (!ratesOpen || e.ctrlKey || e.metaKey || e.altKey) return false;
    if (e.key === "Escape") { closeRates(); return true; }
    const i = cells.indexOf(e.target);
    const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key];
    if (i < 0 || step === undefined || e.shiftKey) return false;
    cells[clamp(i + step, 0, cells.length - 1)].focus();
    return true;
  };

  // ---- the screen: a mouse moving over the slide shows the bar; a click on the video plays / pauses (as the browser's own controls did);
  // a tap on the video (a finger) shows or hides the bar. Gestures that start on the video or the bar are not the viewer's (4-viewer.js).
  slide.addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse") return;
    if (opts.desk) { // the viewer decides when the bar shows; a moving mouse only brings its pointer back
      clearTimeout(curIdle);
      curIdle = setTimeout(() => { curIdle = 0; idleCursor(); }, BOARD_BAR_MS);
      idleCursor();
      return;
    }
    if (Date.now() - lastPoke > 120) poke();
  });
  bar.addEventListener("pointerenter", (e) => { if (e.pointerType === "mouse") { hover = true; clearTimeout(hideT); } });
  bar.addEventListener("pointerleave", (e) => { if (e.pointerType === "mouse") { hover = false; arm(); } });
  bar.addEventListener("pointerdown", () => poke());
  // a phone: play / pause moves to the middle of the slide (outside the bar, whose transform would hold it) and back
  const phone = !isAud && !opts.desk && window.matchMedia ? matchMedia(PLAYER_PHONE) : null;
  const layout = () => {
    const ov = !!(phone && phone.matches);
    bar.classList.toggle("ov", ov);
    playB.classList.toggle("vb-center", ov);
    if (ov) slide.appendChild(playB); else bar.prepend(playB);
  };
  layout();
  if (phone) phone.addEventListener("change", layout);
  // (in the bar the button is under the bar's own listeners)
  playB.addEventListener("pointerenter", (e) => { if (e.pointerType === "mouse" && playB.parentNode === slide) { hover = true; clearTimeout(hideT); } });
  playB.addEventListener("pointerleave", (e) => { if (e.pointerType === "mouse" && playB.parentNode === slide) { hover = false; arm(); } });
  playB.addEventListener("pointerdown", () => poke());
  el.addEventListener("pointerdown", (e) => { mouseLast = e.pointerType === "mouse"; eatClick = e === dismissed; });
  el.addEventListener("click", () => {
    if (!ready()) return;
    if (eatClick) { eatClick = false; return; } // (this press closed the speed strip)
    if (mouseLast) toggle();
    else if (on) hide();
    else poke();
  });

  const ctl = {
    press,
    el: bar, track, over: q(".vb-over"), extra: q(".vb-extra"), clip: clipSlot, video: el, origin: Math.round(T0 * 1000), windowed: inWin,
    toggle, poke, show: poke, hide, held, paint, dur, fracOf, timeAt, rulerTicks, key,
    /** The range the track shows while it is zoomed, {v0, w} in ms; null: the whole video. */
    view: () => (view ? { v0: Math.round(view.v0 * 1000), w: Math.round(view.w * 1000) } : null),
    /** The controls are the phone's overlay on a video that can be played now; and whether they are showing. */
    overlay: () => !!(phone && phone.matches) && !bar.hidden,
    shown: () => on,
    /** {on, a, b, dur, narrow}: the loop's range in ms (`narrow`: it is not the whole video, the capsule with ↺ and the clip slot shows). With a window the times count from its start (`origin`). */
    getLoop,
    /** Set the range in ms (null: the start / the end). It is kept at least 0.5 s long; the loop is not switched on by it. */
    setLoop: (a, b) => setRange(a == null ? null : a / 1000, b == null ? null : b / 1000),
    setLoopOn, resetLoop,
    /** The speed (one of PLAYER_RATES); `setRate` returns false for another value or one the browser refuses. */
    getRate: () => rate,
    setRate,
    ratesKey,
    destroy() {
      closeRates(true);
      sayOff();
      dead = true;
      clearTimeout(hideT);
      clearTimeout(curIdle);
      if (drag) holdOff(drag);
      if (raf) cancelAnimationFrame(raf);
      if (zraf) cancelAnimationFrame(zraf);
      unwatch();
      if (capSizes) capSizes.disconnect();
      document.removeEventListener("fullscreenchange", onFull);
      document.removeEventListener("webkitfullscreenchange", onFull);
      if (phone) phone.removeEventListener("change", layout);
      for (const k of Object.keys(evs)) el.removeEventListener(k, evs[k]);
    },
  };
  bar.player = ctl; // (the page's tests and C4 reach the controller through the bar)
  return ctl;
}
