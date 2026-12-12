# Kind `m`의 커지기만 하는 join과 키 세대 (`KindM.lean`, `KeyEpochs.lean`)

`README.md` §9의 남은 줄 "R1: kind `m`의 커지기만 하는 join … 키 세대의 묶음(K1·K2) | 아직 모델 밖"을 다룬다.

## 1. Kind `m` (`KindM.lean`)

코드(`core/src/store.rs`): 구성원 기록(kind `m`)과 볼트 기록(`v`)은 쓰기 한 번(`write_once`: 레코드가 있으면 put도 delete도 `Immutable`), 구성원 기록은 커지기만 한다(`join`·`apply_delta_owned`의 `grow`: 들고 있는 버전을 버리지 않음). `Store.lean`의 `merge`는 모든 레코드에 같은 규칙(보낸 쪽 벡터가 덮고 보내지 않은 버전은 버림)이다.

| 정리 | 내용 |
|---|---|
| `gmerge` | 코드의 join: `once` 레코드는 들고 있는 버전을 버리지 않는다 |
| `greach_reach` | **정직한 실행에서 코드의 저장소 = 모델.** `Honest`(어떤 쓰기도 `once` 레코드의 쓰기를 대체하지 않음 = 모든 기기가 쓰기 한 번 규칙을 따름)이면 도달 가능한 상태에서 두 join이 같고(`gmerge_eq`, `live_sender`), 코드의 저장소(`GReach`)의 모든 상태가 `Store.Reach`다. 그래서 `Store.lean`·`UserProps.lean`·`Joint.lean`의 정리가 grow join에 그대로 |
| `once_kept`, `once_kept_steps` | **적대적 피어.** 피어가 무엇을 보내든(벡터, 버전, tomb, 레코드 집합, 수평선: "보고 대체했다"는 위조 포함) 들고 있는 구성원 기록의 버전은 그 레플리카의 어떤 걸음 뒤에도 남는다. 커밋은 코드의 쓰기 한 번 검사(그 레코드의 버전이 없을 때만 put, delete 거절)를 따른다 |
| `model_drops` | 모델의 join은 바로 그 경우(보낸 쪽 벡터가 덮고 보내지 않음) 그 버전을 버린다: grow 규칙이 `once_kept`를 참으로 만드는 것 |

모델의 커밋 검사는 코드보다 느슨하다(코드는 tomb만 있는 레코드도 거절): 정리는 그만큼 강하다. `Honest`는 정직한 기기가 코드를 따른다는 가정의 전역 형태다(이 기기의 커밋이 덮는 쓰기는 모두 grow로 들고 있으므로 "레코드가 있으면 거절"이 그것을 지킨다 — 코드 읽기).

## 2. 키 세대 (`KeyEpochs.lean`)

코드: `core/src/member/keychain.rs`(`unlock_plan`, 묶음 `{e, eid, …}`, `link.<id>`), `src/member.rs`(`open_with_password`, `follow`의 링크 채우기, `KeyRing`), `src/session.rs`(`change_password`, `adopt_bundle`), `carry.rs`(다시 적용에서 `link.*`와 경로 밖 기준의 `keys`를 뺌).

모델: 세대의 나무(`parent`), 세대마다 키 `DK`. 경로 = 시작 세대에서 지금 세대까지의 사슬(`Chain`). 묶음 = (비밀번호, 기준 세대, 기준까지의 키 고리). 링크 = `seal(DK (parent e), DK e)`(기호: 감싼 키로만 열림). `unlock` = `open_with_password`: 경로에서 기준의 첫 위치를 찾고(`split`), 비밀번호로 묶음을 열고, 그 뒤 경로의 링크를 차례로 마지막 키로 연다(`walk`).

| 정리 | 내용 |
|---|---|
| `unlock_ok` | **K1, 모든 세대.** 잘 갖춘 폴더(`Good`: 경로가 사슬, 링크가 정직하고 경로에 모두 있음, 묶음의 기준이 경로에 있고 그 앞까지의 고리를 감쌈)에서 묶음의 비밀번호는 정확히 경로 전체의 키를 준다 |
| `unlock_wrong` | 다른 비밀번호는 아무것도 열지 않는다 |
| `unlock_sound` | 링크가 일부 없어도, 열리면 그 결과는 맞는 키들이다 |
| `chain_unique`, `honest_wf` | 한 세대까지의 사슬은 하나뿐이다. 그래서 어느 가지의 정직한 기기가 쓴 묶음이든, 그 기준을 지나는 모든 경로에서 잘 갖췄다 |
| `issue_good`, `follow_child_good`, `chpw_good`, `adopt_good`, `follow_good`, `replay_kept_wf`, `chpw_honest` | 세대 교체 발행, 자식 세대 따라가기, 비밀번호 변경(기준 = 지금 세대, 고리 = 경로 전체), 정직한 묶음 채택(기준이 경로에 있을 때: 다시 적용 규칙이 통과시키는 것), 따라가기(기준이 새 경로에 있을 때)가 `Good`을 지킨다. K2(비밀번호 변경)가 세대를 넘어서도 잠기지 않는다 |
| `off_path_locked`, `Ex.after_follow` | **반례(K1의 창, 옛 규칙 `unlock`)**: 아래 |
| `unlockK_ok`, `unlockK_sound`, `unlockK_wrong`, `follow_opens`, `follow_crash_safe`, `Ex.after_follow_fixed` | **고친 규칙** `unlockK`(코드의 `unlock_plan` + `start`): 아래 "고친 것" |

`#print axioms`: `greach_reach`, `unlock_ok`, `unlock_sound`, `chain_unique`, `honest_wf`, `chpw_good`, `adopt_good`, `Ex.after_follow`는 `propext`, `Classical.choice`, `Quot.sound`(또는 그 부분집합). `once_kept_steps`, `model_drops`는 공리 없음.

### 찾은 것: 가지를 옮긴 뒤 채택 전까지 비밀번호로 열리지 않는다 (`VERIFY_FINDINGS` K1)

실행(`Ex`): 세대 0에서 기기 A와 B가 동시에 서로 다른 기기의 연결을 끊어 세대 1(가지 `a`)과 세대 1′(가지 `b`)이 생긴다. B가 가지 `b`에서 라이브러리 비밀번호를 바꾼다(`keys.json`의 기준 = `b`, `before_follow`). 가지 `a`가 서열에서 이겨 B가 따라온다: `follow`는 `keyring.json`의 경로를 `[0, a]`로 바꾸고 `keys.json`은 그대로 둔다. 이제 `unlock_plan`은 기준 `b`를 경로에서 찾지 못한다("base"): **B의 새 비밀번호로도 예전 비밀번호로도 폴더가 열리지 않는다**(`after_follow`). `adopt_bundle`이 기준 복제본의 라이브러리 기록에서 가지 `a`의 묶음을 가져와야 풀린다(그 뒤에는 `adopt_good`으로 성립).

영향: 그 창 안에서 앱 데이터(DPAPI가 기억한 고리)가 없으면(K1의 상황: 폴더와 비밀번호만) 열 수 없다. 가지 `a`의 구성원이 하나도 켜져 있지 않으면 창이 끝나지 않는다. 앱은 "이 기기의 열쇠가 이어지지 않습니다. 다른 기기에서 라이브러리 비밀번호를 다시 정해 주세요"를 보인다. 채택 뒤에는 B의 비밀번호 변경이 사라지고(가지 `a`의 비밀번호가 맞다) `adopt_bundle`의 알림은 "다른 기기에서 라이브러리 비밀번호를 바꿨습니다. 다음에 열 때는 새 비밀번호를 쓰세요"라고 하는데, 실제로는 B 쪽에서 보면 예전 비밀번호로 돌아간 것이다(코드 읽기). 재현 테스트(나중에 씀): `src/session_tests.rs` `k1_folder_and_password_open_after_a_branch_move`가 고치기 전 코드에서 두 비밀번호 모두 실패했다.

### 고친 규칙 (`VERIFY_FINDINGS` K1)

이긴 가지의 묶음은 새 세대의 키로 봉인된 기록에만 있어 따라가기와 함께 올 수 없다. 대신 **여는 규칙**이 다르다(`unlockK`): 기준이 경로에 있으면 그대로, 없으면 묶음의 고리 첫 키(세대 0의 DK: 정직한 묶음의 고리는 모두 뿌리에서 시작하고 뿌리는 하나다, `OneRoot`, `honest_take_one`)에서 경로의 고리를 모두 연다. 따라가기는 새 경로의 모든 고리를 적는다(`Present`).

| 정리 | 내용 |
|---|---|
| `unlockK_on` | 기준이 경로에 있으면 옛 규칙과 같다 |
| `unlockK_ok` | 정직한 묶음(`Honest`)은 고리가 모두 있는 어떤 사슬 경로에서든, 기준이 경로에 있든 떠난 가지에 있든, 비밀번호로 경로 전체의 키를 정확히 준다 |
| `unlockK_wrong`, `unlockK_sound` | 다른 비밀번호는 아무것도 열지 않고, 열리면 결과는 맞는 키들이다 |
| `follow_opens` | 따라간 뒤 창이 없다(`adopt_bundle`을 기다리지 않는다) |
| `follow_crash_safe` | 따라가기의 바꿈(옛 경로 → 고리를 늘린 새 경로, 옛 경로는 `prev` → 저장소 새로 만들기 → `prev` 지움)을 어디서 끊어도 디스크에 남을 수 있는 (경로, 고리)는 모두 그 묶음의 비밀번호로 열린다. 코드의 `KeyRing::settle`이 저장소의 세대에서 끝나는 경로를 고른다 |
| `Ex.after_follow_fixed` | 위 실행이 고친 규칙에서는 B의 비밀번호로 `[0, 1]`의 키를 준다 |

모델과 코드의 차이: 경로가 세대 하나뿐이면(`keyring.json`에 뒤 세대가 없음) 코드는 묶음의 고리를 그대로 돌려준다(전과 같음). 모델의 `unlockK`는 그 경우 첫 키만 준다. 기준이 경로에 있을 때 코드는 고리를 `start + 1`개로 자르는데 정직한 묶음에서는 그대로다.

## 남은 것

- 볼트 기록(`v`)도 `write_once`지만 grow가 아니다: 정직하지 않은 피어가 볼트 기록을 지울 수 있는지는 이번 범위 밖이다(V3 `vault_survives`는 정직한 실행).
- 키 세대 모델은 한 기기의 폴더다. 여러 기기와 라이브러리 기록의 병합(K2의 `KReach`)을 세대와 합친 모델은 없다: 묶음의 출처를 `Honest`(어떤 정직한 기기의 경로 위에서 쓰였음)로 요약했다.
- digest의 `e`(§9)는 여전히 모델 밖(엔진의 체크섬은 버전 집합의 아무 함수로 둔다).
