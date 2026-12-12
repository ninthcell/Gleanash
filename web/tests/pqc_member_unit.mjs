// Format v4 membership in the browser's own code under Node: Web Crypto (SHA-384, PBKDF2/HKDF, AES-GCM for storage)
// plus core.wasm (ML-DSA-87, HPKE with ML-KEM-1024, the membership core), as web/js/0-crypto.js and 1e-member.js use them.
// Checked against the vectors the desktop writes (ident/tests/vectors.json, pqc/tests/vectors_v4.json):
// signatures both ways, recipient wraps byte for byte, card-hash documents, DocSet packing, the tree.
//   node web/tests/pqc_member_unit.mjs
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { loadCore, HCore, HCrypto, checker } from "./core_harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const IV = JSON.parse(fs.readFileSync(path.join(here, "..", "..", "ident", "tests", "vectors.json"), "utf8"));
const PV = JSON.parse(fs.readFileSync(path.join(here, "..", "..", "pqc", "tests", "vectors_v4.json"), "utf8"));
const { check, done } = checker();
await loadCore();
globalThis.HCore = HCore;
const C = HCore.call;
const G0 = { n: 0 };
const { hex, hexBytes } = HCrypto._pq;
const err = (op, a) => { try { C(op, a); return "no error"; } catch (e) { return e instanceof HCore.Error ? e.code : "JS " + e.message; } };

// ---- identities of the ident vectors, imported from their private bytes
const A = await HCrypto.importIdentity(IV.a.sk);
const B = await HCrypto.importIdentity(IV.b.sk);
check(A.signPub === IV.a.sign && A.rkPub === IV.a.rk, "identity A: the same public keys as the desktop");
check(B.signPub === IV.b.sign && B.rkPub === IV.b.rk, "identity B: the same public keys as the desktop");
check(A.k.extractable === false && !("sk" in A) && !("sign" in A) && !("ecdh" in A), "the seed key is non-extractable; no seed in the clear, no other private key");
check(C("member.id", { sign: A.signPub }) === IV.a.member && IV.a.member.length === 64, "256-bit member id from the core");
const lib = C("member.bound_lib", { sign: A.signPub });
check(lib === IV.lib && lib.length === 53 && lib[0] === "s" && C("member.is_current_lib", { lib }), "s… library id bound to the ML-DSA-87 root");
for (const old of ["rabcdefghijkmnpqrstuvwxyz2", "qvva85znq4utxcawrdz5new7tm", "p" + lib.slice(1), "legacylib0001"]) check(!C("member.is_current_lib", { lib: old }), `earlier format refused: ${old}`);
check(err("member.id", { sign: A.rkPub }) === "BadArgs", "a recipient key is not a signing key");
check(C("member.recipient_ok", { rk: A.rkPub }) && !C("member.recipient_ok", { rk: A.signPub }), "recipient key check");

// The desktop's certificate signature verifies; one made here verifies with the desktop's code.
check(await HCrypto.verifyText(IV.a.sign, IV.cert_b.input, IV.cert_b.sig), "the desktop's certificate signature verifies here");
const mine = await HCrypto.signText(A, IV.cert_b.input);
check(C("pqc.verify", { sign: A.signPub, msg: IV.cert_b.input, sig: mine }).ok, "a signature made here verifies with the desktop's code");
check(await HCrypto.verifyText(A.signPub, IV.cert_b.input, mine), "and here");
const fixed = await HCrypto.signText(A, "x", new Uint8Array(32).fill(1)), fixed2 = await HCrypto.signText(A, "x", new Uint8Array(32).fill(2));
check(fixed.slice(0, 100) !== fixed2.slice(0, 100), "rnd reaches the signature (hedged)");
const badSig = HCrypto.b64d(mine); badSig[10] ^= 1;
check(!(await HCrypto.verifyText(A.signPub, IV.cert_b.input, HCrypto.b64e(badSig))), "a broken signature is refused");
check(!(await HCrypto.verifyText(A.signPub, IV.cert_b.input + " ", mine)), "not over another text");

// ---- the rekey of the vectors: B opens its wrap; the same wrap byte for byte from the same randomness
const doc = IV.rekey.doc;
const aadB = C("rekey.wrap_aad", { doc, member: IV.b.member });
check(aadB === IV.rekey.wrap_aad_b, "wrap AAD from the core");
const dk = await HCrypto.unwrapFrom(B, doc.wraps[IV.b.member], aadB);
check(dk && HCrypto.b64e(dk) === IV.dk, "B opens the desktop's wrap (HPKE in wasm)");
check((await HCrypto.unwrapFrom(A, doc.wraps[IV.b.member], aadB)) === null, "A cannot open B's wrap");
check((await HCrypto.unwrapFrom(B, doc.wraps[IV.b.member], aadB + " ")) === null, "not under another AAD");
const rand = IV.rekey.wrap_rand[IV.b.member];
const again = await HCrypto.wrapTo(IV.b.rk, aadB, dk, { m: hexBytes(rand.m) });
check(again === doc.wraps[IV.b.member], "the same wrap, byte for byte, from the same m");
const fresh = await HCrypto.wrapTo(IV.b.rk, aadB, dk);
check(fresh !== again && HCrypto.b64e(await HCrypto.unwrapFrom(B, fresh, aadB)) === IV.dk, "a fresh wrap differs and opens");
// The pqc wrap vector: an identity with those keys opens it, and the same randomness gives the same bytes.
const w = PV.wrap;
const sk = hex(new Uint8Array([...new Uint8Array(32).fill(0x11), ...hexBytes(w.mlkem_seed)]));
const W = await HCrypto.importIdentity(sk);
check(hex(HCrypto.b64d(W.rkPub)) === w.rk, "recipient key of the pqc wrap vector");
check(hex(await HCrypto.unwrapFrom(W, HCrypto.b64e(hexBytes(w.wrap)), w.aad)) === w.plaintext, "the pqc wrap vector opens");
check(hex(HCrypto.b64d(await HCrypto.wrapTo(W.rkPub, w.aad, hexBytes(w.plaintext), { m: hexBytes(w.mlkem_m) }))) === w.wrap, "and is reproduced byte for byte");

// ---- signed text by card hash, DocSet packing, and the tree
const si = C("rekey.signing_input", { doc });
check(si.input === IV.rekey.signing_input && si.id === IV.rekey.id && si.id.length === 64, "signing input and 256-bit id from the core");
check(!si.input.includes(IV.a.sign), "the signed text names cards by hash, not keys");
const bCard = doc.members.find((c) => c[c.length - 1].sign === IV.b.sign).slice(-1)[0];
check(C("member.card_hash", { card: bCard }) === IV.cert_b.card_hash, "card hash from the core");
const set = C("docs.pack", { rekeys: [doc], admits: [] });
const canon = (v) => (Array.isArray(v) ? v.map(canon) : v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, canon(v[k])])) : v);
check(JSON.stringify(canon(set)) === JSON.stringify(canon(IV.docset)), "DocSet packed here = the desktop's");
const distinct = new Set(doc.members.flat().map((c) => C("member.card_hash", { card: c })));
check(set.cards.length === distinct.size && set.cards.length < doc.members.flat().length, "every card once (the root is in every chain)");
const back = C("docs.unpack", { set });
check(JSON.stringify(back.rekeys[0]) === JSON.stringify(doc) && back.held.rekeys.length === 0, "unpacks to the same document");
const partial = { ...set, cards: set.cards.slice(1) };
const held = C("docs.unpack", { set: partial });
check(held.rekeys.length === 0 && held.held.rekeys.length === 1 && held.held.missing.length === 1, "a document whose card is missing is held, naming it");
check(C("docs.unpack", { set: partial, cards: [set.cards[0]] }).rekeys.length === 1, "and resolves with the card the page already has");
const checks = C("rekey.checks", { set });
const ok = await HCrypto.verifyChecks(checks);
check(ok.length === checks.length, "every check verifies (packed form)");
const tree = C("rekey.tree", { lib, set, ok });
check(Object.keys(tree.rejected || {}).length === 0 && tree.nodes.length === 2, "the core tree accepts the rekey", tree.rejected);
const tampered = structuredClone(doc); tampered.at += 1;
const tk = C("rekey.checks", { docs: [tampered], admits: [] });
check(Object.values(C("rekey.tree", { lib, docs: [tampered], admits: [], ok: await HCrypto.verifyChecks(tk) }).rejected || {})[0] === "signature", "a modified rekey is refused");
const swapped = structuredClone(doc);
[swapped.wraps[IV.a.member], swapped.wraps[IV.b.member]] = [doc.wraps[IV.b.member], doc.wraps[IV.a.member]];
const sk2 = C("rekey.checks", { docs: [swapped], admits: [] });
check(Object.values(C("rekey.tree", { lib, docs: [swapped], admits: [], ok: await HCrypto.verifyChecks(sk2) }).rejected || {})[0] === "signature", "wraps swapped after signing: refused");

// ---- an admission made here opens on the other side and passes the tree
const e1 = si.epoch;
const cBin = C("member.cert_input", { lib, sign: B.signPub, rk: B.rkPub, by: IV.a.member, epoch: e1, at: 4 });
const cardB = { sign: B.signPub, rk: B.rkPub, cert: { by: IV.a.member, epoch: e1, at: 4, sig: await HCrypto.signText(A, cBin) } };
const a = { lib, epoch: e1, member: [doc.members[0][0], cardB], wrap: "" };
const aad = C("admit.signing_input", { admit: a }).aad;
const ring = new Uint8Array(64).fill(3);
a.wrap = await HCrypto.wrapTo(B.rkPub, aad, ring);
a.sig = await HCrypto.signText(A, C("admit.signing_input", { admit: a }).input);
check(hex(await HCrypto.unwrapFrom(B, a.wrap, aad)) === hex(ring), "B opens its admission ring");
const acks = C("rekey.checks", { docs: [doc], admits: [a] });
const t2 = C("rekey.tree", { lib, docs: [doc], admits: [a], ok: await HCrypto.verifyChecks(acks) });
check((t2.admits[e1.id] || []).includes(IV.b.member), "the admission is accepted by the core tree", t2.admits);

done();
