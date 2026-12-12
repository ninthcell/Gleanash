// v4 unit tests of web/js/net.js under Node 22+: the shared PQC handshake
// vector (pqc/tests/vectors_v4.json), the session frames (net/tests/vectors_v4.json),
// wrong PSK, replayed / reordered / tampered frames, flow control, pairing
// codes. ML-KEM and the HPKE key schedule come from the same wasm module the app loads.
//   node web/tests/net_unit.mjs
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { HCore, loadCore } from "./core_harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const HNet = createRequire(import.meta.url)(path.join(here, "..", "js", "net.js"));
const V = JSON.parse(fs.readFileSync(path.join(here, "..", "..", "pqc", "tests", "vectors_v4.json"), "utf8")).handshake;
const N = JSON.parse(fs.readFileSync(path.join(here, "..", "..", "net", "tests", "vectors_v4.json"), "utf8"));
await loadCore();
// net.js is a CommonJS module here, with no shared script scope: hand it the
// core the only way a separate module can. core_binding.mjs covers the browser
// path (the loader's lexical `const HCore`), which never sets this.
globalThis.HCore = HCore;
const { hex, unhex, hmac384, hmacKey384, initiate, respond, finish, confirm, newMlKem, sealData, sealBlob, sealAck, openFrame, openAck, fragments, Session, b64url, aesKey } = HNet._;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  ? got " + JSON.stringify(got))); if (!ok) fails++; };
const throwsWith = async (p, msg) => { try { await p; return false; } catch (e) { return e.message === msg; } };

// ---- key derivation
const dk = unhex(V.secrets_from_dk.dk);
const lib = await HNet.secretsFromDk(dk);
check(lib.room === V.secrets_from_dk.room, "room id from DK", lib.room);
check(hex(await hmac384(lib.psk, new Uint8Array([7]))) === hex(await hmac384(unhex(V.secrets_from_dk.psk), new Uint8Array([7]))), "PSK from DK matches the Rust vector");
check(lib.psk.extractable === false && lib.psk.algorithm.name === "HMAC" && lib.psk.algorithm.hash.name === "SHA-384", "PSK is a non-extractable HMAC-SHA384 key");
check((await HNet.peerIdFor(lib.psk, N.device)) === N.peer_id, "relay peer id", await HNet.peerIdFor(lib.psk, N.device));
// ---- relay QR: `r`'s canonical form, its link spelling and the tag `m`, equal to the Rust vector
{
  let ok = true, bad;
  for (const c of N.relay_qr) {
    const r = HNet.relayQrForm(c.relay);
    if (r !== c.r) { ok = false; bad = { relay: c.relay, want: c.r, got: r }; break; }
    if (r === null) continue;
    const got = { link: HNet.relayQrEncode(r), m: await HNet.relayQrTag(lib.psk, r) };
    if (got.link !== c.r_link || got.m !== c.m) { ok = false; bad = { relay: c.relay, want: { link: c.r_link, m: c.m }, got }; break; }
    if (await HNet.relayQrParams(c.relay, lib.psk) !== c.params) { ok = false; bad = { relay: c.relay, want: c.params, got: await HNet.relayQrParams(c.relay, lib.psk) }; break; }
    if (!(await HNet.relayQrOk(lib.psk, decodeURIComponent(c.r_link), c.m)) || !(await HNet.relayQrOk(lib.psk, c.relay, c.m))) { ok = false; bad = { relay: c.relay, why: "own tag refused" }; break; }
  }
  check(ok, `relay QR: ${N.relay_qr.length} vectors (canonical form, link spelling, tag m) equal the Rust values`, bad);
  const c0 = N.relay_qr[0];
  check(!(await HNet.relayQrOk(lib.psk, c0.r, "AAAAAAAAAAAA")) && !(await HNet.relayQrOk(lib.psk, "relay.other.example", c0.m)) && !(await HNet.relayQrOk(lib.psk, c0.r, "")) && !(await HNet.relayQrOk(lib.psk, c0.r, undefined)), "relay QR: a wrong tag, another relay and no tag are refused");
  const other = await HNet.secretsFromDk(new Uint8Array(32).fill(9));
  check(!(await HNet.relayQrOk(other.psk, c0.r, c0.m)), "relay QR: another library's key refuses the tag");
  let ex = true, exBad;
  for (const c of N.link_extra) {
    const got = await HNet.pairLinkExtra(c.lib_relay, c.build, lib.psk);
    if (got !== c.extra) { ex = false; exBad = { c, got }; break; }
  }
  check(ex, `pairing link: the extra part (${N.link_extra.length} cases, empty on the build relay) equals the Rust values`, exBad);
  check(HNet.relayFromQr("relay.example.com:8443") === "wss://relay.example.com:8443" && HNet.relayFromQr("wss:%2F%2Fx".replace(/%2F/g, "/")) === "wss://x" && HNet.relayFromQr("") === null && HNet.relayFromQr("https://x.example") === null, "relay QR: `r` back to an address");
}
// ---- a re-pair's key proof (docs/PROTOCOL.md §9.4): the text core.wasm builds and its MAC, equal to the Rust vector
{
  const { text, proof, ...f } = N.repair;
  const got = HCore.call("member.repair_input", { ...f, chain: [] });
  check(got === text, "re-pair: the signed text", got);
  check((await HNet.repairProof(lib.psk, got)) === proof && (await HNet.repairProofOk(lib.psk, text, proof)), "re-pair: the proof equals the Rust value");
  const other = await HNet.secretsFromDk(new Uint8Array(32).fill(9));
  check(!(await HNet.repairProofOk(other.psk, text, proof)) && !(await HNet.repairProofOk(lib.psk, text + " ", proof)) && !(await HNet.repairProofOk(lib.psk, text, "")) && !(await HNet.repairProofOk(lib.psk, text, undefined)), "re-pair: another key, another text and no proof are refused");
}
check(HNet.normalizeCode(V.secrets_from_pairing_code.code) === V.secrets_from_pairing_code.code, "pairing code normalization");
const pair = await HNet.secretsFromCode(V.secrets_from_pairing_code.code, V.secrets_from_pairing_code.iter);
check(pair.room === V.secrets_from_pairing_code.room, "pairing room id", pair.room);
check(hex(await hmac384(pair.psk, new Uint8Array([7]))) === hex(await hmac384(unhex(V.secrets_from_pairing_code.psk), new Uint8Array([7]))), "pairing PSK matches the Rust vector");
check(HNet.normalizeCode("oil0-0000-0000") === "011000000000" && HNet.normalizeCode("K7QM-2XPA-9RTU") === null && HNet.normalizeCode("K7QM-2XPA") === null, "code alphabet (Crockford), length");
for (let i = 0; i < 20; i++) { const c = HNet.newCode(); if (HNet.normalizeCode(HNet.formatCode(c).toLowerCase()) !== c) check(false, "new code round trip", c); }

// ---- v4 handshake vectors
const psk = await hmacKey384(unhex(V.psk));
const ctx = { room: unhex(V.room), psk };
const mlI = newMlKem(unhex(V.eph_i_mlkem_seed));
check(hex(mlI.ek) === V.eph_i_mlkem_public, "ML-KEM public from the fixed seed");
const i1 = await initiate(ctx, "alice", "bob", unhex(V.sid_i), mlI);
check(hex(i1.frame) === N.handshake.init, "INIT frame");
check(i1.frame.length === 1634 && i1.frame[1] === 4, "INIT: 1634 bytes, version 4");
const r1 = await respond(ctx, "bob", "alice", i1.frame, unhex(V.sid_r), unhex(V.mlkem_m));
check(r1.frame.length === 1650 && hex(r1.frame.subarray(34, 34 + 1568)) === V.enc, "RESP: 1650 bytes, the vector's ML-KEM ciphertext");
check(hex(r1.frame) === N.handshake.resp, "RESP frame");
const f1 = await finish(ctx, i1.state, r1.frame, true);
check(hex(f1.frame) === N.handshake.fin, "FIN frame");
const kr = await confirm(r1.state, f1.frame, true);
check(hex(f1.keys.sid) === N.handshake.sid && hex(f1.keys.tag) === N.handshake.tag, "session id and tag");
check(hex(f1.keys.txRaw) === N.handshake.key_i2r && hex(f1.keys.rxRaw) === N.handshake.key_r2i && hex(kr.txRaw) === N.handshake.key_r2i, "session keys");
const tag = unhex(N.handshake.tag);
check(hex(await sealData(f1.keys.tx, tag, 0, unhex(N.frames.data_seq0_plain))) === N.frames.data_seq0, "sealed DATA frame");
check(hex(await sealBlob(f1.keys.tx, tag, 1, 7, 65536, unhex(N.frames.blob_seq1_stream7_offset65536_payload))) === N.frames.blob_seq1, "BLOB frame");
check(hex(await sealAck(kr.tx, tag, 0, 2, 0)) === N.frames.ack_from_responder_actr0_upto2, "ACK frame");
const od = await openFrame(kr.rx, tag, unhex(N.frames.data_seq0));
check(od && od.seq === 0 && hex(od.plain) === N.frames.data_seq0_plain, "DATA opens on the receiver");
const ob = await openFrame(kr.rx, tag, unhex(N.frames.blob_seq1));
check(ob && ob.stream === 7 && ob.offset === 65536 && new TextDecoder().decode(ob.payload) === "blob!", "BLOB verifies on the receiver");
const oa = await openAck(f1.keys.rx, tag, unhex(N.frames.ack_from_responder_actr0_upto2));
check(oa && oa.actr === 0 && oa.upto === 2, "ACK opens");

// The product path does not keep raw session keys; only the vector path asks for them.
const iPlain = await initiate(ctx, "alice", "bob", unhex(V.sid_i), newMlKem(unhex(V.eph_i_mlkem_seed)));
const rPlain = await respond(ctx, "bob", "alice", iPlain.frame, unhex(V.sid_r), unhex(V.mlkem_m));
const fPlain = await finish(ctx, iPlain.state, rPlain.frame);
const krPlain = await confirm(rPlain.state, fPlain.frame);
check(!("txRaw" in fPlain.keys) && !("rxRaw" in fPlain.keys) && !("txRaw" in krPlain) && !("rxRaw" in krPlain), "product session keys carry no raw bytes");
check(iPlain.state.ephMl.dk.every((x) => x === 0) && iPlain.state.t1.every((x) => x === 0), "finish wipes the initiator's ML-KEM seed and transcript");
check(rPlain.state.d.i2r.every((x) => x === 0) && rPlain.state.d.r2i.every((x) => x === 0) && rPlain.state.d.confI.every((x) => x === 0) && rPlain.state.t2.every((x) => x === 0), "confirm wipes the responder's derived keys and transcript");

// ---- rejections
const wrongCtx = { room: unhex(V.room), psk: await hmacKey384(new Uint8Array(48).fill(9)) };
check(await throwsWith(respond(wrongCtx, "bob", "alice", i1.frame), "BadMac"), "INIT with the wrong PSK rejected");
const forged = await initiate(wrongCtx, "alice", "bob");
const forgedResp = await respond(wrongCtx, "bob", "alice", forged.frame);
const i2 = await initiate(ctx, "alice", "bob", forged.state.sidI);
check(await throwsWith(finish(ctx, i2.state, forgedResp.frame), "BadMac"), "RESP from a responder with the wrong PSK rejected");
check(await throwsWith(respond(ctx, "alice", "bob", i1.frame), "BadMac"), "reflected INIT rejected (ids are bound)");
const badFin = f1.frame.slice(); badFin[40] ^= 1;
const rBad = await respond(ctx, "bob", "alice", i1.frame, unhex(V.sid_r), unhex(V.mlkem_m));
check(await throwsWith(confirm(rBad.state, badFin), "BadMac"), "tampered FIN rejected");
const r2 = await respond(ctx, "bob", "alice", i1.frame);
check(await throwsWith(confirm(r2.state, f1.frame), "Unexpected"), "replayed INIT cannot be completed with an old FIN");
const badCt = r1.frame.slice(); badCt[34 + 10] ^= 1;
const iBad = await initiate(ctx, "alice", "bob", unhex(V.sid_i), newMlKem(unhex(V.eph_i_mlkem_seed)));
const v2Init = i1.frame.slice(); v2Init[1] = 3;
check(await throwsWith(respond(ctx, "bob", "alice", v2Init), "Version"), "an INIT of another format version is refused");
check(await throwsWith(finish(ctx, iBad.state, badCt), "BadMac"), "tampered RESP ML-KEM ciphertext rejected");

// ---- session: replay, reorder, tamper, window
const keyset = async (txb, rxb, ini) => ({ sid: new Uint8Array(16), tag: new Uint8Array([1, 2, 3, 4]), tx: await aesKey(new Uint8Array(32).fill(txb)), rx: await aesKey(new Uint8Array(32).fill(rxb)), initiator: ini });
const A = new Session(await keyset(1, 2, true)), B = new Session(await keyset(2, 1, false));
const msg = (i) => fragments(0, new Uint8Array([i]))[0];
const f = [];
for (let i = 0; i < 5; i++) f.push(await A.seal(msg(i)));
let r = await B.onFrame(f[2], 1 << 20);
check(r.deliveries.length === 0, "out-of-order frame buffered");
r = await B.onFrame(f[0], 1 << 20);
check(r.deliveries.length === 1, "in-order frame delivered");
r = await B.onFrame(f[1], 1 << 20);
check(r.deliveries.map((d) => d.body[0]).join() === "1,2", "gap filled: 1 then 2", r);
check((await B.onFrame(f[1], 1 << 20)).error === "dup", "retransmitted frame dropped");
check((await B.onFrame(f[0], 1 << 20)).error === "dup", "replayed frame dropped");
const t1 = f[4].slice(); t1[t1.length - 1] ^= 1;
check((await B.onFrame(t1, 1 << 20)).error === "auth", "tampered frame rejected");
const t2 = f[4].slice(); t2[12] ^= 1;
check((await B.onFrame(t2, 1 << 20)).error === "auth", "renumbered frame rejected");
check((await A.onFrame(f[0], 1 << 20)).error === "auth", "reflected frame rejected (direction keys)");
await B.onFrame(f[4], 1 << 20);
r = await B.onFrame(f[3], 1 << 20);
check(r.deliveries.length === 2, "reordered tail delivered");
const ack = await B.makeAck(0);
check((await A.onAck(ack)) !== null && A.unacked.length === 0 && A.inflight === 0, "ack releases the window");
check((await A.onAck(ack)) === null, "replayed ack ignored");
// window: sender never exceeds it
const W = 100000;
const S1 = new Session(await keyset(3, 4, true)), S2 = new Session(await keyset(4, 3, false));
let maxIn = 0, delivered = 0;
const q = [];
for (let i = 0; i < 40; i++) q.push({ stream: 1, offset: i * 10000, data: new Uint8Array(10000) });
while (q.length) {
  if (!S1.fits(41 + q[0].data.length, W)) { await S1.onAck(await S2.makeAck(0)); continue; }
  const fr = await S1.seal(q.shift());
  maxIn = Math.max(maxIn, S1.inflight);
  delivered += (await S2.onFrame(fr, 1 << 20)).deliveries.length;
}
check(maxIn <= W && delivered === 40, "flow control: bytes in flight never exceed the window", { maxIn, delivered });
const big = new Uint8Array(200000).map((_, i) => i & 255);
const parts = fragments(0, big);
let got = null;
const S3 = new Session(await keyset(5, 6, true)), S4 = new Session(await keyset(6, 5, false));
for (const u of parts) { const d = (await S4.onFrame(await S3.seal(u), 1 << 20)).deliveries; if (d.length) got = d[0].body; }
check(parts.length === 4 && got && got.length === big.length && got[199999] === big[199999], "large message fragments and reassembles");

// ---- receive order: a range preview (stream >= 2^31, docs/PROTOCOL.md §12.5) is not queued behind the chunks of the download
//The frames are all here before the engine is done with the first one, as when a
// slow writer holds the engine (IndexedDB) while the sender's window (8 MiB) is full: the range chunks, last in line,
// must reach the engine right after the chunk it holds, and the whole-file chunks stay in order. The engine is held until
// every frame is queued: decryption is async, and on a loaded machine a timed handler had already taken several
// download chunks before the range frames were decrypted.
{
  const RANGE0 = 0x80000000;
  const net = new HNet._.Net({ secrets: lib, device: "t", relay: "ws://unused", direct: false });
  const tx = new Session(await keyset(7, 8, true)), rx = new Session(await keyset(8, 7, false));
  const p = net.peer("sender");
  p.sess = rx; p.ready = true; p.up = true; p.epoch = 1; p.path = "direct";
  const handled = [];
  const slow = (ms) => new Promise((r) => setTimeout(r, ms));
  let busy, free;
  const hold = () => { busy = new Promise((r) => { free = r; }); };
  net.on("blob", (e) => { handled.push({ stream: e.stream, offset: e.offset }); return busy; });
  net.on("message", (e) => { handled.push({ msg: e.msg.t, stream: e.msg.stream }); return busy; });
  const CH = 64 * 1024, MAIN = 40;
  const frames = [];
  for (let i = 0; i < MAIN; i++) frames.push(await tx.seal({ stream: 5, offset: i * CH, data: new Uint8Array(CH) }));
  frames.push(await tx.seal(fragments(0, new TextEncoder().encode(JSON.stringify({ t: "blob_start", id: "x", kind: "original", stream: RANGE0 + 1, offset: 0, total: 99 })))[0]));
  for (let i = 0; i < 3; i++) frames.push(await tx.seal({ stream: RANGE0 + 1, offset: i * CH, data: new Uint8Array(CH) }));
  frames.push(await tx.seal({ stream: 5, offset: MAIN * CH, data: new Uint8Array(CH) }));
  hold();
  for (const f of frames) net.onFrame("sender", f, false);
  await p.rx; // every frame is decrypted and queued
  free();
  const t0 = Date.now();
  while (handled.length < frames.length && Date.now() - t0 < 10000) await slow(10);
  const at = (pred) => handled.findIndex(pred);
  const iStart = at((h) => h.msg === "blob_start"), iRange = at((h) => h.stream === RANGE0 + 1 && h.offset === 0);
  const main = handled.filter((h) => h.stream === 5).map((h) => h.offset);
  check(handled.length === frames.length, "receive order: every frame was handled", handled.length);
  const ahead = handled.slice(1, 5).map((h) => h.msg || h.offset).join();
  check(iStart === 1 && iRange === 2 && ahead === `blob_start,0,${CH},${2 * CH}`, "receive order: a range stream's start and chunks reach the engine ahead of the queued download chunks", { iStart, iRange, ahead });
  check(main.length === MAIN + 1 && main.every((o, i) => o === i * CH), "receive order: the download's chunks stay in order", main.slice(0, 8));
  check(p.dq && p.dq.bytes === 0, "receive order: the queue is empty at the end", p.dq);
  // A goodbye does not overtake what was sent before it (the queued items of a peer that is gone are dropped).
  handled.length = 0;
  net.on("peer_down", () => { handled.push({ down: true }); });
  const last = [await tx.seal({ stream: 5, offset: 0, data: new Uint8Array(CH) }), await tx.seal(fragments(0, new TextEncoder().encode(JSON.stringify({ t: "last_word" })))[0]), await tx.seal(fragments(1, new TextEncoder().encode(JSON.stringify({ c: "bye" })))[0])];
  hold();
  for (const f of last) net.onFrame("sender", f, false);
  await p.rx; // the goodbye is in while the chunk before it is still being written
  free();
  const t1 = Date.now();
  while (!handled.some((h) => h.down) && Date.now() - t1 < 5000) await slow(10);
  check(handled.map((h) => h.msg || (h.down ? "down" : "chunk")).join() === "chunk,last_word,down", "receive order: a goodbye comes after what was sent before it", handled);
}

// ---- pairing join against a fake relay (only the presence notices matter):
// an empty room fails fast with NoOffer; an offerer arriving within the grace
// is waited for; a present peer that never answers keeps the long timeout.
{
  const RealWS = globalThis.WebSocket;
  let script = [];
  class FakeWS {
    constructor() {
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        this.onopen && this.onopen();
        for (const [ms, m] of script) setTimeout(() => this.readyState === 1 && this.onmessage && this.onmessage({ data: JSON.stringify(m) }), ms);
      }, 10);
    }
    send() {}
    close() { if (this.readyState === 3) return; this.readyState = 3; setTimeout(() => this.onclose && this.onclose({ code: 1000, reason: "" }), 0); }
  }
  globalThis.WebSocket = FakeWS;
  const join = async (s, opts) => {
    script = s;
    const t0 = Date.now();
    try { await HNet.pairJoin({ relay: "ws://fake", code: V.secrets_from_pairing_code.code, iter: 1000, ...opts }); return { ok: true, ms: Date.now() - t0 }; }
    catch (e) { return { err: e.message, ms: Date.now() - t0 }; }
  };
  const empty = await join([[0, { t: "welcome", you: "x", peers: [] }]], { absentGrace: 600, timeout: 10000 });
  check(empty.err === "NoOffer" && empty.ms >= 550 && empty.ms < 2500, "pair join: empty room → NoOffer after the grace", empty);
  const late = await join([[0, { t: "welcome", you: "x", peers: [] }], [300, { t: "join", peer: "offerer" }]], { absentGrace: 600, timeout: 2000 });
  check(late.err === "NotFound" && late.ms >= 1900, "pair join: offerer arriving within the grace is waited for (long timeout)", late);
  const left = await join([[0, { t: "welcome", you: "x", peers: ["offerer"] }], [300, { t: "leave", peer: "offerer" }]], { absentGrace: 600, timeout: 10000 });
  check(left.err === "NoOffer" && left.ms < 2500, "pair join: offerer leaving the room → NoOffer", left);
  const silent = await join([[0, { t: "welcome", you: "x", peers: ["someone"] }]], { absentGrace: 600, timeout: 1500 });
  check(silent.err === "NotFound" && silent.ms >= 1400, "pair join: a present peer that does not answer → NotFound at the timeout", silent);
  globalThis.WebSocket = RealWS;
}

console.log(fails ? `${fails} FAILED` : "all net.js unit tests passed");
process.exit(fails ? 1 : 0);
