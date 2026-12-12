"use strict";
// Test driver around web/js/net.js with the same commands and events as the
// Rust driver (net/examples/netpeer.rs). Used in headless Edge
// (net_page.html) and in Node (net/tests/interop.mjs, "node" peers).
//   const drive = makeDriver(HNet, (event) => ...);  drive({ cmd: "connect", ... });
function makeDriver(HNet, out) {
  const { unhex } = HNet._;
  let net = null, cfg = null;
  const recv = new Map();      // stream -> { peer, size, seed, got, bad, gaps, mismatches, stale, tag, tFirst, nextReport, done }
  // Every request ("want") for a blob gets a new transport stream id (tag),
  // like a repeated request in the sync layer: two requests can be in flight
  // for one blob (a want sent on a session whose peer_up we had not handled
  // yet, then the resume on that peer_up), and chunks of the superseded one
  // must not count as this one's.
  const tags = new Map();      // tag -> stream
  let nextTag = 0;
  const seq = new Map();       // peer -> { next, t0, ok }
  const senders = new Map();   // stream -> generation
  const senderTasks = new Set(); // in-flight sendBlob() promises
  const up = new Map();        // peer -> current path
  const RELAY_BLOB_CAP = 10 * 1024 * 1024; // keep in step with web/js/net.js
  let gen = 0;
  const now = () => (globalThis.performance ? performance.now() : Date.now());

  // Ask the sender for `stream` from what we have, under a new tag.
  function ask(n, stream) {
    const r = recv.get(stream);
    r.tag = ++nextTag;
    tags.set(r.tag, stream);
    n.send(r.peer, { t: "want", stream, tag: r.tag, offset: r.got, size: r.size, seed: r.seed, pace_ms: r.paceMs });
  }
  // Ask for the missing part of every incomplete incoming blob that the
  // current path may carry. Over-cap streams wait for the direct path: the
  // relay would close the connection if we put them on the tunnel.
  function resumeRecv(n, peer, path, overCapOnly) {
    for (const [stream, r] of recv) {
      if (r.peer !== peer || r.done) continue;
      const over = r.size > RELAY_BLOB_CAP;
      if ((overCapOnly && !over) || (over && path !== "direct")) continue;
      ask(n, stream);
      out({ ev: "blob_resume", stream, offset: r.got, tag: r.tag });
    }
  }

  // Deterministic bytes by position (same as fill() in netpeer.rs); offsets are multiples of 4.
  function fill(seed, offset, buf) {
    for (let k = 0; k < buf.length; k += 4) {
      const i = offset + k;
      const w = Math.floor(i / 4) >>> 0;
      let x = Math.imul((w + seed) >>> 0, 2654435761) >>> 0;
      x ^= x >>> 15;
      x = Math.imul(x, 2246822519) >>> 0;
      x ^= x >>> 13;
      buf[k] = x & 255;
      if (k + 1 < buf.length) buf[k + 1] = (x >>> 8) & 255;
      if (k + 2 < buf.length) buf[k + 2] = (x >>> 16) & 255;
      if (k + 3 < buf.length) buf[k + 3] = (x >>> 24) & 255;
    }
  }

  // Inverse of the word mix in fill(): the w + seed a 4-byte word came from.
  function unmix(x) {
    const inv = (a) => { let y = a; for (let i = 0; i < 5; i++) y = Math.imul(y, (2 - Math.imul(a, y)) >>> 0) >>> 0; return y; };
    x = (x ^ (x >>> 13) ^ (x >>> 26)) >>> 0;
    x = Math.imul(x, inv(2246822519)) >>> 0;
    x = (x ^ (x >>> 15) ^ (x >>> 30)) >>> 0;
    return Math.imul(x, inv(2654435761)) >>> 0;
  }
  // Diagnosis of a chunk that is not what the receiver expected: which known
  // (stream, seed) and offset its bytes were filled from, if any.
  function locate(data, own) {
    if (data.length < 4) return null;
    const v = unmix((data[0] | (data[1] << 8) | (data[2] << 16) | (data[3] << 24)) >>> 0);
    // Own stream first: seeds are additive, so other streams' bytes are shifted copies.
    for (const [stream, r] of [...recv].sort(([a], [b]) => (a !== own) - (b !== own) || a - b)) {
      const off = ((v - r.seed) >>> 0) * 4;
      if (off > 2 ** 31) continue;
      const exp = new Uint8Array(data.length);
      fill(r.seed, off, exp);
      if (exp.every((b, i) => b === data[i])) return { stream, seed: r.seed, offset: off };
    }
    return "unknown";
  }

  async function open(c) {
    up.clear();
    const room = await HNet.secretsFromDk(unhex(c.dk));
    const secrets = c.psk_dk ? { room: room.room, psk: (await HNet.secretsFromDk(unhex(c.psk_dk))).psk } : room;
    const t = c.timeouts || {};
    const map = { peer_timeout: "peerTimeout", leave_grace: "leaveGrace", rto: "rto", ice: "ice", direct_retry: "directRetry", direct_stall: "directStall", handshake: "handshake", reconnect_max: "reconnectMax", peer_keepalive: "peerKeepalive" };
    const timeouts = {};
    for (const [k, v] of Object.entries(t)) if (map[k]) timeouts[map[k]] = v;
    const n = await HNet.connect({ relay: c.relay, secrets, device: c.device, kind: "web", instance: c.inst, stun: c.stun || null, direct: c.direct !== false, timeouts, ...(c.tuning || {}) });
    n.on("relay", (e) => out({ ev: "relay", up: e.up, reason: e.reason }));
    n.on("duplicate", () => out({ ev: "dup" }));
    n.on("auth_failed", (e) => out({ ev: "auth_failed", peer: e.peer, detail: e.detail, count: e.count }));
    n.on("notice", (e) => out({ ev: "notice", text: e.text }));
    n.on("path", (e) => {
      const prev = up.get(e.peer);
      up.set(e.peer, e.path);
      out({ ev: "path", peer: e.peer, path: e.path });
      // A stream that was waiting for the direct path can start now.
      if (e.path === "direct" && prev !== "direct") resumeRecv(n, e.peer, e.path, true);
    });
    n.on("peer_down", (e) => { up.delete(e.peer); out({ ev: "peer_down", peer: e.peer, reason: e.reason }); });
    n.on("peer_up", (e) => {
      up.set(e.peer, e.path);
      out({ ev: "peer_up", peer: e.peer, device: e.device, kind: e.kind, path: e.path });
      resumeRecv(n, e.peer, e.path, false);
    });
    n.on("message", ({ peer, msg }) => {
      if (msg.t === "seq") {
        let s = seq.get(peer);
        if (!s) { s = { next: 0, t0: now(), ok: true }; seq.set(peer, s); }
        if (msg.i !== s.next) { s.ok = false; out({ ev: "seq_error", peer, want: s.next, got: msg.i }); }
        s.next = msg.i + 1;
      } else if (msg.t === "seq_end") {
        const s = seq.get(peer) || { next: 0, t0: now(), ok: true };
        seq.delete(peer);
        out({ ev: "seq_done", peer, n: s.next, ok: s.ok && s.next === msg.n, ms: Math.round(now() - s.t0) });
      } else if (msg.t === "want") {
        startBlob(peer, msg.stream, msg.tag ?? msg.stream, msg.offset, msg.size, msg.seed, msg.pace_ms || 0);
      }
    });
    n.on("blob", ({ peer, stream: tag, offset, data }) => {
      const stream = tags.get(tag);
      const r = recv.get(stream);
      if (!r || r.peer !== peer || r.done) return;
      if (tag !== r.tag) {
        if (++r.stale === 1) out({ ev: "blob_stale", stream, tag, current: r.tag, offset });
        return;
      }
      if (offset !== r.got) {
        r.bad++;
        if (++r.gaps <= 3) out({ ev: "blob_gap", stream, want: r.got, got: offset, len: data.length, src: locate(data, stream) });
        return;
      }
      const exp = new Uint8Array(data.length);
      fill(r.seed, offset, exp);
      for (let i = 0; i < exp.length; i++) {
        if (exp[i] !== data[i]) {
          r.bad++;
          if (++r.mismatches <= 3) out({ ev: "blob_bad", stream, offset, len: data.length, first_diff: i, src: locate(data, stream) });
          break;
        }
      }
      if (r.tFirst === null) r.tFirst = now();
      r.got += data.length;
      if (r.got >= r.nextReport) { out({ ev: "blob_progress", stream, got: r.got }); r.nextReport += 4 << 20; }
      if (r.got >= r.size) {
        r.done = true;
        const ms = now() - r.tFirst;
        out({ ev: "blob_done", stream, size: r.size, ok: r.bad === 0, bad: r.bad, gaps: r.gaps, mismatches: r.mismatches, stale: r.stale, ms: Math.round(ms), mb_s: Math.round((r.size / 1048576) / (ms / 1000) * 10) / 10, stats: n.stats });
      }
    });
    out({ ev: "connected", id: n.id });
    return n;
  }

  // `stream` names the blob, `tag` is the transport stream id of this
  // request; a newer request for the same blob stops the older sender.
  // `paceMs`: pause after each 64 KiB chunk, so a test can act mid-transfer.
  function startBlob(peer, stream, tag, from, size, seed, paceMs) {
    const task = sendBlob(peer, stream, tag, from, size, seed, paceMs);
    senderTasks.add(task);
    task.then(() => senderTasks.delete(task), () => senderTasks.delete(task));
  }
  // Stop every sender before a restart closes the old Net. A sender left on
  // the old session would keep using its old offset after the receiver asked
  // the new session to resume, which looks like a gap or duplicate stream.
  async function stopSenders() {
    senders.clear();
    await Promise.allSettled([...senderTasks]);
  }

  async function sendBlob(peer, stream, tag, from, size, seed, paceMs) {
    const g = ++gen;
    senders.set(stream, g);
    out({ ev: "blob_send_start", stream, tag, offset: from });
    let off = from;
    while (off < size) {
      if (senders.get(stream) !== g || !net) { out({ ev: "blob_send_stop", stream, tag, offset: off, why: net ? "superseded" : "closed" }); return; }
      const len = Math.min(65536, size - off);
      const buf = new Uint8Array(len);
      fill(seed, off, buf);
      try { await net.sendBlob(peer, tag, off, buf, { timeout: 1000 }); off += len; } catch (e) { if (e.message !== "WouldBlock") return; continue; }
      if (paceMs) await new Promise((r) => setTimeout(r, paceMs));
    }
    out({ ev: "blob_queued", stream, stats: net && net.stats });
  }

  return async function drive(c) {
    try {
      switch (c.cmd) {
        case "connect": cfg = c; net = await open(c); break;
        case "restart": case "close": {
          const old = net; net = null;
          await stopSenders();
          if (old) await old.close();
          out({ ev: "closed" });
          if (c.cmd === "restart") { await new Promise((r) => setTimeout(r, c.down_ms || 0)); net = await open(cfg); }
          break;
        }
        case "send_many": {
          for (let i = 0; i < c.n; i++) net.send(c.peer, { t: "seq", i, pad: "x".repeat(i % 50) });
          net.send(c.peer, { t: "seq_end", n: c.n });
          out({ ev: "sent_many", n: c.n });
          break;
        }
        case "blob_expect": {
          recv.set(c.stream, { peer: c.peer, size: c.size, seed: c.seed, paceMs: c.pace_ms || 0, got: 0, bad: 0, gaps: 0, mismatches: 0, stale: 0, tag: 0, tFirst: null, nextReport: 0, done: false });
          const over = c.size > RELAY_BLOB_CAP;
          if (net && (!over || up.get(c.peer) === "direct")) ask(net, c.stream);
          break;
        }
        case "blob_reask": {
          // Ask again while the first request is in flight (test: what a
          // resume on a late-read peer_up does).
          const r = recv.get(c.stream);
          if (net && r && !r.done) { ask(net, c.stream); out({ ev: "blob_resume", stream: c.stream, offset: r.got, tag: r.tag }); }
          break;
        }
        case "set_direct": if (net) net.setDirect(c.on !== false); break;
        case "block_udp": if (net) net.test.blockDirect(c.on !== false); break;
        case "relay_reconnect": if (net) net.test.relayReconnect(); break;
        case "pair_offer": {
          const o = await HNet.pairOffer({ relay: c.relay, bundle: c.bundle, code: c.code, expiry: c.expiry_ms || 600000 });
          out({ ev: "pair_code", code: o.code });
          o.done.then((j) => out({ ev: "pair_result", role: "offer", ok: true, kind: j.kind, name: j.name }), (e) => out({ ev: "pair_result", role: "offer", ok: false, error: e.message }));
          break;
        }
        case "pair_join":
          HNet.pairJoin({ relay: c.relay, code: c.code, name: "web-new", timeout: c.timeout_ms || 60000 })
            .then((b) => out({ ev: "pair_result", role: "join", ok: true, bundle: b }), (e) => out({ ev: "pair_result", role: "join", ok: false, error: e.message }));
          break;
        case "stats": out({ ev: "stats", stats: net && net.stats }); break;
        case "exit": { const old = net; net = null; await stopSenders(); if (old) await old.close(); out({ ev: "exit" }); break; }
      }
    } catch (e) {
      out({ ev: "driver_error", cmd: c.cmd, error: String(e && e.stack || e) });
    }
  };
}
if (typeof module !== "undefined" && module.exports) module.exports = makeDriver;
