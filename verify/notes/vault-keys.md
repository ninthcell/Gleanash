# 잠긴 폴더(V1–V4)와 키(K1–K2)

`OBLIGATIONS.md`의 V1–V4, K1, K2를 모델링하고 증명한 것. 모델: `SyncModel/Tree.lean`, `Vault.lean`, `Keys.lean`. 연결 테스트: `core/tests/vault_model.rs`, `store/tests/library_folder.rs`.

암호화는 기호로 둔다. 버전은 키 id를 가진다(`none` = 라이브러리 키, `some k` = 볼트 레코드 `k`). 기기가 `k`로 봉인된 버전을 열 수 있다는 것은 "볼트 레코드 `k`를 가지고 있고 그때 설정된 비밀번호를 안다"는 것이다(`Vault.CanOpen`, 정의이고 공리가 아니다). 묶음은 "DK를 비밀번호 하나로 감싼 것"이고 그 비밀번호로만 열린다(`Keys.openBundle`).

## 결과

| 명제 | 결과 | 정리 |
|---|---|---|
| V1 | 증명됨 (`key_of` 기준). 더 강한 읽기는 **거짓**(반례 3개), 조건을 붙여 증명 | `shown_keys_open`, `lock_wins`, `sealed_sibling_hides`, `in_folder_of_add` / 반례 `two_locks_counterexample`, `nested_counterexample`, `cycle_unlocks_example` / 고친 명제 `shown_single_lock` |
| V2 | 증명됨. 단 §3.4의 "한 번에 끝난다"는 기기·상태마다만 참 | `fires_iff`, `reseal_quiet`, `merge_nil`, `reseal_bound`, `reseal_count_le` / 반례 `one_round_not_enough` |
| V3 | 증명됨 | `vault_held`, `vault_survives`, `old_password_opens`, `never_broken` |
| V4 | 증명됨 (폴더 수 무관) | `no_cycle`, `reaches_top`, `lifted_exists`, `lifted_unique`, `lifted_on_cycle`, `tree_top`, `tree_edge`, `tree_congr` |
| K1 | 증명됨 (모델) + 실제 저장소 테스트 | `open_same`, `unlock_same`, `open_rotates`, `open_keeps_id` |
| K2 | 증명됨. 충돌(크래시) 창은 있으나 잠기는 상태는 없음 | `no_lockout`, `adopt_latest`, `adopted_agree`, `opens_iff`, `others_keep`, `crash_window`, `wrong_order_reverts` |

### V4 폴더 나무 (`Tree.lean`)

| 정리 | 내용 |
|---|---|
| `tree_edge`, `tree_top` | 나무의 간선은 모두 저장된 `parent`이다. 맨 위에 오는 것은 부모가 없거나, 부모가 없는 폴더이거나, 순환 규칙으로 꺼낸 것뿐이다. |
| `lifted_on_cycle`, `lifted_exists`, `lifted_unique` | 순환마다 정확히 하나를 꺼낸다: `(parent 스탬프, id)`가 가장 큰 것. 순환 밖의 폴더는 꺼내지 않는다. |
| `no_cycle`, `reaches_top` | 결과에 순환이 없고, 모든 폴더에서 폴더 수 이하의 걸음으로 맨 위에 닿는다(그래서 `vault_of`의 루프가 끝난다). |
| `tree_congr` | 결과는 실효 부모와 스탬프만의 함수다. 방문 순서·기기와 무관하다. |

`tree`는 선언적 정의다(순환 = `eff`의 궤도로 돌아옴, 꺼냄 = 궤도에서 키가 최대). 코드의 순회(`Tree::build`)가 이것을 계산한다는 것은 증명하지 않았고 테스트한다: 폴더 5개 이하의 모든 부모 지도 × 스탬프 3가지, 6–40개 무작위 2만 개, 그리고 시뮬레이션의 모든 단계.

### V1 잠금이 이긴다 (`Vault.lean`)

`classify`는 `view`의 항목 처리와 `access` 그대로다. `keyOf`는 `Tree::key_of`(정렬된 소속 폴더마다 가장 가까운 잠긴 조상, 처음 찾은 것)다.

| 정리 | 내용 |
|---|---|
| `shown_keys_open` | 화면에 나온 항목은 모든 형제의 키와 계산된 키가 열려 있다. |
| `lock_wins` | 형제가 모두 DK여도, 합친 소속이 잠긴 폴더 아래이고 그 키가 열리지 않았으면 숨긴다. |
| `sealed_sibling_hides` | 열지 않은 키로 봉인된 형제가 하나라도 있으면 숨긴다(DK 형제가 있어도). |
| `in_folder_of_add` | 어느 형제가 폴더에 넣었고 그 뒤에 찍힌 빼기가 없으면 합친 소속에 있다. 어떤 형제가 어떤 키로 봉인됐는지와 무관하다. |

**더 강한 읽기("화면에 나온 항목은 위에 있는 모든 잠긴 폴더가 열려 있다")는 거짓이다.**

| 반례 | 실행 | 코드 경로 |
|---|---|---|
| `two_locks_counterexample` | 항목이 폴더 1(키 10)과 2(키 20)에 동시에 있다. 키 10만 연 기기에 보인다. 항목은 키 10으로만 봉인되므로 키 20만 아는 사람은 폴더 2를 열어도 못 본다. | `vault_of`가 id 순서로 첫 잠긴 폴더만 본다 |
| `nested_counterexample` | 폴더 2(키 20)가 폴더 1(키 10) 안에 있다. 2의 항목은 키 20만으로 보인다. | 가장 가까운 잠금만 본다 |
| `cycle_unlocks_example` | A가 폴더 2를 잠긴 폴더 1 안으로 옮기며 2의 항목을 키 10으로 봉인, 동시에 B가 1을 2 안으로 옮김. A의 스탬프가 크면 2가 맨 위로 꺼내지고 잠금 밖이 된다: 키 10을 가진 기기가 그 항목을 DK로 재봉인하고 모두에게 보인다(꺼냄 알림은 뜬다). | 순환 규칙 + `access`의 `Reseal { key: None }` |

버그가 아니라 규칙(§11 "잠긴 폴더 판정은 폴더 id 정렬 순서로", "가장 가까운 잠긴 조상")의 결과다. 다만 "잠금이 이긴다"는 폴더 하나 단위로는 성립하지 않는다. 고친 명제 `shown_single_lock`: 항목 위의 잠긴 폴더들이 모두 같은 키이면 강한 읽기가 성립한다. 설계에서 정할 것: 여러 잠긴 폴더에 동시에 넣는 것을 막거나, 항목을 모든 잠금의 키로 봉인하거나, 위 동작을 문서에 적는다.

잠금과 동시에 폴더 밖으로 옮긴 항목: 빼기가 더 늦게 찍혔으므로 합친 소속은 폴더 밖이다(`Merge.add_lost_only_to_later_remove`). 키를 가진 기기가 DK로 재봉인할 때까지 숨겨지고, 그 뒤 모두에게 보인다. 정책(늦은 쪽이 이긴다)대로다.

### V2 재봉인

| 정리 | 내용 |
|---|---|
| `fires_iff` | `Reseal`은 정확히 "모든 형제를 읽을 수 있고, 계산된 키가 열려 있고(또는 DK), 키가 다른 형제가 있을 때"다. |
| `reseal_quiet`, `merge_nil` | 결과(모든 형제가 계산된 키)는 다시 걸리지 않는다. 재봉인 평문은 합친 문서 그대로라 소속도, 같은 나무면 키도 그대로다(다른 형제와는 `merge_collapse`). |
| `one_round_not_enough` | 나무가 다른 두 기기가 서로 다른 키로 재봉인하면 합친 형제가 다시 걸린다. 설계의 "재봉인은 한 번에 끝난다"는 기기·상태마다만 참이다. |
| `reseal_bound`, `reseal_count_le` | 저장소 모델 위의 기기 여럿(커밋·delta·전체 대조·정리의 아무 순서): 재봉인은 그 기기에서 살아 있는 낡은 형제를 대체하고, 대체된 것은 그 기기에 돌아오지 않는다. 측도 `μ = Σ_기기 |그 기기가 아직 대체하지 않은 낡은 형제|`는 재봉인마다 1 이상 줄고 다른 걸음에서 늘지 않는다. 재봉인 수 ≤ `|기기| · |낡은 형제|`. |

전제(모델의 가정): 사용자 쓰기가 멈추고 모든 기기가 같은 상태가 된 뒤의 단계에서, 재봉인은 모두 같은 키를 쓴다(같은 폴더 버전 + 같은 합친 소속). 그래서 재봉인을 일으키는 형제는 단계 시작 때의 낡은 형제 집합 `S`에 있다. 그 전 단계(기기마다 아는 것이 다를 때)는 아는 것이 늘 때마다 같은 논증이 다시 적용된다(유한 번); Lean으로는 단계 하나만 증명했다.

코드의 가드: 데스크톱 `Session::refresh` → `reseal`은 `view.reseal`(= `fires_iff`)을 (id, 버전 dot 집합)마다 한 번만 시도하고, 커밋 때 버전 집합이 그대로인지, 키가 열려 있는지 확인한 뒤 합친 문서를 스탬프 없이 봉인한다. 웹 `reseal`은 같은 (id, dot) 가드를 두고 `merge.edit_items`를 빈 patch로 부른다(스탬프 없음, 키는 쓰는 순간의 나무로 `key_for`, `base` dot으로 조건부 커밋). 둘 다 모델과 맞는다. `refresh`의 3회 반복은 한 번의 refresh 안의 상한일 뿐, 남은 것은 다음 refresh(커밋 이벤트)에서 이어진다.

### V3 영영 못 여는 항목은 없다

| 정리 | 내용 |
|---|---|
| `vault_held` | 볼트 레코드(한 번 쓰고 대체·삭제 없음, id는 새것)는 그것을 본 모든 레플리카에 있다. |
| `vault_survives` | 어떤 실행에서든(잠금 설정·변경·해제·폴더 삭제와 다른 기기의 쓰기가 어떻게 겹쳐도) `k`로 봉인된 버전을 가진 레플리카는 볼트 레코드 `k`를 가진다. |
| `old_password_opens` | 그래서 `k`를 만들 때의 비밀번호를 아는 사람은 그 버전을 연다. |
| `never_broken` | 그런 항목은 `broken`이 되지 않는다: 숨김 / 예전 비밀번호 필요 / 보임. |

가정(`VaultRules`): 볼트 레코드는 put 하나뿐(`Error::Immutable`, 새 id), `k`로 봉인하는 쓰기는 볼트 레코드 `k`를 본 뒤에만(`Error::UnknownKey`; 같은 커밋이면 볼트가 먼저 — `lock_folder`·웹 `edit_folders` 모두 그 순서). 보조 정리 `Reach.not_self`(어떤 쓰기도 자기 자신을 보지 않았다)는 `Store.lean`의 `Reach`에서 증명했다.

### K1 폴더와 비밀번호면 충분하다

| 정리 | 내용 |
|---|---|
| `open_same`, `unlock_same` | 앱 데이터에 무엇이 있든(없어도) 열린 저장소 상태·`keys.json`·blob은 폴더의 것이고, 비밀번호는 같은 DK를 준다. |
| `open_rotates`, `open_keeps_id` | 앱 데이터가 정하는 것은 device id뿐: 표식이 없거나 맞지 않으면 교체, 맞으면 유지. 교체는 버전·벡터를 바꾸지 않는다(`Replica::rotate`). |

앱 데이터 없이 잃는 것(정확히): ① device id(새 id로 교체; 기기 목록에서 `ensure_device`가 옛 항목을 새 id로 옮긴다) ② 기억해 둔 키(DPAPI, `keys/<hash>.bin`): 비밀번호를 다시 묻는다 ③ 라이브러리의 릴레이 주소(`sync/<hash>.json`의 `relay`): 페어링으로 받은 다른 릴레이를 쓰던 라이브러리는 설정의 기본 릴레이로 돌아가므로, 그 릴레이가 다르면 다시 설정할 때까지 동기화되지 않는다 ④ 전송 instance id(새로 만든다) ⑤ `SyncState`(`safe_v`, `acked`, `unverified`): 캐시 기기가 "보관 기기가 확인한 원본" 기록을 잊으므로 원본을 지우지 않고 다시 확인받을 때까지 가진다(안전한 쪽). 데이터는 잃지 않는다.

### K2 비밀번호 변경

| 정리 | 내용 |
|---|---|
| `no_lockout` | 도달 가능한 모든 상태에서 모든 기기의 `keys.json`은 DK를 감싸고, 어떤 사용자가 설정한 비밀번호로 열린다. |
| `adopt_latest` | 채택하면 형제 중 스탬프가 가장 늦은 변경의 묶음을 갖는다(`Merge.shown_is_latest`의 한 경우). |
| `adopted_agree`, `opens_iff` | 가장 늦은 변경을 가진 형제 집합에서 채택한 기기들은 같은 묶음을 가지고, 그 비밀번호 하나만 연다. |
| `others_keep` | 기기의 묶음은 그 기기의 걸음으로만 바뀐다: 변경 동안 꺼져 있던 기기는 채택 전까지 옛 비밀번호로 연다. |
| `crash_window` | `change_password`는 레코드 커밋 → `replace_keys` 순서다. 그 사이에 꺼지면 다시 열 때 **옛 비밀번호만** 통한다(새 비밀번호는 "틀렸습니다"). 열자마자 첫 `refresh`(`ch.full`)의 `adopt_bundle`이 새 묶음으로 바꾼다. 잠기는 상태는 아니다. |
| `wrong_order_reverts` | 순서가 반대였다면 크래시 뒤 채택이 변경을 조용히 되돌린다. 코드(데스크톱·웹 모두)는 커밋이 먼저라 이 문제가 없다. |

모델 범위: 묶음 필드만 본다(레코드의 다른 필드, 페어링의 전송은 밖). `replace`는 사용자가 설정한 어떤 비밀번호로든 허용해 코드보다 넓다. 두 변경이 겹치면 늦게 찍힌 쪽이 남고, 진 쪽 기기의 사용자는 이긴 쪽 비밀번호를 알아야 한다(정책대로; 알림은 `merge_meta`의 contested).

## 연결 테스트

**`core/tests/vault_model.rs` `locked_folders_match_the_model`:** 실제 `Replica` 3개, 실제 `merge`/`view`/`Merger`/`Tree`, 기호 봉인(`key|평문`, 연 키로만 열림). 무작위로 폴더 만들기·옮기기(동시 이동으로 순환)·지우기, 비밀번호 설정·변경·해제, 항목 만들기·편집(폴더 넣기·빼기·옮기기)·지우기, 비밀번호 입력·잊기, delta, 그리고 `Session`이 하는 재봉인(버전 집합마다 한 번). 쓰기는 `Session::edit_items`/`edit_folders`와 같게 만든다(`key_for`로 봉인, 나무가 바뀌면 같은 커밋에서 재봉인, 볼트 레코드가 먼저). 매 단계: `view` = `Merger`, 나무 = `Tree.lean`의 `tree`, 모든 항목의 자리 = `classify`(키는 모델 나무의 `keyOf`), V1 직접 확인, V3(봉인 키의 볼트 레코드가 같은 레플리카에 있음, `broken` 없음). 끝에 정지 단계(V2): 모두 같은 상태로 맞춘 뒤 낡은 형제 집합 `S`를 고정하고 재봉인과 부분 동기화를 섞어 아무것도 걸리지 않을 때까지 돌린다. 재봉인마다 `S`의 형제가 일으켰는지, 모델의 키로 봉인하는지, `μ`가 1 이상 줄었는지, 동기화가 `μ`를 올리지 않는지, 횟수 ≤ `|기기|·|S|`인지, 끝에 모든 레플리카가 같고 모든 항목이 자기 키인지 확인한다.

기본(150 seed × 250단계, 약 7초): 자리 확인 숨김 53,027 · 예전 키 필요 3,719 · 보임 207,020 · 보임+재봉인 821, 꺼낸 폴더가 있는 상태 318, 겹친 잠금 23,333; 정지 단계 재봉인 119회 / 낡은 형제 112개. 1,000 seed × 400단계(약 90초)도 통과(재봉인 901 / 낡은 형제 896).

**`tree_matches_the_model`:** `Tree::build` = `tree`, 폴더 5개 이하 모든 부모 지도 × 스탬프 3종, 6–40개 무작위 2만 개.

**버그를 넣어 확인(`core/src/merge.rs`, 확인 뒤 되돌림):**

| 변형 | 결과 |
|---|---|
| M1 `access`가 계산된 키를 보지 않음(버전의 `k`만 봄) | seed 0에서 실패 (`Merger` 비교를 끄면 모델 비교가 seed 0 step 61에서 실패) |
| M3 순환에서 스탬프 대신 id로 꺼냄 | `tree_matches_the_model` 즉시, 시뮬레이션 seed 38 |
| M4 `vault_of`가 조상으로 올라가지 않음 | seed 0 step 207 |
| M5 재봉인을 "잠긴 폴더의 DK 버전"에만(§3.4 원문) | seed 1 (모델 비교만으로도 seed 1 step 126) |
| M6 읽을 수 없는 형제가 있는데 재봉인으로 분류 | seed 1 (모델 비교만으로도 seed 1 step 110) |
| M2 `readable`의 `all`→`any` | **통과**: `view`는 `readable`을 쓰지 않고, `Merger`에서는 열지 못한 버전의 decode가 실패해 결과가 같다(동등한 변형). `readable`은 `Session`의 편집 경로에서 쓰인다 |

**`store/tests/library_folder.rs` `folder_and_password_suffice` (K1):** 모든 종류의 레코드, 볼트와 그 키로 봉인한 버전, 삭제, 원본·미리보기, 비밀번호 변경, 압축(스냅샷과 저널 모두에 데이터)을 쓰고 닫은 뒤, 자기 앱 데이터로 한 번, 빈 앱 데이터로 한 번 연다. 레코드·벡터·horizon·checksum·`keys.json`·blob이 같고, id는 앞의 경우 유지·뒤의 경우 교체, 교체 뒤에도 쓰기가 된다. 저장소가 앱 데이터에 쓰는 것은 기기 표식뿐이다.

## 실행

```sh
cd verify && lake build      # Tree, Vault, Keys 포함
cargo test -p gleanash-core --release --test vault_model -- --nocapture
# VAULT_SEEDS / VAULT_STEPS 로 규모, VAULT_SKIP_MERGER=1 이면 Merger 비교 없이 모델 비교만
cargo test -p gleanash-store --test library_folder
```

`#print axioms`: 위 정리 모두 `propext`, `Classical.choice`, `Quot.sound` 이하(K 쪽은 `propext`/`Quot.sound`만, `open_same`은 공리 없음).
