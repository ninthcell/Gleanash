// pqc-xcheck recomputes the Gleanash format v4 vectors in
// pqc/tests/vectors_v4.json with the Go standard library only (crypto/hpke,
// crypto/mlkem, crypto/hkdf, crypto/hmac, crypto/pbkdf2, crypto/sha512), from
// the specification text (docs/PROTOCOL.md §2-§3, RFC 9180,
// draft-ietf-hpke-pq), not from the Rust code. It compares byte for byte and
// exits 1 on any mismatch.
//
// Go's crypto/hpke has base mode only, so the handshake's psk-mode key
// schedule is written out here from RFC 9180 §5.1 with crypto/hkdf; the same
// code in base mode is checked against crypto/hpke's Export first, so both
// rest on Go's own HPKE. The wrap (base mode, AES-256-GCM) is opened with
// crypto/hpke directly. Signatures are pure ML-DSA-87 (FIPS 204) and are
// covered by the NIST ACVP vectors in pqc's own tests; no vector here.
package main

import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/hkdf"
	"crypto/hmac"
	"crypto/hpke"
	"crypto/mlkem"
	"crypto/mlkem/mlkemtest"
	"crypto/pbkdf2"
	"crypto/sha512"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"runtime"
)

var failures, checks int

func check(name string, got []byte, wantHex string) {
	checks++
	want, err := hex.DecodeString(wantHex)
	if err != nil {
		fmt.Printf("FAIL %-40s bad hex in vector\n", name)
		failures++
		return
	}
	if bytes.Equal(got, want) {
		fmt.Printf("ok   %-40s %d bytes\n", name, len(got))
		return
	}
	failures++
	fmt.Printf("FAIL %-40s\n     got  %x\n     want %x\n", name, got, want)
}

func checkTrue(name string, ok bool) {
	checks++
	if ok {
		fmt.Printf("ok   %s\n", name)
	} else {
		failures++
		fmt.Printf("FAIL %s\n", name)
	}
}

func must[T any](v T, err error) T {
	if err != nil {
		panic(err)
	}
	return v
}

func must2[A, B any](a A, b B, err error) (A, B) {
	if err != nil {
		panic(err)
	}
	return a, b
}

func unhex(s string) []byte { return must(hex.DecodeString(s)) }

func cat(parts ...[]byte) []byte {
	var b []byte
	for _, p := range parts {
		b = append(b, p...)
	}
	return b
}

func sha384(parts ...[]byte) []byte {
	h := sha512.New384()
	for _, p := range parts {
		h.Write(p)
	}
	return h.Sum(nil)
}

func mac384(key []byte, parts ...[]byte) []byte {
	m := hmac.New(sha512.New384, key)
	for _, p := range parts {
		m.Write(p)
	}
	return m.Sum(nil)
}

// lp(s) = u8 len || bytes (PROTOCOL §3).
func lp(s string) []byte { return append([]byte{byte(len(s))}, s...) }

type obj = map[string]any

func s(o obj, path ...string) string {
	var cur any = o
	for _, p := range path {
		cur = cur.(obj)[p]
	}
	return cur.(string)
}

// ---- RFC 9180 key schedule, HKDF-SHA384, KEM 0x0042 (ML-KEM-1024).

func suiteID(aead uint16) []byte {
	b := []byte("HPKE")
	b = binary.BigEndian.AppendUint16(b, 0x0042)
	b = binary.BigEndian.AppendUint16(b, 0x0002)
	return binary.BigEndian.AppendUint16(b, aead)
}

func labeledExtract(aead uint16, salt []byte, label string, ikm []byte) []byte {
	return must(hkdf.Extract(sha512.New384, cat([]byte("HPKE-v1"), suiteID(aead), []byte(label), ikm), salt))
}

func labeledExpand(aead uint16, prk []byte, label string, info []byte, n int) []byte {
	li := binary.BigEndian.AppendUint16(nil, uint16(n))
	li = append(cat(li, []byte("HPKE-v1"), suiteID(aead), []byte(label)), info...)
	return must(hkdf.Expand(sha512.New384, prk, string(li), n))
}

// exporterSecret is KeySchedule's exporter_secret (RFC 9180 §5.1).
func exporterSecret(aead uint16, mode byte, ss, info, psk, pskID []byte) []byte {
	ksc := cat([]byte{mode}, labeledExtract(aead, nil, "psk_id_hash", pskID), labeledExtract(aead, nil, "info_hash", info))
	secret := labeledExtract(aead, ss, "secret", psk)
	return labeledExpand(aead, secret, "exp", ksc, 48)
}

func export(aead uint16, exp []byte, ctx []byte, n int) []byte {
	return labeledExpand(aead, exp, "sec", ctx, n)
}

// The key schedule above, in base mode with AES-256-GCM, against crypto/hpke.
func scheduleMatchesGo(seed []byte, m []byte) {
	priv := must(hpke.MLKEM1024().NewPrivateKey(seed))
	dk := must(mlkem.NewDecapsulationKey1024(seed))
	ss, enc := must2(mlkemtest.Encapsulate1024(dk.EncapsulationKey(), m))
	r := must(hpke.NewRecipient(enc, priv, hpke.HKDFSHA384(), hpke.AES256GCM(), []byte("info")))
	goExp := must(r.Export("ctx", 48))
	ours := export(0x0002, exporterSecret(0x0002, 0, ss, []byte("info"), nil, nil), []byte("ctx"), 48)
	checkTrue("RFC 9180 key schedule here = crypto/hpke (base mode Export)", bytes.Equal(goExp, ours))
}

func handshake(v obj) {
	fmt.Println("== handshake (PROTOCOL §3)")
	room, psk := unhex(s(v, "room")), unhex(s(v, "psk"))
	idI, idR := s(v, "initiator_id"), s(v, "responder_id")
	sidI, sidR := unhex(s(v, "sid_i")), unhex(s(v, "sid_r"))

	dkI := must(mlkem.NewDecapsulationKey1024(unhex(s(v, "eph_i_mlkem_seed")))) // seed d || z
	ekI := dkI.EncapsulationKey().Bytes()
	check("eph_i_mlkem_public", ekI, s(v, "eph_i_mlkem_public"))

	t1 := sha384([]byte("gleanash hs1 v4"), room, lp(idI), lp(idR), sidI, ekI)
	check("t1", t1, s(v, "t1"))
	mac1 := mac384(psk, []byte("gleanash hs init v4"), t1)
	check("mac_init", mac1, s(v, "mac_init"))
	check("frames.init", cat([]byte{1, 4}, sidI, ekI, mac1), s(v, "frames", "init"))
	pskHS := mac384(psk, []byte("gleanash v4 session psk"), t1)
	check("session_psk", pskHS, s(v, "session_psk"))

	// Responder: Encap with the vector's m; initiator: Decap. They agree.
	ek := must(mlkem.NewEncapsulationKey1024(ekI))
	ssR, enc := must2(mlkemtest.Encapsulate1024(ek, unhex(s(v, "mlkem_m"))))
	check("enc", enc, s(v, "enc"))
	ss := must(dkI.Decapsulate(enc))
	checkTrue("ss_mlkem equal on both sides", bytes.Equal(ss, ssR))
	check("ss_mlkem", ss, s(v, "ss_mlkem"))

	t2 := sha384([]byte("gleanash hs2 v4"), t1, sidR, enc)
	check("t2", t2, s(v, "t2"))
	info := cat([]byte("gleanash hs v4"), t1, sidR)
	check("hpke_info", info, s(v, "hpke_info"))
	checkTrue("hpke_psk_id", s(v, "hpke_psk_id") == "gleanash v4 psk")
	exp := exporterSecret(0xFFFF, 1, ss, info, pskHS, []byte("gleanash v4 psk"))
	x := func(label string, n int) []byte { return export(0xFFFF, exp, cat([]byte(label), t2), n) }
	i2r, r2i := x("gleanash v4 i2r", 32), x("gleanash v4 r2i", 32)
	ci, cr := x("gleanash v4 conf i", 48), x("gleanash v4 conf r", 48)
	check("keys.i2r", i2r, s(v, "keys", "i2r"))
	check("keys.r2i", r2i, s(v, "keys", "r2i"))
	check("keys.conf_i", ci, s(v, "keys", "conf_i"))
	check("keys.conf_r", cr, s(v, "keys", "conf_r"))
	check("keys.sid", t2[:16], s(v, "keys", "sid"))
	check("keys.tag", t2[:4], s(v, "keys", "tag"))
	mac2 := mac384(cr, []byte("gleanash hs resp v4"), t2)
	mac3 := mac384(ci, []byte("gleanash hs fin v4"), t2)
	check("mac_resp", mac2, s(v, "mac_resp"))
	check("mac_fin", mac3, s(v, "mac_fin"))
	check("frames.resp", cat([]byte{2, 4}, sidI, sidR, enc, mac2), s(v, "frames", "resp"))
	check("frames.fin", cat([]byte{3}, sidI, sidR, mac3), s(v, "frames", "fin"))

	// Room and PSK (PROTOCOL §2.1, §2.4).
	fd := v["secrets_from_dk"].(obj)
	dk := unhex(s(fd, "dk"))
	room48 := must(hkdf.Key(sha512.New384, dk, []byte("gleanash v4 room salt"), "gleanash v4 room", 48))
	check("secrets_from_dk.room", room48[:16], s(fd, "room"))
	check("secrets_from_dk.psk", must(hkdf.Key(sha512.New384, dk, []byte("gleanash v4 peer salt"), "gleanash v4 peer", 48)), s(fd, "psk"))
	fc := v["secrets_from_pairing_code"].(obj)
	iter := int(fc["iter"].(float64))
	k := must(pbkdf2.Key(sha512.New384, s(fc, "code"), []byte("gleanash pair v4"), iter, 48))
	proom := must(hkdf.Key(sha512.New384, k, nil, "gleanash v4 pair room", 48))
	check("secrets_from_pairing_code.room", proom[:16], s(fc, "room"))
	check("secrets_from_pairing_code.psk", must(hkdf.Key(sha512.New384, k, nil, "gleanash v4 pair psk", 48)), s(fc, "psk"))
}

func wrap(v obj) {
	fmt.Println("== wrap (HPKE base, ML-KEM-1024, HKDF-SHA384, AES-256-GCM)")
	seed := unhex(s(v, "mlkem_seed"))
	dk := must(mlkem.NewDecapsulationKey1024(seed))
	check("rk", dk.EncapsulationKey().Bytes(), s(v, "rk"))
	ss, enc := must2(mlkemtest.Encapsulate1024(dk.EncapsulationKey(), unhex(s(v, "mlkem_m"))))
	check("enc", enc, s(v, "enc"))
	check("ss_mlkem", ss, s(v, "ss_mlkem"))
	w := unhex(s(v, "wrap"))
	checkTrue("wrap starts with enc", bytes.Equal(w[:len(enc)], enc))

	info, aad, pt := []byte(s(v, "info")), []byte(s(v, "aad")), unhex(s(v, "plaintext"))
	checkTrue("info = \"gleanash wrap v4\"", string(info) == "gleanash wrap v4")
	priv := must(hpke.MLKEM1024().NewPrivateKey(seed))
	r := must(hpke.NewRecipient(w[:len(enc)], priv, hpke.HKDFSHA384(), hpke.AES256GCM(), info))
	got, err := r.Open(aad, w[len(enc):])
	checkTrue("crypto/hpke opens the wrap to the plaintext", err == nil && bytes.Equal(got, pt))
	r2 := must(hpke.NewRecipient(w[:len(enc)], priv, hpke.HKDFSHA384(), hpke.AES256GCM(), info))
	_, err = r2.Open([]byte("other aad"), w[len(enc):])
	checkTrue("crypto/hpke refuses it with another aad", err != nil)
	// Go's Seal draws its own m, so the seal is rebuilt from the key schedule
	// (key, base_nonce) with the vector's enc: it must give the same bytes.
	ksc := cat([]byte{0}, labeledExtract(2, nil, "psk_id_hash", nil), labeledExtract(2, nil, "info_hash", info))
	secret := labeledExtract(2, ss, "secret", nil)
	gcm := must(cipher.NewGCM(must(aes.NewCipher(labeledExpand(2, secret, "key", ksc, 32)))))
	check("wrap", cat(enc, gcm.Seal(nil, labeledExpand(2, secret, "base_nonce", ksc, 12), pt, aad)), s(v, "wrap"))
	scheduleMatchesGo(seed, unhex(s(v, "mlkem_m")))
}

func main() {
	path := "pqc/tests/vectors_v4.json"
	if len(os.Args) > 1 {
		path = os.Args[1]
	}
	var all obj
	if err := json.Unmarshal(must(os.ReadFile(path)), &all); err != nil {
		panic(err)
	}
	fmt.Printf("pqc-xcheck: %s, %s\n", runtime.Version(), path)
	handshake(all["handshake"].(obj))
	wrap(all["wrap"].(obj))
	fmt.Printf("%d checks, %d failures\n", checks, failures)
	if failures > 0 {
		os.Exit(1)
	}
}
