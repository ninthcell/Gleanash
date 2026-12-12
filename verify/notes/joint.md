# 저장소와 화면의 결합 모델 (`Joint.lean`)

사용자 명제는 두 모델에 따로 선다: 저장소(`Store.lean`, `UserProps.lean`의 E1)는 어떤 버전이 남는지, 병합(`Merge.lean`, `UserProps.lean`의 E5(a))은 형제 집합이 화면에 어떻게 보이는지. 둘을 잇는 논증("남은 버전이 사용자의 쓰기를 가진다")은 그 두 모델에서는 글로만 선다(`notes/user-props.md`, OBLIGATIONS E5, R3). `Joint.lean`은 둘을 한 모델에 넣는다.

## 모델

- 저장소의 이력 `ev`(dot마다 레코드, put/삭제, 쓴 기기의 벡터) 옆에 dot마다 문서 `doc`(`Merge.Doc`).
- `JReach` = `Store.Reach` + put마다 전제 `Written`: 커밋하는 기기의 문서는, 그 순간 그 기기가 가진 버전 목록(그 레코드의 모든 버전을 포함하고, 중복 합치기 묶음이면 다른 레코드의 버전도)의 병합에 편집(`Edited`: 연산 0개 이상, 각각 그때 문서의 모든 스탬프보다 큰 스탬프)을 한 것이다. 아무것도 없으면 빈 문서에서 시작한다(새 레코드).
- 코드 대응(코드 읽기): `Session::edit_items` → `item_doc`(가진 형제의 `merge_item`) → `dedupe::plan_edit`(묶음의 다른 레코드까지 합침) → `f`가 필드마다 시계를 tick → `item_op`로 커밋, `Store.commit`이 그 레코드의 버전을 새 하나로 바꿈. 잠긴 폴더 재봉인·`set_ch` 채우기도 같은 꼴이다(내용 그대로 = 연산 0개, 또는 새 스탬프 하나).
- 가정 `SUniq`: 한 스탬프는 한 값(모든 버전에 걸쳐). `Merge.Hist.uniq`가 새 스탬프의 이력에서 증명하는 것과 같고, `suniq_of_hist`가 "모든 버전이 한 `Hist`에 있음"(`Dedupe.plan_edit_hist`의 읽기)에서 그것을 낸다. `written_hist`: 연산 하나, 새 스탬프인 커밋은 `Hist.write` 그대로다.

## 결과

| 정리 | 내용 |
|---|---|
| `JReach.reach` | 결합 모델의 모든 상태는 저장소 모델의 상태다: E1(`never_deleted`), `converge`, `no_resurrection` 등이 그대로 |
| `JReach.carries` (불변식 `Carries`) | 들고 있는 모든 버전은 자기가 대체한 모든 put의 쓰기를 지킨다: 필드마다 같은 스탬프의 같은 값이거나 더 늦은 스탬프, 추가·삭제 스탬프는 그 이상. 단 그 버전을 쓴 기기가 그 put 뒤의 삭제를 본 경우는 빼고 |
| `screen_congr` | 레플리카의 한 레코드의 화면은 레플리카의 함수다(가진 버전을 어떤 순서로 나열해도 같은 문서; M1을 결합 모델에서) |
| `fate` | 레플리카가 본 put `d`는: 레플리카가 `d`를 본 기기의 그 레코드 삭제를 보았거나, 그 레코드가 화면에 있고 화면이 `d`의 모든 쓰기를 지킨다 |
| `field_fate` | **E5(a)·M2를 한 모델에서.** `d`가 필드 `k`에 스탬프 `t`로 쓴 값 `v`: 위의 삭제가 아니면, 화면의 `k`는 `t`의 `v`이거나, 들고 있는 버전 중 `k`의 스탬프가 `t`보다 엄격히 늦은 것의 값이다 |
| `elem_fate` | **M3을 한 모델에서.** `d`가 추가한 태그·폴더 소속: 위의 삭제가 아니면 보이거나, 들고 있는 버전이 더 늦은 스탬프로 뺐다 |

`#print axioms`: `JReach.carries`, `fate`, `field_fate`, `elem_fate`, `screen_congr`는 `propext`, `Classical.choice`, `Quot.sound`. `JReach.reach`, `suniq_of_hist`는 `propext`만.

증명의 핵심: 커밋 시점에 커밋하는 기기가 본 put `d`(삭제가 끼지 않음)는 `frontier`로 그 기기가 들고 있는 버전 `k` 아래에 있고, `k`는 귀납 가정(`Carries`)으로 `d`를 지키며, 병합은 형제의 쓰기를 지키고(`keeps_merge`), 편집은 병합을 지킨다(`keeps_apply`). 삭제 조건은 `k`의 벡터 ≤ 기기의 벡터(닫힘)로 내려간다.

## 범위와 남은 것

- **삭제 조건은 정확하다**: 빠지는 것은 "`d`를 본 기기의 삭제를 레플리카가 본" 경우뿐이다. 그 뒤 같은 레코드 id에 새로 쓴 put은 빈 문서에서 시작하므로 `d`를 지키지 않는다. `d`를 못 본 삭제(동시 삭제)는 조건에 들지 않는다: 편집이 삭제를 이기고 화면이 `d`를 지킨다(`concurrent_survives`의 화면 쪽).
- "예전"은 스탬프 순서다(`cx_clock_ahead`, D5) — 그대로.
- **R3의 마지막 단계는 아직이다**: 따라오기의 다시 적용은 기록의 **옛 스탬프**를 그대로 쓰므로 `Edited`(새 스탬프가 위)가 아니다. 결합 모델에 그 전이(`Follow.lean`의 `UniqT` 조건)를 더하는 것이 남았다.
- 입력 중(커밋 전) 글자 E5(b)는 모델 밖, 테스트 그대로.
- 결합 모델만의 연결 테스트는 없다. 저장소(`model_refinement.rs`)와 병합(`merge_model.rs`, `user_props.rs`의 `e5a_on_merge_item`)의 연결은 따로 있고, 결합 전제 `Written`은 위의 코드 읽기다.
