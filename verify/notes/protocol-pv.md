# P1–P5: 핸드셰이크·세션 프레임·페어링의 기호 모델 (ProVerif, 실행함)

## 모델: 형식 v4

모델은 형식 v4 핸드셰이크(`pqc/src/handshake.rs`, `docs/PQC_DESIGN.md` §2)를 따른다. ECDH는 없다.

- INIT은 `ek_i`만, RESP는 ML-KEM 암호문만 싣는다. ML-KEM-1024는 추상 KEM이다: 시작 기기의 임시 시드 `s`, 캡슐화 키 `ek(s)`, 응답 기기의 캡슐화 `encct(ek, m)` / `encss(ek, m)`, `s`를 가진 쪽만 여는 `decap`.
- 키 일정: `psk_hs = smac(PSK, th1)`(와이어에 나가지 않음), `prk = hpks(psk_hs, ML-KEM 비밀, (th1, sid_r))`(HPKE psk 모드 `KeySchedule`의 exporter secret), 세션 키와 확인 키는 `hkdf(prk, (라벨, th2))`(`Export(라벨 ‖ th2)`). `th1`·`th2`에는 임시 공개키가 없다.
- 페어링(`offer`, `joiner`)도 같은 핸드셰이크.

| id | 공격자 | 질의 | 결과 |
|---|---|---|---|
| P1–P4, P4b | 아래 "결과" 표와 같다 | 같다 | 판정이 모두 표와 같다(`run.ps1`, renderpc, 전체 약 1.4초) |
| P3 | phase 1에 DK 유출 | phase 0 세션의 `ctrlMsg`, `k_i2r`, `k_r2i` 비밀 | **증명됨** ×3. 임시 ML-KEM 하나가 지킨다 |
| P5 | 처음부터 아무 ML-KEM 암호문이나 연다(`kembreak`), DK는 새지 않음 | 같음 | **증명됨** ×3: PSK 입력 `psk_hs`가 지킨다 |

- **하이브리드가 아니라서 묻지 않는 성질.** "ML-KEM이 깨지고 나중에 DK가 새도 지난 세션은 비밀"은 v4에서 **거짓**이다: 그것을 지키던 ECDH가 없다. 형식 v4가 하이브리드를 빼며 내준 것이 바로 이 성질이라(`docs/PQC_DESIGN.md` "대가: 하이브리드가 없다") 질의가 없다. 대신 P5가 "ML-KEM이 깨져도 PSK가 안전하면 세션은 비밀"을 본다. 일상 동기화에서 중요한 쪽은 이것이다(레코드는 이미 DK로 봉인돼 있다). 이산로그를 푸는 공격자는 ECDH가 없으니 P3과 같은 질의다.
- 돌연변이 점검(커밋하지 않은 변형으로): `hpks`에 ML-KEM 비밀 대신 공개 상수를 주면 P3의 세 질의가 거짓, `psk_hs` 대신 공격자가 아는 키를 주면 P5의 세 질의가 거짓이 된다. 질의가 각 입력을 실제로 잡는다.

`tools/sweep full`의 `verify:proverif`가 `run.ps1`로 돌리고 결과가 아래 표와 다르면 실패한다(ProVerif가 없는 기계에서는 건너뜀).

모든 질의가 끝나고(종료 경고만 있고 "cannot be proved"는 없음) 결과는 아래 표와 같다. 공격 흔적은 모두 예상된 것(코드·비밀번호의 오프라인 추측, 코드를 가진 공격자)이고 **프로토콜의 약점은 찾지 못했다**(`docs/VERIFY_FINDINGS.md`에 이 모델에서 나온 항목은 없다).

## 도구

| | |
|---|---|
| 판 | ProVerif 2.05 ("Proverif 2.05. Cryptographic protocol verifier, by Bruno Blanchet, Vincent Cheval, and Marc Sylvestre") |
| 받은 것 | 공식 사이트(https://bblanche.gitlabpages.inria.fr/proverif/ → `install.html`)의 Windows 바이너리 묶음 `proverifbin2.05.tar.gz`, HTTPS로만(`curl --proto =https`) |
| 크기, SHA-256 | 14,797,875 바이트, `7B402CE05343E8819C8F05B871105C06D96D5C86556035FA3DB4AD24C0820A32` |
| 무결성 | 사이트는 체크섬도 서명도 내지 않는다. 확인할 수 있는 것은 HTTPS로 공식 사이트에서 받았다는 것과 위 해시뿐이다(다음에 받을 때 비교용) |
| 위치 | renderpc `E:\gleanash\tools\proverif\proverif2.05\proverif.exe` (설치 프로그램 없음, PATH·레지스트리 변경 없음. 묶음은 `…\dl\`, 명세 사본은 `…\spec\`, 로그는 `…\logs\`) |
| 지우기 | `ssh renderpc "Remove-Item -Recurse -Force E:\gleanash\tools\proverif"` |

## 실행

```
# 노트북에서: 명세를 renderpc로 복사하고 돌린다(가벼운 일이라 rx 없이 ssh로)
scp verify/proverif/{hs.pvl,p1_p2.pv,p3.pv,p4.pv,p4b.pv,p5.pv,run.ps1} renderpc:E:/gleanash/tools/proverif/spec/
ssh renderpc 'pwsh -NoProfile -File E:\gleanash\tools\proverif\spec\run.ps1 -ProVerif E:\gleanash\tools\proverif\proverif2.05\proverif.exe -LogDir E:\gleanash\tools\proverif\logs -PerQuery'

# rx로도 된다(작업 트리의 지금 파일, 4초). 경로는 / 로 쓴다(rx를 거치면 \ 가 사라진다):
tools/rx --light -- 'pwsh -NoProfile -File verify/proverif/run.ps1 -ProVerif E:/gleanash/tools/proverif/proverif2.05/proverif.exe -LogDir E:/gleanash/tools/proverif/logs'

# 파일 하나: cd verify/proverif && proverif -lib hs p1_p2.pv
# ProVerif가 있는 유닉스 계열: verify/proverif/run.sh <proverif 경로>
```

`run.ps1`(`run.sh`)은 파일마다 RESULT 줄과 시간을 찍고, 결과가 아래 "결과" 칸과 다르면 종료 코드 1로 끝난다. `-PerQuery`는 질의마다 다른 질의를 지운 사본을 `-LogDir`에 만들어 따로 돌려 시간을 잰다.

| 파일 | 내용 |
|---|---|
| `hs.pvl` | 공통: 추상 KEM(ML-KEM-1024)과 HPKE psk 모드 키 일정, HKDF·HMAC(일방향 함수), AES-GCM(키·nonce·aad가 모두 맞아야 열림, BLOB의 GMAC은 빈 평문), 방 id(§2.1, §2.4: 라벨이 다른 HKDF의 앞 16바이트), 피어 id(§2.3), 핸드셰이크 INIT/RESP/FIN과 키 일정(§3.1–§3.2), 세션 프레임(§4: DATA seq 0의 `open`, BLOB seq 1, ACK; aad = 종류 ‖ tag ‖ 카운터), 라이브러리의 모든 기기(기기 수·세션 수 무제한, 두 역할, 핸드셰이크의 id는 릴레이 곧 공격자가 정함), 페어링(§9: 제공 기기 `offer`, 새 기기 `joiner`, `pairing`) |
| `p1_p2.pv` | P1, P2 |
| `p3.pv` | P3: 세션은 phase 0, phase 1에 DK 유출 |
| `p4.pv` | P4 변형 A: 코드는 비밀 |
| `p4b.pv` | P4 변형 B: 공격자가 코드를 가짐(화면을 봄) |
| `p5.pv` | P5: ML-KEM이 깨지고 PSK는 안전 |

## 결과

표의 시간과 "판단" 칸은 P-256 ECDH를 쓰던 첫 모델에서 잰 것이다(renderpc, Ryzen 7 7800X3D). v4 모델의 판정은 같고, v4에서 P1·P3을 지키는 임시 비밀은 ECDH가 아니라 ML-KEM이다. 시간은 질의 하나만 남긴 파일을 따로 돌린 벽시계 시간(프로세스 시작 포함). 파일 전체: `p1_p2` 1.2 s, `p3` 0.3 s, `p4` 0.35 s, `p4b` 0.6 s.

"점검"은 의무가 아니라 모델이 헛돌지 않는지 보는 도달성 질의다. ProVerif는 `not event(E)`를 증명하려 하므로 **false(흔적 있음) = 정직한 실행이 끝까지 간다**가 바라는 답이다.

| id | 질의 | 결과 | 시간 | 판단 |
|---|---|---|---|---|
| 점검 | `event(RespAccept(..))`, `event(Recv(..))`, `event(RecvBlob(..))`, `event(RecvAck(..))` | false(도달) ×4 | 0.09–0.1 s | 핸드셰이크와 세 종류의 프레임이 실제로 끝까지 간다 |
| P1 | `inj-event(InitAccept(a,b,t,k1,k2)) ==> inj-event(RespStart(a,b,t,k1,k2))` | **증명됨** | 0.16 s | `mac2`는 PSK와 `eph_r`의 비밀 반쪽에 달린 `prk`로 `th2`(두 id, `sid_i`, `eph_i`)를 덮는다. 단사: 낡은 RESP는 `sid_i`가 다르다 |
| P1 | `inj-event(RespAccept(..)) ==> inj-event(InitFinish(..))` | **증명됨** | 0.12 s | `mac3`에는 `eph_i`의 비밀 반쪽이 필요하다: 재전송한 INIT는 끝낼 수 없다. 반사: 두 id가 `th1`에 있고 `id_i ≠ id_r` |
| P2 | `attacker(DK)`, `attacker(hkdf(DK, l_peer))`(PSK), `attacker(ctrlMsg)` | **증명됨**(비밀) ×3 | 0.08 s씩 | 릴레이는 방 id와 피어 id만 본다(둘 다 일방향) |
| P2 | `secret k_i2r`, `secret k_r2i`(모든 세션의 두 세션 키) | **증명됨** ×2 | 0.08 s씩 | |
| P2 | `event(Recv(k,t,n,m)) ==> event(Sent(k,t,n,m))` (DATA) | **증명됨** | 0.12 s | 받아들인 프레임은 같은 키·tag·seq·평문으로 보낸 것: 끼우기·옮기기·바꾸기·방향 바꾸기 불가 |
| P2 | `RecvBlob ==> SentBlob` (BLOB: tag, seq, stream, offset, payload) | **증명됨** | 0.12 s | GMAC이 위치와 payload를 묶는다(§4) |
| P2 | `RecvAck ==> SentAck` (ACK: tag, actr, upto, flags) | **증명됨** | 0.1 s | |
| 점검 | phase 1에 `attacker(DK)` | false(도달) | 0.09 s | 유출이 실제로 일어난다 |
| P3 | phase 1에 `attacker(ctrlMsg)` | **증명됨**(비밀) | 0.08 s | 세션 키는 임시 ECDH에 달리고 그 비밀 반쪽은 남지 않는다 |
| P3 | phase 1에 `secret k_i2r`, `secret k_r2i` | **증명됨** ×2 | 0.1 s씩 | (아래 "모델링에서 정한 것" 3 참고) |
| 점검 A | `event(NewGotDK(k))` | false(도달) | 0.05 s | 정직한 페어링이 끝까지 간다 |
| P4(a) A | `attacker(senc(kek(password), DK))` (감싼 묶음) | **증명됨**(비밀) | 0.04 s | 묶음은 페어링 세션 키로만 나간다 |
| P4(b) A | `attacker(DK)` | **증명됨** | 0.04 s | |
| P4(c) A | `inj-event(NewGotBundle(t)) ==> inj-event(OfferServed(t))` | **증명됨** | 0.06 s | 묶음을 받은 새 기기마다 그 세션에서 묶음을 내준 제공 기기가 하나씩 있다 |
| P4(e) A | `event(NewGotDK(k)) ==> k = DK` | **증명됨** | 0.04 s | 새 기기가 연 키는 라이브러리의 DK뿐 |
| P4(d) A | `weaksecret code` | **공격(예상)** | 0.04 s | 아래 흔적 1 |
| P4(d) A | `weaksecret password` | **증명됨** | 0.21 s | 코드가 없으면 비밀번호 추측을 확인할 재료(묶음)가 없다 |
| 점검 B | `attacker(code)`, `event(NewGotDK(k))` | false(도달) ×2 | 0.05 s씩 | |
| P4(a) B | `attacker(senc(kek(password), DK))` | **공격(예상)** | 0.06 s | 흔적 2 |
| P4(b) B | `attacker(DK)` | **증명됨** | 0.05 s | 코드를 가져도 비밀번호 없이는 DK를 못 얻는다(추측은 (d)) |
| P4(c) B | `inj-event(NewGotBundle(t)) ==> inj-event(OfferServed(t))` | **공격(예상)** | 0.1 s | 흔적 3. 단사 아닌 꼴도 거짓 |
| P4(e) B | `event(NewGotDK(k)) ==> k = DK` | **증명됨** | 0.06 s | 가짜 제공 기기도 새 기기에 다른 DK를 넣지 못한다 |
| P4(d) B | `weaksecret password` | **공격(예상)** | 0.31 s | 흔적 4 |

### 공격 흔적과 판단

1. **`weaksecret code`(A): 예상, 비용으로 막음.** ProVerif가 찾은 흔적: 릴레이가 페어링 방 id `room16(HKDF(PBKDF2(code), "gleanash pair room"))`를 보고, 추측한 코드로 같은 값을 계산해 맞춰 본다. 관찰한 INIT의 `mac1`도 같은 확인을 해 준다(흔적은 더 짧은 방 id 쪽을 골랐다). §9가 이미 적은 것: 2⁶⁰ × PBKDF2 20만 회를 10분 안에 해야 한다(H3). 기호 모델은 이 비용을 말할 수 없다.
2. **P4(a) B: 예상.** 코드를 가진 공격자가 코드로 PSK를 만들어 제공 기기와 핸드셰이크를 끝내고 `pair_hello`를 보내 감싼 묶음을 받는다. 코드 = 가까이 있다는 증명이라는 설계 그대로다(코드를 본 사람은 묶음을 받을 수 있다).
3. **P4(c) B: 예상.** 코드를 가진 공격자가 제공 기기 노릇을 한다(자기 `eph_r`로 RESP를 만든다). 새 기기는 공격자가 고른 "묶음"을 받는다(`NewGotBundle`, 대응하는 `OfferServed` 없음). 그러나 (e)가 B에서도 성립한다: 비밀번호로 감싸지 않은 것은 열리지 않으므로 새 기기가 엉뚱한 DK를 받아들이지는 않는다. 이 흔적은 (a)와 같은 원인(코드 = 인증의 전부)이다.
4. **`weaksecret password`(B): 예상, 비밀번호의 세기로 막음.** 흔적 2로 얻은 `senc(kek(password), DK)`가 비밀번호 추측을 오프라인으로 확인해 준다. §9가 적은 그대로(없앤 서버에서 로그인 뒤 `wrapped_dk`를 받을 수 있던 것과 같다): 비밀번호가 강해야 한다.

모델링 잔재로 판단한 것은 아래 "모델링에서 정한 것" 3 하나다. 진짜 약점은 없다.

## 모델링에서 정한 것

질의를 약하게 한 것은 없다.

1. **도달성 점검.** 파일마다 정직한 실행이 끝까지 가는지 보는 점검 질의가 있고 모두 도달한다. 그것이 없으면 "증명됨"이 모델의 오류(예: 짝이 안 맞는 패턴) 때문일 수도 있다.
2. **코드에 맞춘 것.** 페어링 방 id의 라벨은 `"gleanash pair room"`으로 라이브러리 방(`roomOf`)과 따로다. 방 id는 HKDF 출력의 앞 16바이트(`room16`), 라이브러리 방은 `HKDF(DK, "gleanash room")`. tag = `th2[0..4]`(`tagOf`). `seq`는 0부터 세는 공개 카운터, nonce = 접두사 ‖ 카운터. 기기마다(`!new dev`) 피어 id `trunc12(HMAC(PSK, "gleanash devtag:" ‖ dev))`를 릴레이에 보인다(핸드셰이크의 id는 여전히 공격자가 고른다).
3. **개시자의 세션 키는 `mac2`가 맞은 뒤에만 묶는다.** 검사 전에 묶으면 P3의 `query secret k_i2r`가 거짓이 된다. 흔적: 공격자가 phase 0에서 공격자가 고른 값으로 RESP를 보낸다. `mac2`가 틀려 개시자는 그 시도를 버리지만, 모델의 변수 `k_i2r`는 이미 그 값으로 만든 키에 묶였다. phase 1에 DK를 얻은 공격자는 그 키를 계산한다. 코드(`handshake.rs` `finish`)도 키를 먼저 계산하지만 `BadMac`이면 버리고 어디에도 쓰지 않는다. 그러니 이것은 질의 위치의 잔재이지 약점이 아니다. 키를 쓰는 곳은 코드와 같고 묶는 위치만 다르다.
4. **P2의 범위.** DATA만이 아니라 두 세션 키의 비밀성, BLOB(GMAC: stream·offset·payload를 묶음)과 ACK의 무결성을 본다.
5. **P4 변형 B는 따로 돌리는 파일(`p4b.pv`)이다.** 페어링 프로세스는 두 변형이 함께 쓰도록 `hs.pvl`에 있다. B에서는 `weaksecret code`를 묻지 않는다(공개한 값의 약한 비밀성은 뜻이 없다).

돌연변이 점검(커밋하지 않은 변형, P-256 ECDH를 쓰던 첫 모델에서): 응답자의 `mac3` 검사를 지우면 P1의 둘째 질의가 거짓, `prk`에서 ECDH를 빼면 P3의 세 질의가 거짓이 된다. 질의가 실제로 무언가를 잡는다.
## 모델에 없는 것

- **시간**: "10분", 2초 `join_wait`, 재시도, 4초 빈 방. "코드는 10분만"은 기호 모델로 말할 수 없다(코드 읽기·테스트: `pairing.rs` `ticket_single_use_and_expiry`).
- **한 번만**: 제공 기기는 반복하지 않는 응답자 하나로 두었다(세션 하나). 코드는 엔진이 여러 핸드셰이크를 받고 `Ticket`이 첫 `pair_hello`의 피어 id에만 묶음을 내준다. 같은 피어 id에서 온 `pair_hello`(새 세션 포함)에는 다시 내준다. 피어 id는 릴레이가 정하므로, 코드를 입력한 정직한 기기가 둘이면 릴레이가 둘째를 첫째의 id로 보여 묶음을 두 번 받게 할 수 있다. 둘 다 코드를 가진 쪽이라 P4의 약속(코드 없이는 묶음 없음)을 깨지 않는다.
- 실패 인증 5번 뒤 철회, 릴레이의 연결 수 제한(비용 논증).
- **수신 쪽 중복 제거**(`seq < next`는 버림, ACK는 `actr`가 커질 때만): 상태가 필요해 모델에 없다. P2의 무결성 질의는 단사가 아니다(같은 프레임을 두 번 받는 것은 모델에서 허용, 코드에서는 버림).
- 정직하지 않은 구성원(H8 밖). PSK를 가진 모든 기기는 정직하다고 둔다: P1의 "인증"은 **어떤 구성원과** 이야기한다는 것이고, 어느 기기인지는 세션 안의 `open`이 알린다(§2.3).
- 흐름 제어, 조각(MORE), `RESET`(인증 없음: 위조하면 다시 핸드셰이크할 뿐), BATCH(평문 포장), 세션 재개(§6.2), WebRTC 경로, 동시 INIT의 순서 규칙.
- 해시 길이·잘라 내기의 충돌(4바이트 tag 등). 기호 모델에서는 모든 함수가 단사다. 세션은 tag가 아니라 키가 가른다(tag가 우연히 같아도 키가 달라 열리지 않는다).
- 페어링 묶음의 다른 칸(`lib`, `relay`, `salt`, `iter`, §9.4의 구성원 칸): 코드를 가진 가짜 제공 기기는 이 칸들을 마음대로 채울 수 있다(흔적 3). 비밀번호로 감싼 DK는 바꿀 수 없으니(e) 기밀성은 그대로이지만, 예를 들어 `relay`가 다른 릴레이를 가리킬 수 있다. 릴레이는 원래 믿지 않는 쪽(§10)이라 그 결과는 서비스 거부에 그친다. 구성원 칸(소개장, 열쇠고리, `admit`)과 세대 교체 문서의 기호 모델은 R1의 `Secrecy.lean`(Lean, 증명됨)이 다룬다.
- P5는 Y2(`Engine2Progress.quiet_progress`)에 달린다.
