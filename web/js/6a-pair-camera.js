// ------------------------------------------------------------------ pairing camera on phones and tablets
function canScanPairCode() {
  // Tablets can send a desktop user agent, including when a mouse is connected.
  return (ENV.ios || /Android|Mobile/.test(navigator.userAgent) || navigator.maxTouchPoints > 0) &&
    typeof navigator.mediaDevices?.getUserMedia === "function";
}

/** A QR carries the pairing link: its code, and the library's relay when it is not the build's (`r` with `m`). */
function pairFromQr(text) {
  let url;
  try { url = new URL(text); } catch (_) { return null; }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  const code = new URLSearchParams(url.hash.slice(1)).get("j");
  const c = code ? HNet.normalizeCode(code) : null;
  return c ? { code: c, ...pairRelayFromParams(url.hash) } : null;
}
const codeFromPairQr = (text) => (pairFromQr(text) || {}).code || null;

let pairQrDecoder;
function loadPairQrDecoder() {
  return pairQrDecoder ??= new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = GLEANASH_QR_DECODER;
    script.onload = () => resolve(window.jsQR);
    script.onerror = reject;
    document.head.append(script);
  }).catch((error) => { pairQrDecoder = null; throw error; });
}

/**
 * Each attempt owns its stream, including a grant that arrives after cancellation. `read` turns a QR's text into what was
 * looked for (default: a pairing link, `pairFromQr`; the relay scan of the sync screen reads `relayHitFromText`); `onCode(code, hit)`.
 */
function scanPairCode(video, { onCode, onInvalid, onError, onPause, read = pairFromQr }) {
  const life = new AbortController();
  let stream, timer;
  const stop = () => {
    life.abort();
    clearTimeout(timer);
    stream?.getTracks().forEach((track) => track.stop());
    video.srcObject = null;
  };
  const pause = () => { stop(); onPause(); };
  window.addEventListener("pagehide", pause, { signal: life.signal });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) pause();
  }, { signal: life.signal });

  const fail = () => { stop(); onError(); };
  const active = () => {
    if (life.signal.aborted) return false;
    if (video.isConnected) return true;
    stop();
    return false;
  };
  async function run() {
    stream = await navigator.mediaDevices.getUserMedia({
      video: { facingMode: { ideal: "environment" }, width: { ideal: 640 }, height: { ideal: 640 } },
      audio: false,
    });
    if (!active()) { stop(); return; }
    for (const track of stream.getVideoTracks()) track.addEventListener("ended", fail, { signal: life.signal });
    video.srcObject = stream;
    const [decode] = await Promise.all([loadPairQrDecoder(), video.play()]);
    if (!active()) return;
    const canvas = document.createElement("canvas");
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    const scan = () => {
      if (!active()) return;
      try {
        const w = video.videoWidth, h = video.videoHeight;
        if (w && h && video.readyState >= 2) {
          const scale = Math.min(1, 640 / Math.max(w, h));
          const width = Math.max(1, Math.round(w * scale)), height = Math.max(1, Math.round(h * scale));
          if (canvas.width !== width || canvas.height !== height) { canvas.width = width; canvas.height = height; }
          ctx.drawImage(video, 0, 0, width, height);
          const qr = decode(ctx.getImageData(0, 0, width, height).data, width, height, { inversionAttempts: "dontInvert" });
          if (qr) {
            const pair = read(qr.data);
            if (pair) { stop(); onCode(pair.code, pair); return; }
            onInvalid();
          }
        }
      } catch (_) { fail(); return; }
      timer = setTimeout(scan, 160);
    };
    scan();
  }
  run().catch(() => { if (active()) fail(); });
  return stop;
}
