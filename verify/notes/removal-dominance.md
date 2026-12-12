# 끊김이 서열보다 앞선다: 고르기 규칙의 모델과 코드 (VERIFY_FINDINGS G10)

연결 끊기 문서(세대 교체 문서)가 한 세대에서 갈라지면, 기기는 어느 가지를 따를지 고른다. 이 문서는 그 고르기 규칙, Lean 모델(`verify/SyncModel/Dominance.lean`), 코드의 대응, 규칙을 정하며 고른 것을 적는다.

## 1. 문제: 서열만 보면 끊긴 기기가 돌아온다

- 문서 검증(`Tree::validate`)은 서명, 명단, 닻, 감싸기만 본다. `from` 세대가 이미 닫혔는지, 발행 기기가 형제 문서에서 끊겼는지는 보지 않는다. 그래서 끊긴 기기는 자기가 구성원이던 어느 세대에서든 유효한 문서를 낼 수 있다.
- 고르기가 서열(`issuer_rank`)과 문서 id만 보면, A가 R(뿌리, 서열 1위)을 끊은 뒤 R이 같은 세대에서 전원을 담은 문서를 낼 때 A를 포함한 모두가 R의 가지로 간다. R이 세대 1에서 끊겼어도 세대 0에서 문서를 내면 마찬가지다.
- Lean 반례: `Dominance.Cex.old_rule_follows_removed_root`(서열만 보는 `Branches.Pick`으로는 B도, A 자신도 R의 문서를 고른다).

R은 키를 영원히 가지므로, 이 규칙으로는 뿌리를 끝내 끊을 수 없다.

## 2. 규칙

| 규칙 | Lean | 이기는 문서 |
|---|---|---|
| 서열만 보는 규칙 | `Branches.Pick` | 나를 남긴 문서 중 서열 1위 |
| 서열 규칙 | `Win234` | 얼룩 없는 문서 중 서열 1위. 모두 얼룩이면 다툼 |
| 첫 수정 규칙 | `Win1` | 한쪽으로 얼룩진 문서를 뺀 후보 중 1위가 얼룩이 없으면 이김 |
| **지금 규칙** | `Win` | 막히지 않은 서열 1위 후보(아래) |

서열 규칙과 첫 수정 규칙은 반례(§3의 `Cex1`–`Cex3`)에 쓰려고 Lean에 남아 있다. 코드는 지금 규칙을 쓴다.

| 이름(Lean) | 뜻 | core |
|---|---|---|
| `Sub T d r` | r은 d이거나 d의 세대 아래의 문서(하위 트리) | `Tree`의 부모 포인터 |
| `Bar T d' d` (막음) | 형제 `d'`의 하위 트리가 **`d`의 발행 기기**를 끊었다(직접·조상) | `Tree::barred`(`find_barred`: `removed_below[d'] ∋ issuer(d)`) |
| `Dom T d' d` (얼룩) | 형제 `d'`의 하위 트리가 `d`의 하위 트리의 **어느** 발행 기기를 끊었다 | 따로 이름을 붙인 함수는 없다. `find_barred`가 후보를 가릴 때 `removed_below[d'] ∩ issuers_below[d]`를 본다 |
| `Clear T e d` | `e`에서 나온, 막히지 않은 문서 | |
| `Cand T e d` | `d`를 막은 형제를 `d`가 모두 얼룩지게 한다(한쪽으로만 막히지 않음) | `find_barred`의 `beaten`(후보가 아닌 문서) |
| `Win` | 서열 1위 후보이고 막히지 않았다 | `winner_id` |
| `Contested` | `e`에 문서가 있고 이긴 문서가 없다(1위 후보가 막힘, 또는 후보 없음) | `Tree::contested` |
| `Pick` | 다툼이 아닐 때, 막히지 않은 문서 중 나를 남긴 서열 1위 | `Tree::pick` |
| `Keeps T m stay e d` | 다툼 세대에서 기기 자신의 선택(`stay e`: 지금 경로가 e에서 가는 자식, 또는 사용자의 답) | `stay`(답) |
| `Route key T m stay e l f` | `choose`가 e에서 문서 l을 거쳐 f에 이른다(`pick`, `keep`, `stop`) | `walk` |
| `Main` | 이긴 문서가 있는 동안의 본선 | `main_line` |

경계 사례: 서로 얼룩지게 하는 쌍이 여럿이어도 서열 1위 후보만 본다(1위가 쌍에 들면 다툼, 아니면 1위가 이김). 한쪽 막음의 사슬(A→B, B→C)에서는, 막은 쪽이 다시 막혔는지와 상관없이 막힌 문서를 후보에서 뺀다. C의 문서는 B에게 막혀 빠지고, B 자신이 A에게 막혔어도 마찬가지다. 그래서 A가 이긴다. 고리(A→B→C→A)는 후보가 없어 다툼이다.

남는 것: 진 가지에서만 끊긴 기기는 이긴 가지의 구성원이다. 그래서 구성원으로서 낸 문서로 이긴 문서를 바꿀 수 있다. 이 경우는 `removed_cannot_switch`의 범위 밖이다(§6의 7).

## 3. Lean 정리 (`verify/SyncModel/Dominance.lean`, `sorry` 없음)

| 정리 | 내용 |
|---|---|
| `route_det` | 경로는 문서 집합과 기기의 `stay`의 함수다 |
| `route_taken`, `no_capture` | 경로에 있는 막힌 문서는 다툼 세대에서 그 기기가 스스로 고른 것뿐이다 |
| `barred_never_picked`, `barred_forever` | 막힌 문서는 `Pick`/`Win`이 되지 못하고, 문서가 늘어도(`Bar.mono`) 그대로다 |
| `removal_holds` | 끊은 쪽 문서가 이기면(`Win`), 끊긴 기기 쪽 문서는 서열·`stay`와 상관없이 누구의 경로에도 없다(보고된 공격이 막힘). 막히지 않아도 다툼일 수 있으므로 가정은 "이긴다"이다 |
| `bar_direct`, `bar_ancestor`, `dom_below`, `mutual_bar`, `contested_of_all_barred` | 막음의 직접·조상 경우, 아래에서 남기는 얼룩, 서로 끊기는 서로 막는다. 모두 막히면(한쪽 끊기 고리 포함) 다툼 |
| `pick_eq_old` | e에서 막힌 문서가 없으면 `Pick` = `Branches.Pick`(정직한 동시 끊기는 서열만 보는 규칙과 같다) |
| `follows_main`, `same_epoch` | 모든 이긴 문서에 남은 구성원은 본선의 끝에 모인다. 그 끝이 다툼이면 자기 가지를 지키지 않는 기기끼리 모인다 |
| `removed_cannot_switch`, `removed_only_contests` | 이긴 문서 `w`의 하위 트리에서 `x`가 끊겼으면, `x`의 문서를 어디에 몇 개 더해도 `w` 말고는 이기지 못한다. 결과는 `w`의 승리 아니면 다툼이다. 가정: 서열 키가 서로 다르다, 아는 문서의 부모 문서도 안다(`hcl`) |
| `Cex.old_rule_follows_removed_root` / `Cex.new_rule_holds` | 같은 문서 둘(A가 R을 끊음, R이 전원을 담음)에서 서열만 보는 규칙은 R을 따르고, 지금 규칙은 A를 따르며 R의 문서는 어느 경로에도 없다 |
| `Cex1.gl234_moves_to_B` / `Cex1.after` | 구멍 1(A↔X 서로 끊기, 관계없는 B): 서열 규칙은 X를 담은 B로 옮기고, 지금 규칙에서는 다툼 |
| `Cex2.first_fix_captures` / `Cex2.after` | 첫 수정 규칙의 구멍: X가 끊기기 전에 이긴 A의 가지에서 문서를 내면, X를 곁가지에서 끊은 B가 이기고 B의 본선은 X를 담은 세대로 간다. 지금 규칙에서는 A가 그대로 이김 |
| `Cex3.earlier_rules_switch` / `Cex3.new_rule_keeps_a` | 동시 끊기(A는 Y, B는 X) 뒤 X가 A의 가지에서 아무 문서나 내면, 서열 규칙과 첫 수정 규칙은 질문 없이 B로 옮겨 A가 끊은 Y가 돌아온다. 지금 규칙에서는 A가 그대로 이김 |

불변식 5(`Epochs.r2_guard`, `never_screened`, `EpochIds.r2_guard`)는 고르기 규칙과 무관하다. 이 정리들은 임의의 경로에서 성립하고, 규칙은 어느 경로를 고를지만 정한다. 가지를 옮기는 전이(따라오기, 들고 가기)도 같다. 다툼 세대에 머무는 것은 전이가 아니다.

`Route`는 받아들임과 "이긴 문서가 모르는 기기"(§5의 진 가지에서 연결된 기기)를 모델하지 않는다. `follows_main`/`same_epoch`의 가정(모든 이긴 문서가 남긴 구성원)에서는 결과가 같다.

### Lean에 남은 것

1. `Branches.lean`의 `Pick`/`Win`/`Walk`/`Main`은 서열만 보는 규칙의 정의로 남아 있다. R4 정리는 `Dominance`에 있다(`walk_det` → `route_det`, `follows_main`/`same_epoch` → 같은 이름, `mutual_split` → `mutual_bar` + `no_capture`). `Branches`의 옛 정의를 정리하는 일이 남았다.
2. Q6(`Lost`, `admitted_junior_lost`, `main_not_lost`)은 아직 `Branches`의 모델에 있다. 옮기려면 `Win`을 지금 것으로 바꾸고 "경로가 막힌 문서를 지나며 그 세대에 이긴 문서가 있음"(`OffPath`)을 더한다. `main_not_lost`는 그대로다(이긴 문서만 지나는 경로는 막힌 문서를 지나지 않는다). `admitted_junior_lost`는 "진 문서" 대신 "막힌 문서 또는 진 문서".
3. R5(`late_follower`, `path_mono`, `gossip`): 막음과 얼룩의 근거가 형제 하위 트리에 있으므로 `gossip`을 "z가 구성원인 세대의 문서"로 바꾸고, `path_mono`에 "근거가 그 세대들에 있다"는 가정을 더한다. 근거가 보이는 경우 `Sub`, `Bar`, `Dom`이 그 부분집합에서도 같은 값을 낸다는 것(`Bar.mono`, `Dom.mono`의 반대 방향)만 더 보이면 된다.
4. `Branches`는 받아들임을 모델하지 않으므로 `admitted_below`의 제한(막힌 문서를 지나는 받아들임은 세지 않음)이 없다. R6의 `Card`/`Anchored`처럼 따로 둘 필요는 없고, Q6의 `Lost`와 같은 꼴로 `OffPath`에 넣는다.

## 4. base 보관 (구멍 2)

가지를 옮기면 어떤 세대의 base를 가진 기기가 하나도 남지 않을 수 있다(구멍 2). 까닭:

- 따라가기와 가지 옮기기는 복제본을 새로 시작한다. 데스크톱은 `src/member.rs` `follow`가 `store.reset_replica`로 `library.json`을 새 복제본으로 바꾸고 저널을 자르며, 웹의 `web/js/1e-member.js` `memberFollow` → `1a-store.js` `resetReplica`도 같다. 같은 `follow`에서 `ring.truncate`가 떠나는 가지의 DK를 버린다.
- 옛 방에 남는 엔진에는 복제본이 없다(`NullHost`, 문서만). `linger_rooms`는 새 경로의 세대만 남긴다. 그래서 형제 가지로 옮긴 발행 기기는 자기 세대의 방에도 남지 않는다.
- 발행 기기가 base를 누가 받았는지 확인하는 장치는 없다. `decide`가 `Follow`를 내면 바로 옮긴다.
- base는 발행 기기만 건넬 수 있는 것이 아니다. G3(`core/src/store.rs` `takes_closed_from`: 이름표가 그 세대이고 벡터가 `cut`을 덮음)를 통과하는 복제본을 가진 쪽이면 누구든 건넬 수 있다.

규칙: base 전체를 가진 복제본은 세대를 떠날 때 얼려 둔다. 돌아오면 되살린다. 떠나 있는 동안에는, 그 세대가 닫히지 않았으면 그 방에서 보내기만 한다. 닫히거나 옛 방 기간이 지나면 버린다.

- 보관·제공 규칙은 `core::member::kept_frozen` 하나다. 버리고 건네지 않는 조건은 `barred`가 아니라 `Tree::closed_off`다(경로의 막힌 문서가 나온 세대에 이긴 문서가 있음). 서로 끊기에서는 양쪽이 다 막히므로, `barred`로 하면 다툼에서 답을 바꾼 경우의 base를 버린다. 옛 방 기간은 최근 3세대, 180일이다.
- 얼린 바이트는 `Replica::freeze`(`Frozen {format, epoch, cuts, fps, rep}`)다. 데스크톱은 `frozen/<세대 id>.json`, 웹은 meta `frozen:<세대 id>`(IndexedDB 버전을 올리지 않는다). 경로의 열쇠는 구성원 상태(`frozen`)에 둔다.
- 되살릴 때 deviceId는 새로 받는다(불변식 1).
- 얼리는 곳은 follow뿐이다. 발행(issue)으로 떠난 세대는 자식이 생겨 누구의 걷기도 거기서 끝나지 않는다.
- 엔진은 얼린 세대도 `linger_rooms`에 넣고, 그 방에서 `NullHost` 대신 얼린 복제본을 읽기 전용으로 건넨다. delta와 listing은 보내고, 들어오는 쓰기는 받지 않는다. 받는 쪽의 G3 검사와 가드는 그대로다.
- Lean: `Epochs.Step.forward`와 `IStep.forward`에는 보내는 기기와 받는 기기가 같은 세대라는 가정이 없다(`Amb`, `Inv2`, `HAdm`의 forward 갈래가 그 가정을 쓰지 않는다). 그래서 다른 세대에 있는 기기가 얼린 복제본을 건네도 `Inv2`는 지켜지고, `r2_guard`(두 파일)와 `never_screened`의 문장은 그대로다.
- `core/tests/member_model.rs`: 떠난 복제본을, 보내는 쪽이 다른 세대에 있는 채 그 세대의 정직한 기기에 건네는 걸음이 있다. 기준 전체를 가진 복제본을 통째로 건네면 한 번도 거절되지 않는다는 것을 단언한다.
- `core/tests/membership.rs`(얼리기는 `MSIM_NOFREEZE`로 끈다): base를 잃고 갈 곳이 없는(stranded) 기기는 아래 넷 중 하나여야 하고, 아니면 그 시드가 실패한다. 개수를 찍고, 300시드의 상한(`STRANDED_MAX`, 4묶음별)도 단언한다. 정직한 기기가 그 기기를 옮길 문서를 갖고 있으면 조용해진 것으로 치지 않는다. base를 잃어 조용해지지 않으면 시드가 실패한다.

  | 분류 | 판별 | 300시드 (공격 / 정직) |
  |---|---|---|
  | `attacker` | 그 세대를 연 문서를 끊긴 기기가 냈고, 정직한 기기는 그 기준 전체를 가진 적이 없다 | 21 / 0 |
  | `untold` | 자기 문서로는 거기가 맞는데 모든 문서를 합치면 다르고, 정직한 기기가 줄 수 있는 문서로는 바뀌지 않는다 | 0 / 0 |
  | `reopened` | 정직한 기기가 그 세대의 얼린 복제본을 "닫힘"으로 버린 뒤 갈림 세대가 다시 다툼이 되었다 | 0 / 1 |
  | `expired` | 정직한 기기가 보관 한도(옛 방 기간, 최근 3개)로 버렸다 | 1 / 0 |

## 5. 코드

**core** (`core/src/member/mod.rs`):

- `Tree`는 노드마다 하위 트리 집합 둘을 만든다: `issuers_below`(그 노드와 아래 문서의 발행 기기), `removed_below`(그 노드와 아래 문서의 `removed`). 이것으로 막음(`barred`)과 얼룩을 계산한다(§2 표).
- `winner_id`: 후보 가운데 (서열, id) 1위. 그것이 막혔으면 없음(다툼). `pick`: 막히지 않은 문서 중 나를 남긴 (서열, id) 1위. `main_line`은 다툼 세대에서 멈춘다.
- `choose(t, me, chain, at, stay)`, `decide(t, me, chain, at, stay)`. `at`은 그 기기가 지금 있는 세대(판정하는 쪽의 가지), `stay: Answers`(세대 id → 문서 id)는 사용자의 답. wasm의 `rekey.choose` / `rekey.decide`는 둘 다 생략할 수 있다. 다툼 세대에서 남을 `choose`/`decide`하면 `at`이 있는 가지의 문서가 이긴 문서 노릇을 한다(`repair_removed`, 기기 목록).
- 다툼 세대에서는 **답이 지금 가지보다 먼저**다: 먼저 따라간 기기도 가지를 바꿀 수 있다. 진입 세대 위의 다툼에도 답이 적용된다. 답도 지금 가지도 나를 남기지 않으면 걷기는 그 세대에서 멈춘다.
- `Contest { at, sides: [{doc, issuer, open}], on }`. `sides`는 그 세대의 문서 전부이고 `open`은 내가 고를 수 있는 것(나를 남김)이다. `Decision::Contested(Contest)`는 멈춘 경우(`on` 없음), `Choice.contested`는 지나온 다툼 세대(`on` 있음)까지.
- `admitted_below`는 `e` **아래**의 막힌 문서를 지나는 받아들임을 세지 않는다(`e`까지는 걷기가 이미 정했다).
- `decide`는 걷기가 내 세대의 조상에서 끝나면 거꾸로 따라가지 않고 `Removed` / `Waiting`을 낸다(끊긴 기기가 자기 가지에 있는 경우).
- 진 가지에서 연결된 기기: 기기 P가 가지 L에서 연결(받아들임·페어링)되었는데 L이 세대 E에서 진다. 이긴 문서 W는 P를 모르므로 명단에 넣지도 끊지도 않는다. `choose`는 먼저 걷고, 결과가 `removed`가 아닌데 경로가 이긴 문서를 지나치면(그 문서가 나를 끊지 않음) 그 세대부터 다시 걷는다. 다시 걸을 때 이긴 문서가 나를 모르면 그 세대의 다른 문서는 나를 남겨도 고르지 않는다. 그래서 진 문서의 명단에만 있는 기기는 `outvoted`가 아니라 `waiting`이다. 진 가지에서 이름을 적어 끊긴 기기는 `removed`다. 다시 걸을 때(그리고 마지막 소개장의 세대를 모르는 쪽이 판정할 때) 소개자는 이긴 문서가 아는 가장 가까운 소개자다. 자동 승인과 다시 받아들이기는 `core::member::may_readmit` 하나이고, 받아들인 기록은 `connected`(데스크톱 구성원 파일, 웹 meta `member`)다.

**엔진** (`sync/src/machine.rs`, `sync/src/contest.rs`, `docs/PROTOCOL.md` §12.7):

- 문서는 상대가 구성원인(명단에 있거나 받아들여진) 모든 세대의 것을 건넨다(상대의 hello `chain`으로 `Tree::is_member`).
- 다툼 세대에서 멈춘 기기와는 그 방의 복제본 동기화를 멈추고 문서만 주고받는다(§6의 2). 그 기기에게는 `AdmitWanted`를 내지 않는다.
- 답은 `Input::Answers`(와이어에는 없다)로 들어온다. 판정은 `gleanash_sync::decide_here`(`rekey.decide`도 같다)다: 다툼이 **내 세대 아래**에 있으면 core의 `decide`는 그 다툼 세대로 따라가라고 하지만, 그 방은 닫혀 있어 기준을 받을 수 없으므로 있는 자리에서 `contested`를 낸다. 답하면 고른 가지로 바로 간다.
- 다시 연결: 저장한 답은 받아들인 쪽까지의 답으로 바뀐다(`gleanash_sync::repaired`, `rekey.repaired`). 남아 있으면 새로 연결한 가지에서 옛 답 쪽으로 돌아가기 때문이다. 다툼 아래로 받아들여졌으면 받아들임의 체인을 자기 것으로 삼는다.
- 쪽을 고를 때 남은 연결 끊기 의도: 고른 쪽까지의 경로에 반영되지 않았고 고른 쪽이 남긴 기기를 끊는 의도는 버리고 알린다(`gleanash_sync::overruled`, `rekey.overruled`; 데스크톱 `drop_overruled`, 웹 `dropOverruled`). 문서만으로 정해지는 이동(서열이 높은 가지로)에는 적용하지 않는다: 거기서는 의도를 다시 낸다.

**앱** (`src/member.rs`, `desktop-tauri/`, `web/js/`):

- 답 저장: 데스크톱은 구성원 파일(`<경로 해시>-member.json`)의 `answers`, 웹은 meta `member`의 `answers`(세대 id → 문서 id). `keyring.json`이 아니라 여기에 두는 까닭: 답이 가리키는 문서와 `keep_branch` 같은 이 기기의 결정이 이미 여기 있고, `keyring.json`은 폴더와 함께 복사·백업된다.
- 화면이 읽는 것: 데스크톱 `member_state.contested` / `sync_status.contested`, 두 앱의 페이지는 `DS.member().contested`: `[{at, sides: [{doc, member, name, open, this}], on, answered}]`. `on` 없음 = 묻기(대화상자), `on` 있고 `answered` 거짓 = 띠.
- 화면은 `web/js/5i-contest.js` 하나(두 앱 공통)이고, `DS.answerContest(at.id || "", doc)`(데스크톱 `contest_answer`)를 부른다. "이대로"는 `on`을 답하는 것이다. 따로 저장하는 것은 "마지막으로 보인 때"(`localStorage`의 `memberSeen`)뿐이고 판정에 쓰지 않는다.
- 다툼에서 멈춘 기기는 페어링(새 기기, 다시 연결)과 연결 끊기를 거절한다("어느 쪽을 따를지 먼저 골라 주세요").
- 끊긴 화면에는 `다시 연결` 버튼이 없다. `waiting`과 복원한 PC(outsider)에는 있다.

**테스트**: `core/src/member/tests.rs`(`seniority_concurrent_and_mutual_removal`의 서로 끊기는 다툼, `a_removed_senior_cannot_pull_members_back` 등), `core/tests/member_model.rs`(`Dominance.Cex`·`Cex2`, 고리, 사슬을 실제 `Tree`로, `a_removed_device_cannot_move_members_to_an_older_sibling` 등), `core/tests/membership.rs`(끊긴 기기가 옛 세대에서 전원을 담은 문서를 내고 맞받아 끊기도 한다. 매 단계 `no_capture`를 막힌 문서 기준으로, 끊긴 기기가 문서를 더할 때마다 `removed_cannot_switch`를 단언한다. 다툼을 만난 기기는 시드로 고른 한쪽으로 답하고, 수렴은 같은 답을 한 기기끼리 본다).

## 6. 정한 것

1. **다툼에서는 자동으로 고르지 않고 사용자에게 묻는다.** 다른 자동 규칙(서열, 후배 우선, 해시)은 늦게 낸 쪽이 조건을 맞출 수 있거나, 어느 쪽이 도둑이든 같은 결과를 낸다. 서열을 쓰면 보고된 공격이 맞받아 끊기 한 번으로 되살아난다.
2. **답하기 전, 다툼 세대에 머문 기기는 복제본을 주고받지 않는다.** 끊긴 쪽도 그 세대의 키를 갖고 있어, 주고받으면 그동안 쓴 것을 읽는다. 대신 그 기기는 답할 때까지 동기화가 멈춘다.
3. **"끊긴 기기를 명단에 넣은 늦은 정직한 문서"까지 얼룩으로 넓히지 않는다.** 넓히면 서로 다른 기기를 동시에 끊는 흔한 정직한 경우도 다툼이 되어 질문이 뜬다. 남는 틈: 늦게 켜진 선배가 모르고 문서를 내면, 의도를 다시 낼 때까지 끊긴 기기가 키를 받는다. 이 규칙이 그 틈을 넓히지는 않는다.
4. **답은 기기마다 따로 한다.** 답을 문서로 퍼뜨리면 그 문서 자체가 새 다툼거리(누가 낸 답을 믿는가)가 된다. 다툼은 끊긴 기기가 구성원이던 세대에서만 생기므로 드물다.
5. **정직한 두 사람이 동시에 서로를 끊어도 다툼이다.** 문서만으로는 도둑의 맞받아 끊기와 구별되지 않는다.
6. **첫 수정 규칙 대신 막음/얼룩으로 나눈 규칙을 쓴다.** 첫 수정 규칙에서는 이긴 가지 안의 평범한 문서 하나가 질문 없이 가지를 바꾼다(`Cex3`). 곁가지를 거치면 끊긴 기기가 키를 다시 받는다(`Cex2`). 지금 규칙은 두 경우 모두 이긴 문서를 지키고, 보고된 공격·맞받아 끊기·구멍 1의 결과는 첫 수정 규칙과 같다. `Cex3`의 경우에는 질문도 뜨지 않는다.
7. **진 가지에서만 끊긴 기기가 구성원으로서 낸 문서로 이긴 문서를 바꿀 수 있는 점은 남겨 둔다.** 그 기기는 이긴 가지의 구성원이고, 악의적인 구성원은 연결 끊기가 막는 위협(잃어버렸거나 판 기기, 더는 같이 쓰지 않는 사람) 밖이다. 막으려면 진 가지의 끊김도 세야 하는데, 그러면 정직한 동시 끊기(A는 X, B는 Y)가 다툼이 된다.
8. **발행 기기만이 아니라, base 전체를 가진 모든 기기가 base를 얼려 둔다.** 발행 기기가 바로 잃어버린 기기일 수 있다. 비용은 세대마다 메타데이터 사본 하나(`library.json` 크기, 원본 파일은 같이 씀)이고, 옛 방 기간까지만 든다.
9. **"누가 base를 받을 때까지 떠나지 않기"는 쓰지 않고, 얼려 두고 건넨다.** 떠날지가 네트워크 이력에 따라 달라지면 `route_det`/`same_epoch`의 수렴이 깨진다. 얼린 복제본은 화면에 보이지 않는다.
10. **진 가지에서 연결되어 알림 없이 남을 기기(§5)는 `waiting`으로 알린다.** 받아들인 기기의 자동 재받아들임(`may_readmit`)이 먼저이고, 안내는 그것이 안 될 때만 보인다. 알리지 않으면 그 기기는 아무 표시 없이 진 가지에 남아 그 뒤의 기록을 영영 받지 못한다.
