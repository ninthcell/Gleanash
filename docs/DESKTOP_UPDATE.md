# 데스크톱 앱 자동 업데이트 설계

대상: Windows 데스크톱 앱 Gleanash(Tauri 2). 웹 앱 Gleanash Go처럼 스스로 업데이트되게 하는 설계다. 코드는 서명·검증 크레이트 `update/`, 서명 도구 `tools/release-sign/`, `packaging/build-release.ps1`의 릴리스 단계, 확인과 받기 `src/update.rs`(control 명령, `--check-update`), 바꿔 끼우기·감시자·되돌리기 `src/update_swap.rs`에 있다. 명령·이벤트·상태 파일은 `docs/DESKTOP_IPC.md` "The app's own update".

**맥 앱에는 없다.** Mac App Store가 업데이트하므로(심사 지침 2.4.5(vii)) 맥 빌드는 이 문서의 확인·받기·교체·감시자·띠·"새 버전" 알림을 모두 뺀다. `Updater`는 늘 `off`이고 네트워크로 나가는 요청이 없다(`src/update.rs` `SELF_UPDATE`).

표기: **[확인]** 공식 문서로 확인함(출처와 확인일 2026-12-05) · **[못 함]** 공식 문서에서 확인하지 못함 · **[추정]** 근거는 있지만 확인하지 않은 판단. 외부 출처는 맨 끝 "출처"에 모았다.

---

## 0. 결론

**추천: 지금처럼 설치 프로그램 없는 `gleanash.exe` 한 파일을 유지한다. 앱이 직접 새 exe를 받아 소유자 키 서명을 확인하고, 사용자가 [업데이트]를 누르면 자기 exe를 바꿔 끼우고 다시 시작한다(§3의 방식 B). 파일은 Cloudflare R2(파일 저장소) 버킷에 내 도메인을 붙여 올린다(§2의 R2).**

- 이유 1: Tauri의 공식 업데이터는 NSIS나 MSI 설치본을 다시 실행하는 구조다. 포터블 exe 업데이트는 문서에 없다 [확인]. 설치본으로 바꾸면 설치 경로, 자동 시작 항목, 기존 사용자 이전을 모두 새로 다뤄야 한다.
- 이유 2: 업데이트의 안전은 호스팅(파일을 올려 두는 곳)이 아니라 **오프라인에 둔 소유자 서명 키**가 지킨다. Cloudflare 계정이 뚫려도 서명 없는 exe는 깔리지 않는다. 그래서 호스팅은 싸고 이미 쓰는 곳이면 된다. R2는 내려받기(egress) 요금이 없고 무료 한도가 저장 10 GB-월, 읽기 월 1천만 건이다 [확인].
- 사용자 경험은 웹 앱과 같다: 앱이 켜져 있으면 조용히 받아 두고 "새 버전이 있습니다 [업데이트]"를 보여 준다. **누를 때만** 바뀐다. 누르면 라이브러리를 깨끗이 닫고 exe를 바꿔 끼운 뒤 다시 연다. 새 exe가 뜨지 않으면 이전 exe로 저절로 돌아간다.
- 도메인이 아직 없으면 같은 설계로 **공개 GitHub 저장소의 Releases**에 올려도 된다(결정 2).

선택지와 근거는 §7의 결정 1~9에 있다. 결정마다 추천안이 있다.

---

## 1. 지금 상태

- 배포물: `packaging/build-release.ps1`이 `dist\windows\gleanash.exe` **한 파일**(설치 프로그램 없음)과 `BUILD-INFO.txt`(커밋, 넣은 주소, 웹 빌드 번호, SHA-256)를 만든다. Tauri CLI를 쓰지 않고 `cargo build --release -p gleanash-desktop`로 만든다. `desktop-tauri/tauri.conf.json`은 `"bundle": {"active": false}`, 버전 `0.1.0`.
- 사용자는 exe를 원하는 폴더에 둔다. 자동 시작을 켜면 `HKCU\…\Run`의 `Gleanash` 값에 `"<exe 경로>" --background`가 들어간다. 앱은 시작할 때마다 이 값을 **지금 exe의 경로**로 고쳐 쓴다(`desktop-tauri/src/win.rs` `autostart_apply`, `migrate_autostart`). 그래서 exe가 옮겨져도 다음 실행에서 따라온다.
- 손으로 바꾸는 길도 있다: 트레이에서 **끝내기** → 같은 자리에 새 exe 덮어쓰기 → 실행(`desktop-tauri/README.md` "Upgrading an existing installation"). 처음 설치할 때와 자동 업데이트를 쓰지 않을 때 이 길을 쓴다.
- **Windows 앱은 코드 서명(Authenticode) 없이 배포한다.** 그래서 처음 실행할 때 SmartScreen 경고가 뜨고("추가 정보 → 실행"), 버전마다 경고가 다시 나올 수 있고, 백신이 오탐할 수 있다.
- 웹 앱의 업데이트(`web/js/5c-install.js`): 앱을 열거나 앞으로 가져올 때 서비스 워커가 새 버전을 받아 둔다. 그러면 "새 버전이 있습니다 [업데이트]" 띠(`#update-bar`, `web/style.css` `.update-bar`)와 메뉴 줄(`#d-update`)이 나온다. 누르면 그때 바뀐다. 빌드 번호(`0.1.0-<지문 12자>`)는 메뉴 맨 아래와 설정에 보인다(`buildInfoHtml`). 문구 "새 버전이 있습니다", "업데이트"는 `i18n/strings.json`에 네 언어로 이미 있다.
- 종료 경로: 트레이 **끝내기**, `--quit`, 로그오프는 모두 `Control::shutdown`을 부른다. 라이브러리를 닫고 "깨끗이 닫힘"으로 표시하므로 다음에 열 때 기기 id가 유지된다. 강제 종료는 데이터를 잃지 않지만 기기 id가 바뀐다(`docs/DESKTOP_IPC.md` §11.3, `docs/ARCHITECTURE.md` §10).
- 데스크톱 백엔드는 이미 HTTP 클라이언트 `ureq`와 `sha2`를 쓴다. 서명은 `pqc/`(ML-DSA-87, 형식 v4)가 있다.

### 1-1. 보안 전제

자동 업데이트가 없으면 데스크톱 앱은 Cloudflare에서도 다른 어디에서도 코드를 받지 않는다. 자동 업데이트는 밖에서 코드가 들어오는 길을 연다. Gleanash는 종단간 암호화 앱이다. 데스크톱에서 도는 코드는 라이브러리 키를 읽는다. 그러니 **업데이트 경로는 곧 키를 읽는 코드가 들어오는 길**이다.

전제는 이것이다: **데스크톱 앱은 소유자의 오프라인 업데이트 키로 서명된 코드만 받는다. 호스팅(Cloudflare든 GitHub든)은 바이트를 나를 뿐이다.** 호스팅이 뚫려도 공격자가 할 수 있는 일은 두 가지뿐이다. 하나는 업데이트를 안 보이게 숨기는 것이다(동결). 다른 하나는 이미 서명된 옛 버전을 내미는 것이다. 옛 버전은 §1-2의 번호 규칙이 막는다. 동결은 막을 수 없지만 알아챌 수 있게 한다.

### 1-2. 서명과 키

- **무엇에 서명하나:** exe가 아니라 **매니페스트**에 서명한다. 매니페스트는 새 버전의 주소와 해시를 적은 작은 JSON 파일이다(§5-2). 여기에는 exe의 SHA-256과 크기, 버전, 순번(`seq`), 채널, 플랫폼이 들어간다. 앱은 서명을 확인한 다음, 받은 exe의 해시와 크기가 매니페스트와 같은지 본다. 서명은 매니페스트 파일의 **바이트 그대로**에 건다. 그래서 JSON 정규화 문제가 생기지 않는다. 서명할 바이트 앞에는 `gleanash-update-v1\0` 같은 용도 구분 문자열을 붙인다. 그래야 같은 키의 서명이 다른 곳에 재사용되지 않는다.
- **어떤 서명인가:** 결정 3. 프로젝트가 이미 가진 ML-DSA-87 서명(FIPS 204, `pqc/`)을 쓴다. 새 의존성이 없고, 앱의 다른 서명과 같은 양자 내성 수준이다. Tauri 업데이터를 쓰면 Tauri 서명 형식으로 고정된다. Tauri 문서는 알고리즘 이름을 적지 않는다 [못 함]. minisign(Ed25519) 형식이라는 것은 2차 자료로만 안다.
- **키 두 개:** 앱에 공개 키 두 개를 넣는다. 주 키(K1)는 평소 서명에 쓴다. 예비 키(K2)는 다른 곳(종이나 다른 USB)에 오프라인으로 둔다. 앱은 둘 중 하나의 서명을 받아들인다.
  - **역할:** 신뢰 키마다 `"role": "primary" | "reserve"`가 있다(생략하면 primary). K2는 `"reserve"`로 넣는다(`release-sign keygen --role reserve`가 이 줄이 든 항목을 찍어 준다). **reserve 키는 어떤 매니페스트로도 폐기되지 않는다.** 매니페스트의 `revoke`에 reserve 키 이름이 있어도 앱은 그 항목을 무시한다(서명한 키가 무엇이든). reserve 키는 새 앱 버전이 다른 `update-keys.json`을 들고 나올 때만 바뀐다. 그래서 K1이 유출돼도 공격자가 K2를 폐기할 수 없다. primary 키의 폐기는 아래처럼 다른 유효한 키의 서명으로 한다.
  - **K2 서명은 번호 기록보다 우선한다:** reserve 키가 서명한 매니페스트는 primary 키의 매니페스트가 남긴 번호 기록(아래 "번호 규칙"의 (`seq`, `issued`)와 받아들인 `seq`)을 덮는다. 유출된 K1이 아주 큰 `seq`나 먼 미래의 `issued`를 서명해도, K2로 서명한 **평소의 다음 번호** 릴리스가 받아들여진다. 그래서 K2는 **복구할 때만** 쓴다. 평소 릴리스에 함께 서명하면, 호스팅을 손에 넣은 사람이 가장 최근의 K2 서명 매니페스트를 다시 내밀어 그 뒤에 K1으로만 낸 릴리스를 본 앱을 되돌릴 수 있다(지금 도는 버전보다 새 것까지만).
- **키 보관:** 개인 키는 비밀번호로 암호화한 파일로, 빌드하는 PC에도 상시로 두지 않는다. 서명할 때만 USB에서 읽는다. 호스팅, CI, Cloudflare 계정, 저장소에는 절대 두지 않는다. 사본은 두 곳에 둔다(Tauri 문서도 "키를 잃으면 이미 설치된 사용자에게 새 업데이트를 낼 수 없다"고 경고한다 [확인]).
- **번호 규칙(옛 버전으로 되돌리는 공격 방지):** 매니페스트의 순번(`seq`)은 릴리스마다 1씩 커지는 정수다. exe에도 빌드할 때 자기 `seq`가 들어간다. 앱은 다음 두 값보다 큰 순번만 받는다. (1) 자기 `seq`, (2) 이 프로필이 지금까지 받아들인 가장 큰 `seq`(`%APPDATA%\Gleanash\update-state.json`). 그래서 호스팅이 옛날 매니페스트와 exe를 내밀어도 깔리지 않는다. 받아들이기 전에 본 것도 막는다: 앱은 지금까지 본 가장 새 진짜 매니페스트의 (`seq`, `issued`)를 기억하고, 그보다 오래된 것(더 작은 `seq`, 또는 같은 `seq`에 더 이른 `issued`)은 `stale_replay`로 거절한다(예: `rollout: 0`을 `rollout: 100`으로 되돌려 내밀거나, 막힌 `seq` 12를 고친 `seq` 13을 본 뒤 다시 내미는 것). 더 큰 `seq`는 `issued`와 무관하게 받는다. 이 기록을 덮을 수 있는 것은 K2 서명뿐이다(위 "K2 서명은 번호 기록보다 우선한다"). 소유자가 버전을 되돌리려면 옛 코드를 **더 큰 `seq`로** 다시 빌드해 낸다(§5-4).
- **동결 알림:** 매니페스트에 `issued`(서명한 시각)를 넣는다. 소유자는 새 버전이 없어도 90일마다 같은 내용을 새 시각으로 다시 서명해 올린다. 앱이 확인에 성공했는데 받은 매니페스트가 180일보다 오래됐으면 설정의 업데이트 줄에 "업데이트 정보가 오래되었습니다"를 보인다. 업데이트를 막지는 않는다(결정 7).
- **키 분실:**
  - K1을 잃음: K2로 서명한 새 버전을 낸다. 그 버전에는 새 키 쌍(K1′, K2)을 넣는다. 사용자는 아무것도 하지 않는다.
  - K1과 K2를 모두 잃음: 자동 업데이트는 끝이다. 새 키를 넣은 exe를 내려받기 페이지에 올리고, 사용자가 손으로 한 번 바꿔야 한다. 그 뒤로 다시 자동이다. 그래서 내려받기 페이지(손으로 받는 길)는 항상 남겨 둔다.
- **키 유출:**
  - K1 유출: 공격자는 호스팅이나 사용자 네트워크까지 손에 넣어야 악성 업데이트를 깔 수 있다. 소유자는 곧바로 K2로 서명한 새 버전을 평소의 다음 `seq`로 낸다. 공격자가 그 전에 K1으로 아주 큰 `seq`를 내밀었어도 이 버전은 받아들여진다(받아 둔 K1 쪽 파일은 버린다). 그 버전은 K1 대신 새 키 K3을 믿는다. 매니페스트에 `revoke: ["K1"]`도 넣는다. 공격자가 K1로 `revoke: ["K2"]`를 서명해 내밀어도 K2는 reserve라 폐기되지 않는다.
  - 폐기 목록은 K2로 서명하므로, 아직 옛 버전인 앱도 읽고 따른다. 그 앱은 이후 K1 서명만 붙은 매니페스트를 받지 않는다. 폐기 목록은 `update-state.json`에 남는다(이 파일이 있는데 읽히지 않으면 새 상태로 덮어쓰지 않고 읽힐 때까지 확인을 하지 않으며(`state_io`), 매니페스트에서 배운 것(폐기)을 파일에 쓰지 못하면 그 확인에서 아무것도 받지 않는다. 손상된 파일은 `.bad`로 남기고 읽히는 폐기 이름은 새 상태로 옮긴다. 파일이 아예 없으면 첫 설치와 같다). 목록에는 **지금 신뢰 목록에 있는 primary 키 이름만** 들어간다(reserve 키와 모르는 이름은 무시). 새 폐기가 들어오면 받아 두고 설치를 기다리던 파일은 지우고, 지금 매니페스트가 여전히 가리키면 다시 받는다.
  - 옛 앱은 K3을 모른다. 옛 앱이 남아 있는 동안 같은 주소에 올리는 매니페스트에는 K2 서명을 함께 붙여야 그 앱들이 따라올 수 있다.
  - 다만 공격자가 폐기 목록이 든 매니페스트를 숨기면 막지 못한다. 이 경우를 줄이려고 호스팅 계정에도 2단계 인증을 건다.
  - K2도 유출: "모두 잃음"과 같다. 새 키를 넣은 exe를 손으로 배포하고, 내려받기 페이지와 앱 공지로 알린다.
- **TLS:** HTTPS만 쓴다(인증서 확인은 `ureq` 기본값). 안전은 서명이 지키므로 TLS(암호화 연결)는 엿보기와 동결을 줄이는 2차 방어다.

---

## 2. 호스팅 후보

exe는 Tauri 앱에 웹 UI와 `core.wasm`이 들어 있어 십수 MB로 본다 [추정]. 25 MiB 한도는 Pages / Workers 정적 파일에만 걸린다(아래 표).

| | **R2 + 내 도메인** (추천) | Pages / Workers 정적 파일 | **GitHub Releases** (공개 저장소) | R2 + `r2.dev` 주소 |
|---|---|---|---|---|
| 비용 | 무료 한도 안이면 0원. 저장 10 GB-월, 쓰기(Class A) 월 100만, 읽기(Class B) 월 1천만 무료. 넘으면 저장 $0.015/GB-월, 읽기 100만 건당 $0.36. **내려받기 요금 없음** [확인] | 0원. 정적 파일 요청·전송량 무제한 | 0원 | R2와 같음 |
| 대역폭 | 요금 없음, 계정당 최대 100 Gbps [확인] | 무제한 | "릴리스 총 크기와 대역폭에 제한이 없다" [확인] | **변동 속도 제한, 429 응답, 처리량 제한 가능** [확인] |
| 파일 하나 한도 | 5 TiB(한 번 올리기 5 GiB) [확인] | **25 MiB** [확인] | 2 GiB 미만, 릴리스당 1,000개 [확인] | R2와 같음 |
| 가용성 | Cloudflare 운영. 릴레이·웹 앱과 같은 회사라 장애도 함께 | 같음 | GitHub 운영. Cloudflare와 따로 죽는다 | "프로덕션용이 아니다" [확인] |
| 소유자 운영 부담 | 도메인이 Cloudflare에 있어야 한다. 버킷 하나, 커스텀 도메인 연결 한 번. 올리기는 `npx wrangler r2 object put` | 이미 쓰는 Pages에 파일 추가. 그러나 웹 앱 배포와 엉킨다 | 공개 저장소 하나(바이너리만), 올리기는 `gh release create` | 가장 쉬움 |
| 신뢰 경계 | Cloudflare 계정 = 웹 앱 코드 공급자와 같은 계정. 서명이 있으니 뚫려도 동결·숨기기만 가능 | 같음 | GitHub 계정. 서명으로 같은 보호 | 같음 |
| 무엇이 보이나 | 매니페스트를 받는 기기의 IP와 시각 | 같음 | GitHub이 IP와 시각을 봄 | 같음 |
| 판정 | **추천** | exe가 25 MiB를 넘으면 불가. 넘지 않아도 웹 앱 배포마다 exe를 같이 올려야 해서 맞지 않음 | **도메인이 없을 때의 대안**, 또는 예비 미러 | 사용 안 함 |

- 비용 계산: 활성 데스크톱 1만 대가 하루 4번 매니페스트를 확인하면 월 120만 건이다. 읽기 무료 한도 1천만의 12%다. 매니페스트는 몇 KB다. exe 20 MB를 월 2번 내면 1만 대가 월 400 GB를 받는다. R2는 내려받기 요금이 없으므로 0원이다. 저장은 버전 10개를 남겨도 0.2 GB다. **1만 대까지 0원**이다 [확인된 단가로 계산].
- 비교 대상에서 뺀 것: Microsoft Store(서명을 Store가 해 주는지 [못 함]), winget(배포 목록일 뿐 자동 업데이트를 하지 않음), 자체 서버(운영 부담).
- GitHub Releases는 공개 저장소면 로그인 없이 받는다. 비공개 저장소의 릴리스 파일은 토큰이 필요하다는 것을 공식 문서가 명시하지는 않는다 [못 함]. 그래서 **공개** 저장소(예: `Gleanash-releases`, 소스 없이 바이너리와 매니페스트만)를 전제로 한다.

---

## 3. 업데이트 방식

### 방식 A. `tauri-plugin-updater` (설치본으로 바꿈)

- **동작:** Windows에서 업데이터는 Tauri가 만든 NSIS(`-setup.exe`) 또는 MSI 설치본을 받아서 다시 실행한다 [확인: "It will be re-used by the updater"]. 포터블 exe를 업데이트하는 방법은 문서에 없다 [확인: 없음]. 설치 단계가 시작되면 앱이 **자동으로 끝난다**("a limitation of Windows installers") [확인]. 설치 모드는 `passive`(진행 막대, 기본), `basicUi`, `quiet`다. `quiet`는 관리자 권한을 스스로 요청할 수 없어 사용자별 설치에서만 된다 [확인]. 서명은 끌 수 없고, 키는 `tauri signer generate`로 만들며 비밀번호를 걸 수 있다 [확인]. 기본으로 더 높은 버전만 받는다. `version_comparator`로 바꿀 수 있다 [확인]. 운영에서는 TLS가 강제된다 [확인].
- **설치본으로 바꾸면 생기는 일:**
  - Tauri CLI 번들러와 NSIS 도구를 빌드에 들여야 한다. 지금은 Tauri CLI를 쓰지 않는다.
  - NSIS 기본값은 **현재 사용자 설치**다. 관리자 권한이 필요 없고 `%LOCALAPPDATA%`에 깔린다 [확인]. `perMachine`이나 `both`는 관리자 권한이 필요하다 [확인]. 현재 사용자 설치를 쓰면 된다.
  - 설치 경로가 고정되므로 "원하는 폴더에 두기"가 없어진다. Run 항목은 `autostart_apply`가 다음 실행 때 새 경로로 고쳐 쓰므로 그대로 동작한다.
  - 기존 포터블 사용자는 한 번 손으로 옮겨야 한다. 설치본을 실행하고, 옛 exe를 지운다. 프로필(`%APPDATA%\Gleanash`)은 그대로라 데이터 이전은 없다.
  - 서명 없는 **설치 프로그램**이 하나 더 생긴다. 설치본을 브라우저로 받으면 SmartScreen이 또 경고한다. 업데이트 때 앱이 직접 받아 실행하는 설치본에도 경고가 뜨는지는 [못 함]이다(아래 MOTW).
  - 설치 중 앱이 강제로 끝나는데, 그 전에 `on_before_exit` 훅이 불린다 [확인]. 여기서 `Control::shutdown`을 부르면 라이브러리를 깨끗이 닫을 수 있다.
  - 실패하면 복구는 설치 프로그램 몫이다. 새 버전이 뜨지 않을 때 이전 버전으로 돌아가는 기능은 문서에 없다 [못 함].
- **규모:** 중간. 빌드 바꾸기(번들러, 아이콘, 설치본 설정), 플러그인 연결, 이전 안내. 서명 형식은 Tauri 것으로 고정된다.
- **위험:** 빌드 체인이 커진다. 설치본과 업데이트 흐름을 Tauri 버전에 맡긴다. 포터블 사용 방식이 없어진다.

### 방식 B. 포터블 유지 + 앱이 직접 바꿔 끼우기 (추천)

- **받기:** 앱이 매니페스트를 받아 서명과 `seq`를 확인한다. exe는 **지금 exe와 같은 폴더**에 `gleanash.exe.new`로 받는다. 같은 드라이브여야 이름 바꾸기가 한 번에 된다. 받은 뒤 크기와 SHA-256을 확인한다. 중간에 끊기면 다음 확인 때 처음부터 다시 받는다. 이어받기는 하지 않는다. 파일이 작다.
- **폴더에 쓸 수 없으면**(예: `C:\Program Files` 안에 둔 경우): 받지 않는다. "새 버전이 있습니다 [내려받기 페이지 열기]"만 보인다.
- **바꿔 끼우기:** 사용자가 [업데이트]를 누르면 다음 순서로 진행한다.
  1. 오래 걸리는 작업(가져오기, 내보내기, 백업, 원본 받기 대기열 중 사용자가 시작한 것)이 돌고 있으면 "끝나면 업데이트합니다"로 미룬다.
  2. `<exe>.new`를 `staged`의 크기와 SHA-256으로 다시 확인한다(받은 뒤 바뀌었으면 지우고 `hash_mismatch`). 확인할 때 연 핸들을 이름 바꾸기까지 잡고 있고(읽기만 공유: 그 사이에 아무도 쓰거나 바꿔 놓을 수 없다), 그 핸들의 파일을 바꾼다.
  3. `gleanash.exe` → `gleanash.exe.old`, `gleanash.exe.new` → `gleanash.exe`로 이름을 바꾼다. 둘째가 실패하면 첫째를 되돌린다(바뀐 것 없음, `swap_failed`). 실행 중인 exe의 이름 바꾸기는 실제로 된다 [확인: U4 실측, 아래 "U4 실측"]. `MOVEFILE_DELAY_UNTIL_REBOOT`은 관리자만 쓸 수 있어 쓰지 않는다 [확인].
  4. **감시자:** 교체가 잘 됐는지 지켜보는 보조 프로세스다. 이름을 바꾼 **뒤** `update-state.json`에 `swap` 기록을 쓰고, `gleanash.exe.old --update-watch <pid> [--background]`를 띄운다(띄우지 못하면 3을 되돌린다). 그다음 앱이 `Control::shutdown`으로 동기화를 멈추고 라이브러리를 깨끗이 닫아("깨끗이 닫힘" 표시, 기기 id 유지, 내구성 게이트는 닫기에서 지켜진다 ARCHITECTURE §10) 끝난다. **라이브러리를 이름 바꾸기 뒤에 닫는 이유:** 이름 바꾸기가 실패하면 열려 있는 라이브러리를 그대로 두고 옛 버전으로 계속해야 하기 때문이다(닫은 뒤에 실패하면 닫힌 라이브러리로 계속하게 된다). 감시자는 Tauri와 단일 인스턴스 플러그인을 띄우기 **전에** `main`에서 인자를 보고 감시자로만 동작한다. 그래야 새 exe의 단일 인스턴스 검사(앱이 두 개 뜨지 않게 막는 장치)와 부딪치지 않는다.
  5. 감시자는 옛 프로세스가 끝나기를 기다린다. 그다음 `gleanash.exe --after-update`를 띄운다(창이 숨겨져 있었으면 `--background`도 붙임). 새 exe는 라이브러리를 열고(비밀번호가 필요해 못 열어도 열기를 시도한 뒤) 첫 화면(페이지의 `ready` 호출) 또는, 창 없이 트레이로 시작했으면 트레이까지 오면 `swap.phase`를 `healthy`로 쓴다("정상"). 같은 때 "업데이트했습니다" 알림(`updated`)이 상태에 실린다.
  6. 90초(`GLEANASH_UPDATE_WATCH_SECS`로 줄일 수 있다) 안에 "정상"이 안 오거나 새 프로세스가 죽으면 감시자가 새 프로세스를 끝내고 되돌린다. `gleanash.exe`를 `gleanash.exe.bad`로, `.old`를 `gleanash.exe`로 바꾸고 옛 버전을 띄운다(창이 숨겨져 있었으면 `--background`). 이 `seq`는 `failed_seqs`에 적어 다시 자동으로 받지 않는다. 기록은 이름을 바꾸기 **전에** 쓴다(감시자가 중간에 죽어도 다음 실행이 알 수 있다). 옛 버전의 상태에 `rolled_back`이 실리고 페이지가 "업데이트하지 못해 이전 버전으로 돌아왔습니다"를 한 번 보인다(`update_ack`까지).
  7. "정상"이면 다음 시작 때 `.old`와 `.bad`를 지운다(감시자가 `.old`에서 도는 동안은 지울 수 없다: 실행 중인 exe는 이름은 바꿀 수 있어도 지워지지 않는다 [확인: U4 실측]).
- **시작할 때 정리:** 앱은 시작할 때(`Updater::new`, 상태를 읽기 전, 두 번째로 뜨는 복사본도 포함) 자기 폴더의 `.new.part`, `.old`, `.bad`와 `update-state.json`의 `swap`을 본다. `healthy`면 `.old`와 `.bad`를, `rolled_back`이면 `.bad`를 지우고 기록을 비운다. `swapped`인데 옛 exe가 돌고 있으면(누가 손으로 되돌림) 실패로 적고 알린다. 기록 없이 남은 `.old`, `.bad`와 10분 넘게 안 쓴 `.new.part`는 하루/10분이 지나야 지운다(다른 복사본이 쓰는 중일 수 있다). 감시자가 죽어도 이 규칙으로 정리된다. 이름 바꾸기 도중에 전원이 나가 `gleanash.exe`가 없는 경우는 Run 항목도 바로가기도 실패하므로 자동 복구가 안 된다. 그래서 3단계는 "옛 것을 `.old`로" 다음 "새 것을 제자리로" 순서로 하고, 그 사이는 밀리초다. 이 경우를 위해 사용자 안내(문제 해결)에 "`gleanash.exe`가 없고 `gleanash.exe.old`가 있으면 이름을 되돌리세요"를 둔다.
- **Run 항목:** exe 경로가 그대로라 바뀌지 않는다. `--after-update`와 `--background`로 뜬 새 exe도 `migrate_autostart`/`autostart_apply`를 거치지만 같은 값을 다시 쓰지 않는다(U4 e2e로 확인: 테스트 전용 Run 값 `GleanashTest-<pid>`가 교체와 되돌림 뒤에도 그대로).
- **규모:** 중간. Rust 약 600~900줄(매니페스트·서명 확인, 받기, 바꿔 끼우기, 감시자) + UI 한 줄과 설정 하나 [추정]. 설치본, 번들러, 새 도구는 없다.
- **위험:** 자기 exe를 받아 바꿔 끼우는 동작은 백신 휴리스틱에 걸리기 쉽다 [추정]. 서명 없는 exe라 더 그렇다. 시험판을 Windows Defender로 검사하고, 오탐이 나오면 Microsoft에 제출한다. 감시자 흐름은 테스트로 덮는다(U4, `desktop-tauri/tools/update-swap.mjs`). U4 실측에서는 실시간 보호가 켜진 PC에서 바꿔 낀 exe가 막히지 않고 떴고 `MpCmdRun -Scan`도 위협을 찾지 못했다 [확인, 한 대·시험용 빌드 한 개이므로 다른 PC나 서명 없는 릴리스 빌드의 오탐 가능성을 없애지는 않는다].

### 방식 C. 기타

- **C1. 알림만:** 매니페스트만 확인하고 "새 버전이 있습니다 [내려받기 페이지 열기]"를 보인다. 바꿔 끼우기는 사용자가 지금처럼 손으로 한다. 규모가 가장 작다(U1 + U3 일부 + U5). 브라우저로 받으므로 SmartScreen 경고가 매번 다시 뜬다. **B의 첫 단계이자 B가 쓸 수 없을 때의 대안**으로 넣는다.
- **C2. Velopack 같은 업데이트 프레임워크:** 차분(delta) 업데이트와 자체 설치 관리자를 준다. 그 대신 설치 구조를 그 도구에 맞추고 서명 형식도 따라야 한다. A와 같은 이유로 맞지 않는다. 공식 문서는 확인하지 않았다 [못 함].
- **C3. MSIX / App Installer:** 패키지 서명이 필수라 코드 서명 없이 배포하는 방식과 맞지 않는다 [추정].

### 3-1. SmartScreen, Mark-of-the-Web, Smart App Control

- **SmartScreen**은 앱(브라우저 포함)이 받아서 실행하는 파일을 평판으로 검사한다. 평판이 없으면 경고한다 [확인]. 브라우저로 받은 서명 없는 새 exe는 버전마다 평판이 없으므로 경고가 다시 뜰 수 있다.
- **Mark-of-the-Web**(`Zone.Identifier` 스트림)은 받은 파일에 붙는 "인터넷에서 왔음" 표시다 [확인: 스트림 형식]. 이 표시를 붙이는 것이 받는 앱인지 운영체제인지는 공식 문서로 확인하지 못했다 [못 함]. 흔히 알려진 바로는 브라우저 등이 직접 붙인다. **U4 실측(Windows 11 Home 10.0.26300, 실시간 보호 켬):** 앱이 `UreqHttp`로 받고 `download()`와 같은 순서(`.new.part`에 쓰기, `sync_all`, `.new`로 이름 바꾸기)로 둔 실제 exe(`rustup-init.exe`, 12.8 MB, https)의 스트림은 `:$DATA` 하나뿐이다. **`Zone.Identifier`가 붙지 않는다** [확인]. 바꿔 낀 `gleanash.exe`도 `:$DATA`뿐이다. 따라서 MOTW가 없는 파일이므로 SmartScreen이 끼어들 근거가 없다고 판단한다(SmartScreen과 첨부 파일 관리자는 이 스트림을 보고 움직이며, 화면은 보지 않았다). 사용자가 브라우저로 받은 **처음 설치본**의 MOTW는 그 파일에만 있고 새 파일로 옮겨 가지 않는다. 측정 도구: `desktop-tauri/tools/update-measure.ps1`, 시험 `update::tests::measure_motw_of_a_file_ureq_downloads`(`--ignored`).
- **Smart App Control**(Windows 11): 켜져 있으면 "알 수 없는 서명 없는 코드"를 막고, 앱별 예외가 없다 [확인]. 이것은 처음 설치부터 Gleanash 실행을 막는다. 업데이트 방식과 상관없다. 꺼져 있거나 평가 모드인 PC에서만 쓸 수 있다. 코드 서명 없이 배포하는 데서 오는 한계이므로 사용자 안내에 적어 둔다.

### 3-2. 비교 요약

| | A. Tauri 업데이터 | **B. 직접 바꿔 끼우기** | C1. 알림만 |
|---|---|---|---|
| 배포 형태 | 설치본(NSIS, 사용자별) | 포터블 exe 그대로 | 포터블 exe 그대로 |
| 기존 사용자 이전 | 한 번 손으로 | 없음 | 없음 |
| 관리자 권한 | 불필요(사용자별) | 불필요 | 불필요 |
| 서명 형식 | Tauri 것(알고리즘 명시 없음) | 우리가 고름(결정 3) | 우리가 고름 |
| 실패 시 되돌리기 | 문서에 없음 | 감시자가 이전 exe로 | 해당 없음 |
| 업데이트 때 SmartScreen | [못 함] | 끼어들 근거 없음: 받은 파일에 MOTW가 없다 [확인, U4 실측 §3-1] | 매번 다시 뜰 수 있음 |
| 구현 규모 | 중간 + 빌드 체인 변경 | 중간 | 작음 |
| 추천 | | **추천** | B의 첫 단계, 대안 |

### 3-3. U4 실측 요약

Windows 11 Home 10.0.26300, Windows Defender 실시간 보호 켬(서명 1.463.608.0). 도구: `desktop-tauri/tools/update-measure.ps1`, 흐름 전체는 `desktop-tauri/tools/update-swap.mjs`. 창은 띄우지 않았고 화면은 보지 않았다.

| | 질문 | 결과 |
|---|---|---|
| (i) | 실행 중인 exe의 이름을 바꿀 수 있나 | **된다.** 실행 중인 Gleanash의 `gleanash.exe`를 `gleanash.exe.old`로 바꿔도 프로세스는 계속 돌고, 같은 이름으로 다른 파일을 복사해 넣을 수 있다. 실행 중인 파일을 **지우는 것은 거부된다**(`Access ... denied`): 그래서 `.old`는 감시자가 끝난 뒤 다음 시작에 지운다. 바꾼 뒤에도 실행 중인 프로세스의 이미지 경로는 옛 이름(`gleanash.exe`)으로 보인다 |
| (ii) | 앱이 `ureq`로 받은 `.new`에 `Zone.Identifier`가 붙나 | **붙지 않는다.** 스트림은 `:$DATA` 하나(실제 https 다운로드, 12.8 MB exe, 앱의 받기와 같은 파일 쓰기 순서) |
| (iii) | 바꿔 낀 exe를 실행할 때 SmartScreen이 끼어드나 | **MOTW가 없으므로 끼어들 근거가 없다.** 바꿔 낀 `gleanash.exe`의 스트림도 `:$DATA`뿐. (판단 근거는 MOTW 유무이고, SmartScreen 화면은 보지 않았다) |
| (iv) | Windows Defender가 바꿔 낀 exe를 막나 | **막지 않았다.** 실시간 보호가 켜진 채 e2e 54개 검사(교체 후 새 exe가 0.3초 만에 "정상"을 쓰고 뜬다)가 통과했고, `MpCmdRun -Scan -ScanType 3 -File`은 "found no threats"(종료 코드 0). 한 PC, 시험용 디버그 빌드 한 개의 결과다: 서명 없는 릴리스 빌드와 다른 PC의 오탐은 이것으로 배제되지 않는다 |

---

## 4. 사용자 경험 흐름 (방식 B)

### 4-1. 언제 확인하나

- 앱이 시작되고 1~3분 뒤(무작위), 그리고 켜져 있는 동안 6시간마다(트레이 상주 포함) 매니페스트를 받는다. 창을 다시 열 때도 마지막 확인이 1시간보다 오래됐으면 한 번 더 받는다(웹 앱의 "앞으로 가져오면 확인"과 같은 감각).
- 보내는 것: `GET` 하나. 기기 id, 라이브러리, 설치 id는 보내지 않는다. 호스팅에는 IP와 시각만 보인다.
- 설정 → 일반에 **"새 버전 자동 확인"**(기본 켬)과 **[지금 확인]** 버튼을 둔다. 끄면 확인도 받기도 하지 않는다. [지금 확인]은 켜고 끔과 상관없이 동작한다. 그 옆의 **[업데이트]**는 설치할 수 있을 때만 켜진다.

### 4-2. 언제 받나

- 새 `seq`가 보이면(그리고 단계적 배포, 곧 새 버전을 일부 사용자에게만 먼저 내보내는 방식의 대상이면, §5-4) 곧바로 백그라운드에서 받는다. PC이므로 데이터 요금제는 고려하지 않는다. 받기를 마치고 확인까지 끝나야 띠를 보인다. 웹 앱과 같다.

### 4-3. 언제 적용하나 (결정 5)

- 추천: **[업데이트]를 누를 때만.** 웹 앱과 같은 원칙이고(새 버전은 받아 두기만 하고, 누를 때 바꾼다), 사용자가 화면을 보고 있을 때 다시 시작되므로 놀라지 않는다.
- 보이는 곳:
  - 창 아래 띠: 웹 앱의 `#update-bar`를 그대로 쓴다. "새 버전이 있습니다 `0.2.0`" + [업데이트]. 문구는 `i18n/strings.json`에 이미 있다. 새 문구는 "업데이트하는 동안 잠시 닫혔다가 다시 열립니다", "이전 버전으로 돌아왔습니다", "업데이트 정보가 오래되었습니다", "내려받기 페이지 열기", "새 버전 자동 확인", "지금 확인" 정도다(네 언어로 추가).
  - 메뉴 줄 `#d-update`: 웹과 같다.
  - 트레이에만 있을 때: 새 버전마다 한 번 트레이 알림(기존 `tray_balloon`) "새 버전이 있습니다". 누르면 창이 열린다.
  - 띠 모양과 위치는 웹 앱의 띠와 같다. 데스크톱에 따로 디자인하지 않는다.
- 누르지 않으면 계속 옛 버전이 돈다. 더 새 버전이 나오면 그것을 받아 바꿔 둔다. 받아 둔 `.new`는 하나만 남긴다.

### 4-4. 누른 뒤

1. 오래 걸리는 작업이 있으면 띠가 "작업이 끝나면 업데이트합니다"로 바뀌고 기다린다. [지금 업데이트]를 다시 누르면 작업을 취소한다. 취소할 수 있는 것만 취소한다.
2. 화면에 "업데이트하는 중…"을 보이고 §3 방식 B의 2~5단계를 한다. 사용자 눈에는 창이 1~3초 닫혔다가 같은 자리, 같은 라이브러리로 다시 열린다.
3. 새 버전이 열리면 띠 대신 한 번 "0.2.0으로 업데이트했습니다" 알림을 보인다. 업데이트 노트가 있으면 [바뀐 점] 링크를 함께 보인다.

### 4-5. 실패와 중단

| 상황 | 결과 |
|---|---|
| 매니페스트를 못 받음(오프라인, 호스팅 장애) | 조용히 다음 주기에 다시. 설정에 "마지막 확인: 실패(시각)" |
| 서명이 틀림, `seq`가 작음, 폐기된 키 | 받지 않음. 설정에 "업데이트 정보를 확인하지 못했습니다". 같은 매니페스트로 다시 시도하지 않음 |
| exe 해시나 크기가 다름 | `.new`를 지우고 다음 주기에 다시. 3번 연속이면 그 `seq`를 하루 쉼 |
| 폴더에 쓸 수 없음, 디스크 부족 | 받지 않고 [내려받기 페이지 열기] |
| 이름 바꾸기 실패(다른 프로그램이 파일을 잡음 등) | 아무것도 바꾸지 않고 옛 버전으로 계속. "업데이트하지 못했습니다. 다시 시도" |
| 새 버전이 90초 안에 정상 신호를 못 냄, 또는 죽음 | 감시자가 옛 exe로 되돌리고 띄움. 그 `seq`는 "실패"로 적어 자동으로 다시 받지 않음 |
| 감시자까지 죽음, 전원 꺼짐 | 다음 실행 때 `update-state.json`을 보고 정리. `gleanash.exe`가 없는 최악의 경우는 §3 B의 사용자 안내 |
| 업데이트 중 강제 종료 | 데이터는 잃지 않음(ARCHITECTURE §10). 기기 id만 바뀔 수 있음 |

### 4-6. 빌드 번호 표시

- 데스크톱 설정 아래에는 웹 빌드 번호(`0.1.0-<지문>`)와 함께 데스크톱 버전과 순번이 보인다: `Gleanash 0.2.0 (12) · 웹 0.2.0-ab12cd34ef56`. 소유자는 이 번호를 올린 매니페스트와 비교할 수 있다.
- 업데이트 상태 줄: "최신 버전입니다 · 마지막 확인 12-05 16:40" 또는 위 표의 상태.

---

## 5. 릴리스 절차 (소유자 쪽)

### 5-1. 순서

1. **빌드:** `.\packaging\build-release.ps1 -Relay … -WebOrigin … -Seq 12 -UpdateUrl https://dl.example.com/windows/stable.json -Notes notes\0.2.0.md -Rollout 10`. 버전은 루트 `Cargo.toml`의 `version`(앱이 `Hello`로 보고하는 `CARGO_PKG_VERSION`과 같은 값), 순번은 `-Seq`(exe에 `GLEANASH_RELEASE_SEQ`로 들어감), 매니페스트 주소는 `-UpdateUrl`(`GLEANASH_UPDATE_URL`). 둘은 함께 주거나 함께 생략한다(생략하면 업데이트 없는 빌드이고 경고 하나). 스크립트는 앞 릴리스의 `seq`보다 작거나 같으면 멈추고(`dist\windows\last-seq.txt`, 성공하면 갱신), 주소의 호스트가 `packaging/update-keys.json`의 `hosts`에 없거나 키가 비어 있으면 경고한다. 작업 트리에 커밋 안 된(또는 추적 안 되는) 파일이 있으면 멈추고, cargo는 `--locked`로 돌린다. 그러니 노트 파일은 커밋하거나 저장소 밖에 둔다. 만든 exe에 `GLEANASH_TEST_` 문자열이 있으면(테스트 훅이 들어간 빌드) 멈춘다.
2. **매니페스트 만들기:** 스크립트가 `dist\windows\release\stable.json.unsigned`와 `gleanash-0.2.0-12.exe`(`dist\windows\gleanash.exe`의 사본)를 만든다. exe 주소는 `-UpdateUrl`의 폴더 + `0.2.0-12/gleanash.exe`다. 이 폴더에는 이번 릴리스의 파일만 남긴다(서명 도구가 매니페스트 옆의 exe를 하나로 찾는다).
3. **서명:** USB의 키로 `tools\release-sign.exe sign --key E:\gleanash-update-k1.key dist\windows\release\stable.json.unsigned` → 비밀번호 입력 → `stable.json`. 서명 도구는 서명한 뒤 공개 키로 다시 확인하고, exe 해시도 다시 잰다.
4. **올리기:** 먼저 exe, 그다음 매니페스트(순서가 바뀌면 앱이 없는 파일을 받으려 한다). R2라면:
   `npx wrangler r2 object put gleanash-updates/windows/0.2.0-12/gleanash.exe --file dist\windows\release\gleanash-0.2.0-12.exe --remote`
   `npx wrangler r2 object put gleanash-updates/windows/stable.json --file dist\windows\release\stable.json --cache-control "no-cache" --remote`
   `--remote`가 없으면 wrangler 4는 로컬 시뮬레이션 저장소에 올려서 명령은 "Upload complete."로 성공하지만(4.169.1에서 확인: "Resource location: local", 없는 버킷 이름에도 성공) 공개 주소에는 파일이 없다(앱의 확인은 404를 "마지막 확인: 실패"로 보인다). 올린 뒤 반드시 `curl.exe -sI https://<도메인>/windows/stable.json`이 200인지 본다.
   스크립트는 명령을 보여 주기만 하고 직접 올리지 않는다(지금 규칙과 같음).
   **웹사이트 내려받기 링크용 고정 주소(5-1a):** 같은 exe를 매니페스트 폴더의 고정 이름으로도 올린다. 순서는 버전 붙은 exe → 고정 이름 사본 → 매니페스트다.
   `npx wrangler r2 object put gleanash-updates/windows/gleanash.exe --file dist\windows\release\gleanash-0.2.0-12.exe --cache-control "no-cache" --content-disposition "attachment; filename=gleanash.exe" --remote`
   그러면 사이트 링크 `https://<도메인>/windows/gleanash.exe`는 릴리스마다 바꾸지 않아도 최신 exe를 준다. 이 사본은 앱의 자동 업데이트 경로와 무관하다(앱은 서명된 매니페스트가 가리키는 버전 붙은 주소만 받는다). 사본의 바이트는 매니페스트가 해시한 exe와 같아야 하므로 같은 `gleanash-<버전>-<seq>.exe`를 올린다. `no-cache`가 없으면 Cloudflare 캐시 때문에 한동안 옛 exe가 내려갈 수 있다. 단계적 배포 중(`rollout` < 100)에는 올리지 않는다: 신규 설치자에게는 `rollout`이 100이 된 뒤의 검증된 빌드를 준다. 스크립트는 `-Rollout 100`이면 2단계에, 아니면 4단계(100으로 올릴 때)에 이 줄을 찍는다.
5. **확인:** `gleanash.exe --check-update https://<도메인>/windows/stable.json`이 공개 주소에서 받아 서명과 해시를 확인하고 결과를 찍는다. 자기 PC 앱에서 [지금 확인]을 누른다.
6. **단계적 배포:** 처음에는 `-Rollout 10`으로 올리고 하루 본 뒤 `100`으로 다시 서명해 올린다(§5-4). 다시 만들 때는 스크립트를 다시 돌리지 않고(같은 `seq`라 멈춘다) `release-sign manifest … --rollout 100`을 직접 돌려 같은 exe로 매니페스트만 새로 만든다. 스크립트가 끝에 이 명령을 찍어 준다. 새 매니페스트의 `issued`는 앞 것보다 늦어야 한다(§5-2 재전송 방지).

### 5-2. 매니페스트

```json
{
  "format": 1,
  "channel": "stable",
  "platform": "windows-x86_64",
  "seq": 12,
  "version": "0.2.0",
  "issued": "2026-12-20T09:00:00Z",
  "url": "https://dl.example.com/windows/0.2.0-12/gleanash.exe",
  "size": 21000000,
  "sha256": "…",
  "rollout": 10,
  "revoke": [],
  "notes": { "ko": "…", "en": "…", "ja": "…", "zh": "…" }
}
```

올리는 파일 `stable.json`은 `{"payload": "<위 JSON의 base64>", "sigs": [{"key": "K1", "sig": "<base64>"}]}`다. 앱은 `payload` 바이트를 그대로 검증하고, 검증한 뒤에만 JSON으로 읽는다. `url`의 호스트는 앱에 넣은 허용 호스트 목록과 맞아야 한다(서명이 있으니 필수는 아니지만 실수를 막는다).

**형식(`update/`):**

- 서명 대상은 `b"gleanash-update-v1\0" || payload 바이트`이고, 서명은 `pqc/`의 순수 ML-DSA-87(FIPS 204, 컨텍스트 빈 값)이다. 공개 키 2592바이트, 서명 4627바이트(base64로 각각 약 3.5 KB, 6.2 KB). `stable.json`은 서명 하나일 때 약 6.8 KB, 둘이면 약 13 KB다. 파일 128 KiB, payload 32 KiB, 서명 8개를 넘으면 거절한다.
- 필드: 위 예시에 `min_seq`(선택, 정수, `seq` 이하)가 더해진다. `notes`는 언어 코드(`ko`, `en`, `ja`, `zh`)별 문자열이고, 언어 표시가 없는 글은 `default`에 들어간다(UI는 현재 언어, `en`, `default` 순으로 쓴다). `issued`는 `YYYY-MM-DDTHH:MM:SSZ` 한 가지 꼴만 받는다. `sha256`은 소문자 16진 64자, `rollout`은 0~100, `format`은 1. 모르는 필드는 무시한다.
- 서명하는 `payload`는 `serde_json::to_vec_pretty`가 쓴 바이트 그대로다. 앱은 다시 만들지 않고 받은 바이트를 검증한다.
- **서명이 인정되는 조건:** 신뢰 키 목록에 있고, `update-state.json`의 폐기 목록에 없고, **그 매니페스트 자신의 `revoke`에도 없는** 키의 유효한 서명이 하나 이상. 키는 자기 폐기를 보증할 수 없다(K1만 서명한 `revoke: ["K1"]`은 거절). K1+K2 둘 다 서명하고 둘 다 폐기하는 매니페스트도 거절한다.
- **신뢰 키와 허용 호스트:** `packaging/update-keys.json` — `{"format": 1, "keys": [{"name": "K1", "public": "<base64>"}, {"name": "K2", "public": "<base64>", "role": "reserve"}], "hosts": ["dl.example.com"]}`. `role`은 `"primary"`(생략하면 이것) 또는 `"reserve"`이고, 다른 값이면 파일 전체를 거절한다. 공개 정보라 저장소에 커밋하고 앱에 `include_str!`로 넣는다. 키 이름은 다시 쓰지 않는다(폐기된 이름은 계속 폐기). 키나 호스트가 하나도 없으면 `updates_configured()`가 false이고 앱은 "업데이트 꺼짐"으로 아무것도 묻지 않는다. 지금 목록에는 K1(primary) 하나와 호스트 `dl-gleanash.ninthcellstudio.com`이 있다. 예비 키 K2(reserve)는 목록에 없으므로, `release-sign keygen --role reserve`로 만들어 넣기 전에는 §1-2의 K2 복구 경로가 없다. 개인 키는 각각 다른 USB의 비밀번호로 싼 파일에만 둔다.
- **개인 키 파일:** `release-sign keygen`이 만든다. JSON `{"format": 2, "kind": "gleanash-update-key", "name": "K1", "public": "<base64>", "kdf": {"alg": "pbkdf2-hmac-sha384+hkdf-sha384", "salt": "<base64>", "iter": 600000}, "sealed": "<base64>"}`. 32바이트 개인 키(ML-DSA-87 시드)를 라이브러리 키 링과 같은 방식(`gleanash-ident`의 `kek`, AES-256-GCM)으로 비밀번호에 싸고, 이름과 공개 키를 추가 인증 데이터에 넣어 파일을 고치면 열리지 않는다. 있는 파일은 덮어쓰지 않는다. 비밀번호는 12자 이상. 형식 1(복합 키) 파일은 거절한다.
- **도구:** `release-sign keygen | manifest | sign | verify`(머리말 주석 `tools/release-sign/src/main.rs`에 사용법). `manifest`는 `--exe`의 SHA-256·크기를 재어 서명 없는 파일 `{"payload": …, "sigs": []}`을 쓴다. `sign`은 비밀번호를 stdin에서 받고(`--password-env`는 테스트용), 서명 뒤 공개 키로 다시 검증하고, exe 해시도 다시 잰다(`--exe` 또는 같은 폴더의 exe 하나). 이미 서명된 파일에 다시 `sign`하면 `sigs`에 더한다(K1 다음 K2). `--revoke`로 자기 키를 폐기하는 서명은 거절한다.
- **앱 쪽 순서(U3):** `updates_configured()`로 켜졌는지 보고 → `verify_signed`(서명, 플랫폼, 채널; `seq`가 같아도 `issued`와 `revoke`를 읽을 수 있다) → `State::apply_revocations`(신뢰 목록의 primary 이름만 남은 `Signed::revoke`를 저장; 늘었으면 받아 둔 파일을 버림), `State::note_seen`(본 가장 새 (`seq`, `issued`)를 올림; reserve 서명이면 덮어씀), `is_frozen` → `verify`(`seq`, 재전송, 호스트 규칙까지) → `State::in_rollout` → 받은 뒤 exe의 SHA-256과 크기.
- **reserve 키:** 매니페스트의 `revoke`에 reserve 키 이름이 있으면 그 항목만 무시한다(매니페스트 나머지와 서명은 그대로 인정). 그 키의 서명도 계속 인정하고, `update-state.json`의 `revoked`에 reserve 키 이름이 (손으로든 옛 파일에서든) 있어도 무시한다. 폐기는 `Signed::revoke`에 남은 것(신뢰 목록의 primary 이름)만 상태에 저장된다. 신뢰 목록에 없는 이름의 폐기는 거절한다(그대로 저장하면 유출된 키가 나중에 쓸 이름(K3, K4…)을 미리 폐기할 수 있다).
- **재전송 방지:** `State`의 `seen_seq`/`seen_issued`(0이면 아직 없음)가 지금까지 본 가장 새 진짜 매니페스트다. `verify`는 `seq`가 그보다 작거나, 같은 `seq`인데 `issued`가 더 이르면 `stale_replay`(`Reject::StaleReplay`)로 거절한다. 같은 매니페스트를 다시 받는 것과 `issued`가 같거나 늦은 같은 `seq`는 받는다. 더 큰 `seq`는 `issued`와 무관하게 받는다(소유자 시계가 틀려도 앱이 영구히 잠기지 않게). 거절된 매니페스트는 기록을 되돌리지 못한다. 순서는 `not_newer`(자기·받아들인 `seq` 이하)가 먼저고 `stale_replay`가 다음이다.
- **reserve 서명이 번호 기록을 덮음:** `Signed::reserve`(인정된 서명 가운데 reserve 키가 있음)인 매니페스트의 재전송 판정은 `reserve_seq`/`reserve_issued`(reserve 서명 매니페스트만 올림)와만 비교한다. 거절이 아니면 `seen_seq`/`seen_issued`를 **뒤로라도** 이 매니페스트 값으로 바꾸고, `max_seq`가 이 `seq`보다 크면 `seq - 1`로 내린다. 데스크톱은 받아 둔 파일의 번호가 더 크거나, 번호가 같은데 해시가 다르면 버린다. 큰 `seq`의 점프를 막거나 미래 `issued`를 거절하는 방식을 택하지 않은 이유: 점프 제한은 조금씩 올려 넘을 수 있고 복구 릴리스의 번호도 묶으며, 미래 시각 거절은 사용자 PC 시계가 늦으면 정상 업데이트까지 막는다.
- **소유자가 알아 둘 것:** 같은 `seq`를 다시 서명할 때(`rollout` 단계 올리기 등) 새 `issued`는 앞 것 이상이어야 한다. `release-sign manifest`는 지금 시각을 쓰므로 보통 문제없다. 시계가 크게 앞선 채로 서명한 매니페스트가 앱에 한 번 보였다면, 같은 `seq`의 이후 매니페스트는 그 시각을 지나서야 받아들여진다. 그럴 때는 `seq`를 올려 새로 낸다. K2는 평소 릴리스 서명에 쓰지 않는다(§1-2).
- **남은 한계:** K1과 K2가 모두 유출되면 공격자가 새 키를 넣은 exe를 내밀 수 있다(§1-2 "K2도 유출"). 호스트가 폐기 목록이 든 매니페스트를 숨기는 것도 막지 못한다(§1-2). reserve 키는 폐기할 수 없으므로, K2를 바꾸려면 새 키를 넣은 앱 버전을 K1 또는 K2로 서명해 내야 한다.

### 5-3. `build-release.ps1`의 릴리스 단계

- 매개변수: `-Seq <정수>`, `-UpdateUrl <https://…/windows/stable.json>`, `-Notes <md 파일>`, `-Channel stable`(기본), `-Rollout <0-100>`(기본 100; 새 릴리스는 10을 권하며 스크립트가 끝에 적는다). `-Seq`와 `-UpdateUrl`은 함께 주거나 함께 생략한다. 하나만 있거나, 없는데 `-Notes`·`-Channel`·`-Rollout`을 주면 멈춘다.
- `GLEANASH_RELEASE_SEQ`, `GLEANASH_UPDATE_URL`(매니페스트 주소)을 환경 변수로 넣어 빌드하고(셸에서 물려받은 값은 쓰지 않는다), 주소가 exe 안에 들어갔는지 확인한다(`-Relay`와 같은 방식. 번호는 숫자 문자열이라 exe에서 찾을 수 없어 확인하지 않는다). 앱은 두 값을 `option_env!`로 읽는다(`src/update.rs`).
- `cargo build --release -p release-sign`으로 도구를 만들고 `release-sign manifest`로 `dist\windows\release\`에 버전 붙은 exe와 `stable.json.unsigned`(주소의 마지막 이름 + `.unsigned`)를 만든다. `BUILD-INFO.txt`에 `seq`, 매니페스트 주소, exe 주소, 서명 전 매니페스트의 SHA-256을 더한다. `last-seq.txt`는 모든 것이 성공한 뒤 마지막에 갱신한다.
- "다음에 할 일"에 서명(`release-sign sign --key <USB 경로>…`), 올리기(`npx wrangler r2 object put` 두 줄: exe 먼저, 매니페스트 나중에 `--cache-control "no-cache"`), 확인 명령, `rollout`을 올릴 때의 명령을 찍는다.
- 서명 키는 스크립트가 다루지 않는다. 서명은 별도 도구로, 소유자가 직접 한다. 올리지도 않는다.

### 5-4. 단계적 배포와 철회

- **단계적 배포:** 앱은 처음 실행할 때 프로필에 무작위 값 하나를 만든다. 밖으로 보내지 않는다. `hash(무작위 값, seq) mod 100 < rollout`이면 받는다. `rollout`을 10 → 50 → 100으로 올릴 때마다 다시 서명해 올린다.
- **멈추기:** 문제가 보이면 `rollout: 0`으로 다시 서명해 올린다. 아직 안 받은 앱은 멈춘다. 이미 받아 둔 앱은 다음 확인 때 `rollout: 0`을 보고 `.new`를 지운다. 이미 적용한 앱은 그대로다.
- **되돌리기(철회):** 다운그레이드는 번호 규칙이 막으므로 **앞으로 나아가며 되돌린다.** 옛 커밋을 `-Seq 13`으로 다시 빌드해 낸다. 데이터 형식이 바뀐 릴리스였다면 옛 코드가 새 형식을 읽을 수 있는지 먼저 확인한다. 형식 변경은 지금처럼 "추가는 호환"(`DESKTOP_IPC.md` §10) 규칙을 지킨다.
- **최소 버전:** 필요하면 `min_seq`를 둔다. 이보다 오래된 앱은 [업데이트]를 강하게 권한다(띠를 닫을 수 없게). 강제로 적용하지는 않는다.

---

## 6. 하위 작업

순서: U1 → (U2, U3 동시) → U4 → U5 → U6. U7은 사람이 한다. C1(알림만)을 먼저 내고 싶으면 U1 → U2 → U3 → U5의 "내려받기 페이지 열기" 부분만으로 끊어 낼 수 있다.

| | 할 일 | 건드릴 파일 | 확인 |
|---|---|---|---|
| U1 | 매니페스트 형식, 서명·검증, 번호 규칙, 폐기 목록. 서명 도구(`release-sign`: 키 만들기, 서명, 확인; 비밀번호로 키 암호화). 고정 벡터 테스트. exe 크기 측정 | 새 크레이트 `update/`, `tools/release-sign/`, 루트 `Cargo.toml` | 단위 테스트: 틀린 서명, 작은 `seq`, 폐기 키, 다른 플랫폼, 바이트 하나 바꾼 payload를 모두 거절 |
| U2 | `build-release.ps1`: `-Seq`, `-UpdateUrl`, `-Notes`, 버전 붙은 exe, `stable.json.unsigned`, 다음 할 일 출력. 겸해서 reserve 키 규칙과 같은 `seq` 재전송 방지(`update/`) | `packaging/build-release.ps1`, `update/`, `tools/release-sign/`. (seq·주소를 굽는 `option_env!`와 `rerun-if-env-changed`는 U3) | 빌드 PC에서 스크립트 실행, 결과 파일 확인 |
| U3 | 확인과 받기: 주기, 매니페스트 검증, `.new` 받기와 해시 확인, 단계적 배포, `update-state.json`. 명령 `update_status`, `update_check`, 이벤트 `update` | `src/update.rs`(새), `src/control.rs`, `docs/DESKTOP_IPC.md` §5·§11 | 로컬 HTTP 서버로 통합 테스트(정상, 틀린 서명, 끊긴 받기, 쓸 수 없는 폴더) |
| U4 | 바꿔 끼우기와 감시자: `--update-watch`, `--after-update`, 단일 인스턴스보다 앞선 인자 처리, 정상 신호, 되돌리기, 시작 때 정리. MOTW 실측 | `desktop-tauri/src/main.rs`, `lib.rs`, `app.rs`, 새 `src/update_swap.rs` | 임시 폴더의 exe 사본과 `GLEANASH_APPDATA`로 e2e: 정상 교체, 새 exe가 바로 죽을 때 되돌림, 실행 중 이름 바꾸기, `Zone.Identifier` 유무. Run 항목은 `GleanashTest-*`만 |
| U5 | UI: 띠와 메뉴 줄을 데스크톱에서도, 트레이 알림, 설정의 "새 버전 자동 확인"·[지금 확인]·상태 줄, 버전·순번 표시, 새 문구 네 언어 | `web/js/1g-tauri.js`, `web/js/7-desktop.js`, `web/js/5c-install.js`(띠 함수 공유), `i18n/strings.json`, `desktop-tauri/src/app.rs`(트레이 알림) | `web/tests/desktop_e2e.mjs`에 업데이트 띠 단계 추가 |
| U6 | 문서: 소유자의 배포 안내(릴리스 절차, §1-1의 보안 전제와 호스팅이 보는 것, `gleanash.exe.old` 복구 안내); `desktop-tauri/README.md` "Upgrading an existing installation"; 사용자 안내에 Smart App Control 한 줄 | 문서만 | 문서 검토 |
| U7 | (사람) 업데이트 키 K1·K2 만들고 보관, R2 버킷과 도메인 연결(또는 GitHub 공개 저장소), 첫 매니페스트 올리기 | 없음 | U3의 `--check-update`로 공개 주소 확인 |

---

## 7. 결정 목록

결정마다 선택지와 추천, 그 이유를 적는다.

1. **업데이트 방식**
   - a. 방식 B: 포터블 유지 + 직접 바꿔 끼우기 → 사용자 이전 없음, 실패하면 저절로 되돌림, 구현 중간.
   - b. 방식 A: Tauri 업데이터 + NSIS 사용자별 설치본 → 빌드 체인과 배포 형태가 바뀌고, 기존 사용자는 한 번 손으로 옮김.
   - c. C1만: 알림 + 내려받기 페이지 → 가장 작지만 사용자가 손으로 바꾸고 SmartScreen 경고가 매번 뜰 수 있음.
   - **추천 a.** 지금 배포 형태와 Run 항목을 그대로 두고 되돌리기까지 우리가 쥔다. 일정이 급하면 c를 먼저 내고 a로 넓힌다.
2. **호스팅**
   - a. R2 + 내 도메인 → 0원(1만 대까지), Cloudflare에 도메인 필요.
   - b. 공개 GitHub 저장소 Releases → 0원, 도메인 불필요, 저장소 하나 더 관리.
   - c. Pages/Workers 정적 파일 → 파일 하나 25 MiB 한도, 웹 앱 배포와 엉킴.
   - **추천 a**(도메인이 있으면). 없으면 b. 서명이 있으니 어느 쪽이든 보안은 같다. 나중에 둘 다 올려 미러로 써도 된다(앱은 주소 두 개를 차례로 시도).
3. **서명 방식**
   - a. 프로젝트의 ML-DSA-87 서명(`pqc/`) → 새 의존성 없음, 양자 내성, 서명 도구를 직접 만듦(U1).
   - b. Ed25519(minisign 호환) → 도구가 이미 있음(minisign), 양자 내성 아님.
   - **추천 a.** 업데이트 키는 수년 쓰는 키라 앱의 다른 서명과 같은 수준이 맞고, 코드가 이미 있다. 방식 A를 고르면 Tauri 형식으로 정해진다.
4. **키 개수와 보관**
   - a. K1 + 예비 K2, 둘 다 비밀번호로 암호화해 서로 다른 오프라인 매체에 → 하나를 잃어도 자동 업데이트가 이어짐.
   - b. K1 하나 → 단순하지만 잃으면 모든 사용자가 손으로 한 번 바꿔야 함.
   - **추천 a.**
5. **적용 시점**
   - a. [업데이트]를 누를 때만 → 웹 앱과 같고, 사용자가 보지 않을 때 다시 시작되지 않음. 안 누르는 사용자는 옛 버전에 남음.
   - b. 받아 두고 다음 시작 때 자동 → 사용자는 몰라도 됨. 시작이 조금 늦어지고, 사용자가 확인할 기회가 없음.
   - c. a + 트레이에서 끝낼 때 자동 적용 → 중간.
   - **추천 a.** 웹 앱의 "누를 때만 적용" 원칙을 데스크톱에도 지킨다. 트레이 알림과 `min_seq`로 오래된 버전을 줄인다.
6. **확인 주기**
   - a. 시작 1~3분 뒤 + 6시간마다 + 창을 다시 열 때(1시간 지났으면).
   - b. 하루 한 번.
   - **추천 a.** 매니페스트는 몇 KB이고 읽기 무료 한도의 12%(1만 대 기준)다.
7. **동결 알림**
   - a. `issued` + 180일 지나면 설정에 경고(소유자는 90일마다 다시 서명) → 숨겨진 업데이트를 알아챔, 소유자는 분기마다 한 번 서명.
   - b. 넣지 않음 → 소유자 일이 줄지만 동결을 알 수 없음.
   - **추천 a.**
8. **단계적 배포**
   - a. `rollout` 비율 + `rollout: 0`으로 멈추기 → 문제 버전이 모두에게 가기 전에 멈춤.
   - b. 없음, 올리면 모두 → 단순.
   - **추천 a.** 코드는 몇 줄이고 소유자는 매니페스트를 두 번 서명하면 된다.
9. **"새 버전 자동 확인" 설정**
   - a. 설정에 켜고 끄는 스위치(기본 켬) + [지금 확인].
   - b. 설정 없음(항상 확인).
   - **추천 a.** 네트워크를 쓰는 기능이라 끌 수 있어야 한다. 끄면 IP·시각도 호스팅에 가지 않는다.

---

## 출처 (모두 2026-12-05 확인)

- Tauri updater: https://v2.tauri.app/plugin/updater/ (Windows 설치본 재사용, 설치 단계에서 앱 종료, installMode, 서명 필수와 키 분실 경고, 정적 JSON 형식, 기본 버전 비교와 `version_comparator`, 운영 TLS 강제)
- Tauri Windows 설치본: https://v2.tauri.app/distribute/windows-installer/ (NSIS 기본 현재 사용자 설치, `%LOCALAPPDATA%`, perMachine·both는 관리자 권한)
- Tauri CLI signer: https://v2.tauri.app/reference/cli/ (키 생성과 비밀번호; 알고리즘 이름은 없음)
- tauri-plugin-updater API: https://docs.rs/tauri-plugin-updater/latest/tauri_plugin_updater/ (`OnBeforeExit`, `VersionComparator`)
- R2 요금: https://developers.cloudflare.com/r2/pricing/
- R2 한도와 r2.dev: https://developers.cloudflare.com/r2/platform/limits/
- Pages 한도: https://developers.cloudflare.com/pages/platform/limits/
- Workers 정적 파일 한도: https://developers.cloudflare.com/workers/platform/limits/ ("Individual file size 25 MiB")
- GitHub Releases: https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases (파일 2 GiB 미만, 릴리스당 1,000개, 총 크기·대역폭 제한 없음)
- GitHub 릴리스 파일 API: https://docs.github.com/en/rest/releases/assets (비공개 저장소의 인증 요구는 명시 없음)
- SmartScreen: https://learn.microsoft.com/en-us/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-smartscreen/
- Zone.Identifier 스트림: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/6e3f7352-d11c-4d76-8c39-2516a9df36e8
- Smart App Control: https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview , https://support.microsoft.com/en-us/topic/what-is-smart-app-control-285ea03d-fa88-4d56-882e-6698afdb7003
- MoveFileEx: https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw (`MOVEFILE_DELAY_UNTIL_REBOOT`은 관리자만)
