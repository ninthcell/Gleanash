# `Tree::build`의 순회 = `tree` (V4, `TreeBuild.lean`)

`Tree.lean`은 폴더 나무를 선언적으로 정의했다(`tree`: 끊긴 부모 규칙을 지난 저장된 부모, 순환마다 `(parent 스탬프, id)`가 가장 큰 폴더를 맨 위로). 코드의 순회(`core/src/merge.rs` `Tree::build`)가 그것을 계산한다는 것은 테스트(`merge_model.rs`: 4개 이하 전수, 6–7개 무작위)뿐이었다. 이 작업은 그 순회 자체를 전이 체계로 옮기고 루프 불변식을 증명했다.

## 모델

상태 = 남은 시작점 `todo`(코드의 `merged.keys()`), 단계(`idle`, 또는 시작점 `s0`·경로 `path`·`cur`로 `while` 안), 지금의 `parent` 지도 `par`, 표시 `mark`(없음 / 경로 위(1) / 끝남(2)), `lifted`. 걸음은 코드의 가지 하나씩:

| 걸음 | 코드 |
|---|---|
| `next` | `for start in merged.keys()`: `path = []`, `cur = Some(start)` |
| `top` | `cur = None`으로 `while`이 끝남, 그리고 `for p in path: state[p] = 2` |
| `seen` | `Some(2) => break`, 그리고 경로 표시 |
| `cut` | `Some(1)`: `c = path[j]`, `path[j..]`에서 `(스탬프, id)`가 가장 큰 `m`, `lifted.push(m)`, `parent[m] = None`, 경로 표시 |
| `push` | 그 밖: `state[c] = 1`, `path.push(c)`, `cur = parent[c]` |

모델은 코드보다 조금 넓다: `cut`은 `path[j] = c`인 어떤 `j`든(코드는 첫 위치, 경로에 반복이 없으니 하나뿐), `todo`는 존재하는 폴더를 정확히 담은 어떤 순서든 허용한다. `max_by`의 비교(`stamp_of(a).cmp(stamp_of(b)).then(a.cmp(b))`)는 `Tree.key`(사전식 `(st, id)`)와 같고 `key`가 단사라 최댓값은 하나다. 마지막의 `lifted.sort()`는 집합으로 읽는다.

## 루프 불변식 (`Inv`, `reach_inv`)

도달 가능한 모든 상태에서:

1. `par x = if x ∈ lifted then none else eff x` (잘린 폴더 말고는 끊긴 부모 규칙을 지난 저장된 부모)
2. `lifted`의 모든 폴더는 `Lifted`(순환 위에 있고 그 순환에서 가장 큼), 반복 없음
3. `todo ⊆ 폴더`
4. **끝난(2) 폴더는 지금의 `par`를 따라 맨 위에 닿는다**
5. `idle`이면 경로 위(1) 표시가 없다. `while` 안이면: 표시 1 ⇔ 경로에 있음, `s0`는 폴더, 경로는 `s0`에서 `par`를 따른 걸음(`path[i] = par^i(s0)`), `cur = par^|path|(s0)`
6. 모든 폴더는 `todo`에 있거나, 끝났거나, 지금 걷는 시작점이다

핵심 단계 `cut`: 경로와 `cur = c = path[j]`이면 `path[j..]`는 `par`의 순환이고(`cyc_facts`), `par ≤ eff`이므로 `eff`의 순환이다. 그 순환의 `eff` 궤도는 정확히 `path[j..]`라, 그중 가장 큰 `m`은 `Lifted`다(그리고 아직 `lifted`에 없다: 순환 위의 폴더는 `par`가 `none`이 아니다). `m`을 자르면 경로의 모든 폴더가 `m`에 닿으므로 맨 위에 닿는다(`reach_cut`), 이미 끝난 폴더는 `par`가 줄기만 하므로 그대로 닿는다(`iter_none_mono`).

## 결과

| 정리 | 내용 |
|---|---|
| `reach_inv` | 위 불변식이 모든 도달 가능한 상태에서 성립 |
| `step_mu` | 모든 걸음이 측도 `mu = |todo|·(2|폴더|+2) + 2·(표시 없는 폴더 수) + 단계`를 엄격히 줄인다: 루프는 `mu (init)` 걸음 안에 끝난다 |
| `progress` | 끝나지 않은 도달 가능한 상태에는 걸음이 있다. 즉 코드의 `unwrap`들(`position`이 `c`를 찾음, `max_by`의 조각이 비어 있지 않음)과 `parent[c]`(키가 있음)가 실패하지 않는다 |
| `build_terminates` | 처음 상태에서 끝난 상태에 닿는다 |
| `build_tree` | **V4.** 끝난 상태의 `par = tree T`, `x ∈ lifted ⇔ Lifted T x`, `lifted`에 반복 없음 |
| `build_no_cycle`, `build_reaches_top` | 코드가 만든 나무에 순환이 없고, 모든 폴더에서 `|폴더|` 걸음 안에 맨 위에 닿는다(`Tree.no_cycle`, `reaches_top`를 옮김) |
| `build_order_free` | 시작점의 순서가 달라도 같은 나무와 같은 `lifted` |

증명의 마지막 단계(`lifted_iff`): 끝나면 모든 폴더가 끝났다(6). `Lifted`인 `x`가 `lifted`에 없다면, 그 순환의 어떤 폴더도 `lifted`에 없고(순환마다 `Lifted`는 하나, `lifted_unique`), 그러면 `par`가 그 순환 위에서 `eff`와 같아 `x`는 맨 위에 닿지 못한다 — (4)와 모순.

`#print axioms`: `build_tree`, `build_terminates`, `step_mu`, `progress`, `build_order_free`, `build_no_cycle`, `build_reaches_top` 모두 `propext`, `Classical.choice`, `Quot.sound`.

## 남은 것

- 입력의 읽기(`eff`: `d.parent`를 `merged`에 있을 때만, `st`: `h["parent"]`, 없으면 빈 문자열)와 `FolderView.parent = parent[id]`는 코드 읽기로 대조했다(모델의 `Input`). 문자열 순서 = Rust `String`의 `Ord`(바이트 사전식)로 `LinearOrder`.
- 이 모델은 `Tree::above`(잠금 범위, 저장된 부모)와 따로다: 그것은 `Locks.above_spec`.
- 따로 연결 테스트는 없다: `merge_model.rs`(`folder_tree_matches_the_rules`)와 `vault_model.rs`(`tree_matches_the_model`)가 `Tree::build`의 결과를 `tree`의 정의와 직접 비교한다. 이 정리는 그 같음을 테스트한 크기 밖의 모든 입력으로 넓힌다. 모델과 코드의 대응(위 표)은 코드 읽기다.
