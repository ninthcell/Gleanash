# PQC 형식 v4: 표준 근거, 리비전, 남은 검토

`docs/PQC_DESIGN.md`(설계와 이유)를 코드로 옮긴 결과의 **근거**를 적는다. 어디에 무엇이 있는지는 `docs/PQC_IMPLEMENTATION.md`, 와이어의 바이트는 `docs/PROTOCOL.md` §2–§3, §9.4, §12.7.

## 1. 구현 범위

| 위치 | 내용 | 확인 |
|---|---|---|
| `pqc/src/hpke.rs` | RFC 9180 키 일정(base, psk), Export, 단발 SealBase/OpenBase. KEM `0x0042` ML-KEM-1024, KDF `0x0002`, AEAD `0x0002`·`0xFFFF` | `hpke` 크레이트 0.15.2와 바이트 대조(base 봉인·열기, psk export-only), NIST ACVP ML-KEM-1024, Go `crypto/hpke`(`tools/pqc-xcheck`) |
| `pqc/src/sign.rs` | 순수 ML-DSA-87, 난수 `rnd`, context | NIST ACVP ML-DSA-87(키 생성·서명·검증) |
| `pqc/src/wrap.rs` | 수신자 래핑 = HPKE base 모드 | 자체 벡터, Go 대조, 웹과 바이트 일치 |
| `pqc/src/handshake.rs` | 핸드셰이크 v4(HPKE psk 키 일정 + Export, 라벨 v4·버전 4) | 자체 벡터, Go 대조, 웹과 일치, ProVerif P1–P5 |
| `core/src/member/mod.rs`, `ident/`, `src/`, `web/js/*` | 카드(`sign`, `rk`), 256비트 ID, `s…` 라이브러리 ID, 이전 형식 거부 | `ident` 벡터(웹과 공유), 멤버십 시뮬레이션, 정제 시험 |
| 저장 경로 | PBKDF2-HMAC-SHA384·HKDF-SHA384, 파일 형식 02 | `src/crypto.rs` 벡터, `fileseal` 벡터 |

## 2. 표준과 리비전

| 문서 | 리비전 | 쓴 부분 | 링크 |
|---|---|---|---|
| FIPS 203 | 2024-08 | ML-KEM-1024(시드 `d ‖ z`에서 키, 결정적 캡슐화 `m`, 암묵적 거부) | <https://csrc.nist.gov/pubs/fips/203/final> |
| FIPS 204 | 2024-08 | ML-DSA-87, 순수 ML-DSA(Algorithm 2, `M' = 0 ‖ len(ctx) ‖ ctx ‖ M`), 난수 `rnd`를 섞는 변형. Gleanash는 빈 context를 쓴다 | <https://csrc.nist.gov/pubs/fips/204/final> |
| RFC 9180 | 2022-02 | HPKE: §4 LabeledExtract/Expand, §5.1 KeySchedule(mode_base 0x00, mode_psk 0x01), §5.2 Seal(순번 0), §5.3 Export, §7.3 export-only AEAD `0xFFFF` | <https://www.rfc-editor.org/rfc/rfc9180.html> |
| draft-ietf-hpke-pq | -04(2026-03, datatracker 기준)·-05 | ML-KEM-1024 KEM `0x0042`: `Encap` = ML-KEM.Encaps, `enc` = 암호문, 공유 비밀 = ML-KEM 공유 비밀, 개인키 = 64바이트 시드. `DeriveKeyPair`(SHAKE256)는 쓰지 않는다. **아직 초안**이다(5절 1) | <https://datatracker.ietf.org/doc/draft-ietf-hpke-pq/> |
| FIPS 180-4 | 2015 | SHA-384 | <https://csrc.nist.gov/pubs/fips/180-4/upd1/final> |
| RFC 5869 | 2010 | HKDF(HPKE의 KDF `0x0002`와 저장 경로) | <https://www.rfc-editor.org/rfc/rfc5869.html> |
| NIST ACVP 서버 벡터 | `usnistgov/ACVP-Server` master, 2026-12-04에 받음 | ML-KEM-1024 키 생성·캡슐화·캡슐 해제, ML-DSA-87 키 생성·서명(순수, 난수)·검증 일부(`pqc/tests/data/nist_acvp.json`) | <https://github.com/usnistgov/ACVP-Server> |
| CNSA 2.0 FAQ | v2.1(2024-12로 알려짐) | 알고리즘 목록. v4는 하이브리드가 없어 "하이브리드에 대한 태도"는 더 기대지 않는다 | **원문을 읽지 못했다**(2026-12-04, HTTP 403). 5절 3 |

**draft-ietf-hpke-pq를 쓰는 이유.** 같은 초안의 하이브리드 KEM `MLKEM1024-P384`는 쓰지 않는다(SHAKE256 키 파생, SHA3-256 결합기, 영구 문서에 초안 바이트가 남는다). 순수 ML-KEM-1024 KEM은 결합기가 없어, 초안이 정하는 바이트는 suite_id의 `0x0042`와 "공유 비밀 = ML-KEM 공유 비밀"뿐이다. 나머지는 RFC 9180 그대로다. 초안의 번호가 바뀌어도 이미 만든 문서는 형식 v4의 정의로 계속 열린다.

### 크레이트 (Cargo.lock)

| 크레이트 | 버전 | 용도 | 비고 |
|---|---|---|---|
| `libcrux-ml-kem` | =0.0.13 | ML-KEM-1024 | Cryspen. hax·F*로 기능 정확성과 패닉 없음을 증명(부채널 저항은 증명 범위 밖). 1.0 전이라 정확한 버전으로 고정 |
| `libcrux-ml-dsa` | =0.0.13 | ML-DSA-87 | 같음. RustCrypto `ml-kem` 0.3·`ml-dsa` 0.1과 같은 바이트를 낸다(20개 시드로 대조) |
| `sha2` | 0.11.2 / 0.10 | SHA-384 | |
| `hmac`, `hkdf`, `pbkdf2` | 0.13 / 0.12 | HMAC·HKDF·PBKDF2 (SHA-384) | |
| `aes-gcm` | 0.10.3 | AES-256-GCM | 기본 기능 끔(wasm에 getrandom이 들어가지 않게) |
| `zeroize` | 1.9 | 비밀 지우기 | |
| `hpke` | 0.15.2 | **시험에서만**(dev-dependency): `hpke.rs`를 바이트 단위로 대조 | 제품 코드에 들어가지 않는다 |

P-384(`p384`)는 쓰지 않는다.

## 3. Gleanash가 정한 값 (표준이 아님)

고정된 값이다. 바꾸면 새 형식 번호가 된다.

- 라벨: 핸드셰이크와 방/PSK의 `gleanash … v4`(HPKE `info` 앞머리 `gleanash hs v4`, `psk_id` `gleanash v4 psk`, Export 라벨 `gleanash v4 i2r`·`r2i`·`conf i`·`conf r` 뒤에 `th2`), 래핑의 `info` `gleanash wrap v4`, 카드의 `gleanash card v4\n`, ID의 `gleanash member id v4` / `gleanash library id v4`, 서명 입력의 `gleanash <tag> v4\n`, 업데이트 서명의 `gleanash-update-v1\0`, 파일 키의 `gleanash:seg2:`.
- 핸드셰이크의 HPKE psk는 `HMAC-SHA384(PSK, "gleanash v4 session psk" ‖ th1)`이다. HPKE는 `Encap` 전에 psk를 받으므로 `th2`가 아니라 `th1`에 묶고, `th2`는 Export의 context로 묶는다.
- 래핑은 문서 AAD를 AEAD의 aad로 넣고 `info`는 고정 라벨로 둔다.
- 서명의 context는 비운다. 문서 종류는 서명 입력의 라벨이 나눈다.
- 라이브러리 ID `s` + base32 52자(256비트), 멤버 ID와 문서 ID는 SHA-384의 앞 256비트를 hex로.
- 카드의 JSON 필드 순서(`sign`, `rk`, `cert{by, epoch, at, sig}`).

## 4. 벡터

| 파일 | 무엇 | 다시 쓰기 |
|---|---|---|
| `pqc/tests/vectors_v4.json` | `handshake`(모든 입력·중간값·HPKE info·프레임·키), `wrap`(고정 난수의 래핑과 중간값) | `GLEANASH_WRITE_PQC_VECTORS=1 cargo test -p gleanash-pqc -- --test-threads=1` |
| `pqc/tests/data/nist_acvp.json` | NIST ACVP 일부(위 표) | 받은 파일에서 추출 |
| `net/tests/vectors_v4.json` | 핸드셰이크 키로 만든 DATA/BLOB/ACK, 릴레이 peer id, QR 태그, 재페어링 증명 | `GLEANASH_WRITE_NET_VECTORS=1 cargo test -p gleanash-net --test vectors` |
| `ident/tests/vectors.json` | 신원, 인증서, Rekey(서명 입력·ID·래핑과 그 난수), `DocSet` | `GLEANASH_WRITE_VECTORS=1 cargo test -p gleanash-ident --test vectors` |
| `fileseal/tests/vectors.json` | 파일 형식 02 | `GLEANASH_WRITE_VECTORS=1 cargo test -p gleanash-fileseal --test vectors` |

웹(`net_unit`, `pqc_member_unit`, `parity`)이 같은 파일을 `core.wasm`과 Web Crypto(HMAC·HKDF·PBKDF2·AES-GCM)로 재현한다. 이 벡터들은 제품 코드가 쓴 것이라 회귀 고정용이다.

**독립 재계산.** `tools/pqc-xcheck/`가 `pqc/tests/vectors_v4.json`의 `handshake`·`wrap`을 Go 1.27.4 표준 라이브러리로 다시 계산해 바이트 단위로 대조한다. Rust 코드를 옮기지 않고 `PROTOCOL.md` §2–§3과 RFC 9180에서 썼다. Go의 `crypto/hpke`는 base 모드만 있어서, psk 모드 키 일정은 `crypto/hkdf`로 RFC 9180 §5.1을 그대로 적고, 그 코드를 먼저 base 모드에서 `crypto/hpke`의 `Export`와 맞춘다. 래핑은 `crypto/hpke`가 직접 연다. **결과: 34항목 모두 일치**(약 3초). 서명은 Gleanash의 구성이 없는 순수 ML-DSA-87이라 NIST ACVP 벡터로 갈음한다. `net/`·`ident/` 벡터는 이 대조에 넣지 않았다.

## 5. 남은 검토

1. **draft-ietf-hpke-pq의 상태.** RFC가 되거나 KEM ID가 바뀌는지 본다. 바뀌어도 형식 v4는 지금 바이트로 고정한다(2절).
2. **외부 검토** 한 번. 대상은 좁다: 핸드셰이크에서 HPKE psk 모드를 export-only로 부르는 방식, 래핑의 `info`/`aad` 배치.
3. **CNSA 2.0 원문 대조.** 알고리즘 목록만 확인하면 된다(하이브리드가 없어 결합 순서는 쟁점이 아니다). 사람이 브라우저로 받아 확인한다.
4. **검증된 구현.** 감사받지 않은 구현에 기대는 위험은 하이브리드 대신 `libcrux-ml-kem`·`libcrux-ml-dsa`(hax·F*로 기능 정확성 증명)로 줄인다(NIST ACVP 통과, RustCrypto와 같은 바이트, wasm 서명 약 1.2 ms(RustCrypto는 10.3 ms), `core.wasm` 약 +380 KB). NSS용 검증 모듈(CMVP)은 아니다. 남은 것: libcrux 키 타입에 zeroize가 없어 확장 키를 우리 버퍼(`Zeroizing`)로 만들지만, 서명 키 생성자에 값으로 넘기는 사본은 지우지 못한다.
5. **모바일 측정.** 아직 재지 않았다. 휴대폰에서 첫 서명 검증과 잠금 해제(PBKDF2-HMAC-SHA384 600,000회)를 잰다.
6. **웹 Worker.** 서명 연산은 메인 스레드에서 하되 같은 서명은 한 번만 검증한다. Worker로 옮길지는 모바일 측정을 보고 정한다.
7. **멤버 레코드와 hello의 체인.** 문서는 카드를 한 번만 싣지만 멤버 레코드(kind `m`)와 hello의 `chain`은 체인 전체를 싣는다(카드 하나 약 11.8 KB). 기기 수가 늘면 다시 본다.

## 6. 확인한 소스

- 2026-12-10: Go 1.27.4 `crypto/hpke` 소스(`hpke.go` `newContext`: base 모드만, `pq.go` `MLKEM1024`, KEM `0x0042`, `NewPrivateKey`가 64바이트 시드를 받음). `hpke` 0.15.2 `src/kem/mlkem.rs`(공유 비밀 = ML-KEM 공유 비밀, `encap_with_rng`가 `m` 32바이트를 뽑음). Apple CryptoKit 문서(`HPKE.Ciphersuite`, `MLKEM1024`, `MLDSA87`: <https://developer.apple.com/documentation/cryptokit/hpke/ciphersuite>, <https://developer.apple.com/documentation/cryptokit/mlkem1024>, <https://developer.apple.com/documentation/cryptokit/mldsa87>).
- 2026-12-04: libcrux와 바이트를 대조한 RustCrypto `ml-kem` 0.3.4의 `from_seed`, `encapsulate_deterministic`, `decapsulate`(암묵적 거부 `J(z ‖ c)`, NIST 벡터로 확인). `ml-dsa` 0.1.2의 `sign_internal`, `verify_with_context`, `from_expanded`. NIST ACVP 서버의 `internalProjection.json` 다섯 개.
