# 중복 합치기: Lean 모델 (G1–G8, E2′·E4(b)′)

정의는 `notes/dedupe.md` §7을 옮겼다. Lean `SyncModel/Dedupe.lean`, 연결 테스트 `core/tests/dedupe_model.rs`.

## 1. 모델

| 모델 | 코드 |
|---|---|
| 보이는 레코드 `sh : Finset R`(id는 전순서), 레코드마다 `Rec`: 합쳐지는 필드·원소(`Merge.Doc`: `name`, `star`, `annotation`, `url`, 태그, 폴더), `ch`(없으면 `none`), 잠금 범위 `scope`, 휴지통 상태(`tr`, `hdel`, `hfile`, `out`) | `View::items`, `ItemDoc`, `FileInfo.ch`, `ItemView.scope`, `out_stamp` |
| `key r = (scope, ch)`, 해시가 없으면 열쇠 없음(혼자) | `group_key` |
| `cls r`: `r`과 같은 열쇠의 보이는 레코드, `rep r = min (cls r)`, `entries = rep '' sh` | `group_all`, `rep_of`, `View::entries` |
| `entryDoc d ds = Merge.merge d ds`(대표 먼저, id 순) | `merge_entry`의 필드·원소 부분(파일은 대표의 것, 모델 밖) |
| `Covers r`: 휴지통 ∧ 해시 있음 ∧ `hfile < hdel` / `InTrash ms`: 모두 휴지통이거나, 밖인 것은 어떤 덮는 휴지통보다 먼저 밖이 됨 | `covers`, `in_trash` (§10 편차 2) |
| `plan_edit` = 구성원의 합 위에 op 하나, 새 스탬프 하나(`Hist.write`), 결과를 모든 구성원에(파일·휴지통은 각자의 것) | `plan_edit` |

**`Hist.uniq`를 어떻게 지키는가.** `Merge.lean`의 `Hist`는 레코드를 모른다: "이전 버전 몇 개를 합친 것 위에 op 하나, 처음 쓰는 스탬프". 이것을 **모든 항목 레코드의 이력 하나**로 읽으면 `plan_edit`는 `Hist.write` 하나다(`plan_edit_hist`). 같은 스탬프가 여러 레코드에 나오지만 같은 쓰기의 같은 값이라 `Hist.uniq`(한 스탬프 = 한 값)가 레코드 사이에서도 성립한다. 레코드마다의 이력으로 읽으면 `plan_edit`의 쓰기는 자기 형제의 합이 아닌 것(다른 레코드의 필드)에 스탬프를 찍어 `Hist`의 꼴이 아니다. 그래서 G4·G6은 전역 이력의 `Uniq`(또는 그 이력의 쌍으로 된 문서들: `FromH`, `uniq_fromH`)를 가정한다.

## 2. 결과

| 명제 | 정리 |
|---|---|
| G1 | `entryDoc_congr`(구성원 문서의 집합만), `entryDoc_one`, `entryDoc_idem`, `entries_congr`(보이는 레코드와 속성만의 함수) |
| G2 = E2′, E4(b)′ | `entries_distinct_keys`: 다른 두 엔트리는 (잠금 범위, 내용 해시)가 같지 않다. 사용자 명제 4(같은 내용의 엔트리가 둘 보이지 않음)를 화면 층에서 닫는다. 조건: 두 레코드에 해시가 있을 것(새로 넣은 것은 처음부터, 예전 것은 채운 뒤) |
| G3 | `rep_mem`, `shown_once`: 보이는 레코드는 정확히 한 엔트리(그 대표)에 속한다 |
| G4 | `entry_lost_only_to_later`(M2를 레코드 사이로), `entry_add_lost`(M3) |
| G5 | `trash_iff_all`(덮는 휴지통이 없으면 "모두 휴지통일 때만"), `out_copy_keeps_out`(덮는 휴지통보다 나중에 밖이 된 사본은 엔트리를 밖에 둔다: 추가가 휴지통을 이김), `covered_trash`(엔트리를 버린 휴지통은 그 전에 밖이던, 이 기기가 못 본 사본도 덮는다) |
| G6 | `plan_edit_hist`, `plan_edit_shown`(직후 엔트리 = 편집한 문서), `plan_edit_keeps`(어떤 구성원 하나라도 편집을 들고 있으면 그 값 또는 더 늦은 스탬프: 일부 구성원만 가진 기기도) |
| G7 | `scopes_apart`, `entries_lock_invariant`(열지 않은 잠긴 폴더 안의 레코드를 더하거나 빼도 엔트리는 같다) |
| G8 | 정의가 함수다(`entries`, `entryDoc`은 레플리카를 받지도 돌려주지도 않는다). 코드에서는 `view`의 타입(`&Replica`) |
| 증분 묶기 | `regroup_local`: 바뀐 레코드들의 옛·새 열쇠가 아닌 열쇠의 묶음은 그대로다. 그래서 `Grouper::update`가 그 열쇠만 다시 묶는 것 = 전체를 다시 묶는 것 |

모든 정리: `propext`, `Classical.choice`, `Quot.sound`만(또는 그 부분집합).

## 3. 연결 테스트 `core/tests/dedupe_model.rs`

| 테스트 | 무엇을 |
|---|---|
| `dedupe_model_random` (200 시드 × 300 단계) | 실제 `Clock` 3개로 구성원 레코드 2–4개를 따로 편집(이름·별점·메모·주소·태그·폴더·휴지통·해시 채우기)하고 엔트리 편집(`plan_edit`)을 섞는다. 매 단계 모델의 정의를 독립으로 다시 계산해 `merge_entry`·`in_trash`와 대조: 필드 = 가장 큰 스탬프의 값(G1, G4), 순서 무관, `merge_entry([m, m]) = m`, 태그의 add·rem = 최댓값, `InTrash` = Lean 정의, 덮는 휴지통이 없으면 "모두 휴지통". 편집마다: 한 스탬프·한 값이 모든 구성원에, 본 모든 스탬프보다 큼, 각자의 파일·휴지통 유지, 합친 결과가 편집을 보임, 구성원 하나만 가진 기기도(G6) |
| `view_groups_like_the_model` (200 시드) | 실제 `Replica` + `merge::view`: 엔트리 = 열쇠마다 가장 작은 id(+ 해시 없는 것), 열쇠가 같은 엔트리 둘 없음(G2), 모든 보이는 레코드가 정확히 한 엔트리에(G3) |

실행 통계(기본): 엔트리 편집 15,053, 구성원 편집 44,947, 덮는 휴지통이 있는 단계 31,701, 휴지통인 단계 23,759.

돌연변이(`core/src/dedupe.rs`, 되돌린 뒤 `git status`로 확인): `covers`에서 스탬프 순서를 뺌 → seed 0 step 125(휴지통 규칙); `plan_edit`가 구성원의 파일을 지키지 않음 → seed 0("own file kept"); 필드 승자를 거꾸로 → seed 0(부분 기기의 G6). `in_trash`의 `<`를 `<=`로: 걸리지 않음 — 스탬프가 유일하면 동치인 돌연변이다(같은 스탬프는 덮는 휴지통 자신뿐이고 그 레코드는 휴지통).

## 4. 모델 밖

- `merge_entry`의 동률 깨기(같은 스탬프면 작은 id)는 스탬프 유일성 아래에서 값이 같아 결과에 영향이 없다.
- 파일 묶음은 대표의 것(`file`, `h.file`)이고 G4 밖이다(설계대로).
- 정리(`plan_tidy`)와 추가(`find`, `apply_add`)는 `plan_edit`와 삭제의 조합이다. 정리의 삭제는 E1에서 사용자의 삭제로 센다.
- 연결 끊기와 함께: 정리는 의도로 기록되어 따라오기에서 다시 계획된다(`EditOp::Tidy`). 그 경로는 `Follow.lean`의 레코드별 다시 적용 밖이다(시뮬레이션 `tidy_is_replayed_as_an_intent_by_a_follower`).
