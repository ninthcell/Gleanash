// ------------------------------------------------------------------ the library's relay, pure rules
// The library record's `relay` (and `relay_old: [{url, until}]`) is the relay this
// device follows; the device's own `meta.relay` is only a cache of it. No globals
// here, so web/tests/parity.mjs and the device-list test run this file alone.
// The address spelling is the desktop's (`src/relaymove.rs` normalize / same_relay).

/** The address as the library stores it: no spaces, no trailing "/", scheme and host in lower case. */
function relayNorm(raw) {
  const r = String(raw == null ? "" : raw).trim();
  const m = /^(wss?):\/\/([^/?#\s@]+)([^?#\s]*)$/i.exec(r);
  if (!m) return r;
  return `${m[1].toLowerCase()}://${m[2].toLowerCase()}${m[3].replace(/\/+$/, "")}`;
}
/** The same relay under two spellings. */
const relaySame = (a, b) => !!relayNorm(a) && relayNorm(a) === relayNorm(b);
/**
 * An address this page can connect to: `wss://`, or `ws://` on this machine (local test relays).
 * Go is an https page, so another plain `ws://` cannot be opened; such a record value is not followed.
 */
function relayUsable(raw) {
  const r = relayNorm(raw);
  if (/^wss:\/\/[^/]+/.test(r)) return true;
  const m = /^ws:\/\/(\[::1\]|localhost|127(?:\.\d{1,3}){3})(?::\d+)?(?:\/|$)/.exec(r);
  return !!m;
}
/** What messages show of an address: `wss://` taken off. */
const relayHost = (raw) => relayNorm(raw).replace(/^wss?:\/\//, "").replace(/\/+$/, "");
/** `relay_old` of the library record read leniently: entries that are not `{url, until}` are skipped, at most 4 are taken. */
function relayOldList(v) {
  if (!Array.isArray(v)) return [];
  return v.filter((x) => x && typeof x.url === "string" && x.url.trim() && typeof x.until === "number").slice(0, 4).map((x) => ({ url: x.url, until: x.until }));
}
/**
 * The record's `relay` of the merged library meta, when this page can follow it: the normalized
 * address, else "" (none, or an address Go cannot open).
 */
function relayOfRecord(lib) {
  const r = lib && typeof lib.relay === "string" ? relayNorm(lib.relay) : "";
  return r && relayUsable(r) ? r : "";
}
/**
 * The device list's "on the old relay" mark: the device recorded a relay (it has finished a
 * first sync there) and it is not the library's one.
 */
const relayStale = (libRelay, deviceRelay) => !!libRelay && !!deviceRelay && !relaySame(libRelay, deviceRelay);
