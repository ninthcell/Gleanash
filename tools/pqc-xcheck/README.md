# pqc-xcheck: independent recomputation of the format v4 vectors

`pqc/tests/vectors_v4.json` is written by the product code (Rust, RustCrypto). This tool
recomputes its `handshake` and `wrap` sections from their fixed inputs with an implementation
that shares no code with it, following the specification text (`docs/PROTOCOL.md` §2–§3,
RFC 9180, draft-ietf-hpke-pq), and compares byte for byte.

| File | Implementation | Checks |
|---|---|---|
| `main.go` | Go 1.27.4 standard library only: `crypto/hpke` (`MLKEM1024`, `HKDFSHA384`, `AES256GCM`), `crypto/mlkem` (+ `mlkemtest.Encapsulate1024` for the fixed `m`), `crypto/hkdf`, `crypto/hmac`, `crypto/pbkdf2`, `crypto/sha512`, `crypto/aes` + GCM | every handshake value (`ek`, `t1`, `t2`, the HPKE psk, `enc`, the shared secret on both sides, the HPKE `info`, four exported keys, `sid`/`tag`, three MACs, three frames), room/PSK from DK and from a pairing code; the wrap (`rk`, `enc`, shared secret, `crypto/hpke` opens it and refuses another aad, the whole wrap rebuilt byte for byte) |

Go's `crypto/hpke` has base mode only. The handshake's psk-mode key schedule is therefore written
out in `main.go` from RFC 9180 §5.1 with `crypto/hkdf`, and that code is first checked in base mode
against `crypto/hpke`'s `Export`. Signatures are pure ML-DSA-87 (FIPS 204) with no Gleanash
construction around them; the NIST ACVP vectors in `pqc`'s own tests cover them.

Run on renderpc (the first run downloads Go, pinned by SHA-256, into `target/pqc-xcheck`; later
runs take about 3 s once the Go build cache is warm):

```
tools\rx.ps1 'tools/pqc-xcheck/run.ps1'
```

It exits 1 on any mismatch. `tools/sweep full` runs it as `verify:pqc-xcheck` (not in `fast`) with
`-Cache E:/gleanash/tools/pqc-xcheck -Offline`: it never downloads there, and the suite is skipped
where that Go is missing (`GLEANASH_PQC_XCHECK` overrides the path), like `verify:proverif`. Install or
refresh that copy by running `run.ps1 -Cache E:/gleanash/tools/pqc-xcheck` once without `-Offline`.
The Go version is pinned in `run.ps1` and in the suite's `needs` path in `tools/sweep.mjs`; change both together.
