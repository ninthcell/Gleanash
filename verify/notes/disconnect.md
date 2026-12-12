# 연결 끊기: 모델과 결과 (R1–R6)

코드 `core/src/member/`(`mod.rs`, `carry.rs`, `keychain.rs`), `core/src/store.rs`(`Version.e`, `set_epoch`, `admissible`, `admissible_tomb`, `screen`, `id_epoch`). Lean 파일 여섯 개, 연결 테스트 `core/tests/member_model.rs`. 찾은 것은 `docs/VERIFY_FINDINGS.md` G.

## 1. 모델

| 파일 | 무엇을 | 코드 |
|---|---|---|
| `Epochs.lean` | 세대의 나무(세대 교체 문서 = 발행 기기, `cut`, 남는 구성원, 끊는 구성원, 유령 `base`), 기기(현재 세대, 레플리카, 남겨 둔 레플리카, 내 편집 기록), 방(그 세대의 키를 가진 기기, 정직한 기기는 현재 세대의 방에서만 레플리카를 주고받음), 가드(`Adm`), 따라오기(빈 레플리카), 받아들이기(`admit`), 페어링, 남겨 둔 레플리카 보내기(`forward`), 적(`bad`: 아무 dot·라벨·스탬프로 씀, 옛 키를 다 가짐, 가드를 안 돌림) | `Replica`, `set_epoch`, `screen`, `Tree`, `choose` |
| `Follow.lean` | 한 레코드에 내 편집 기록을 다시 적용: `create`/`set`/`elem`/`del`, 옛 스탬프 그대로, 더 늦은 스탬프만 | `carry::replay`, `set`, `elem`, `edits_of` |
| `Secrecy.lean` | 키와 감싸기의 항 대수(Dolev–Yao): `key e`, `priv d`, `wrap d m`, `enc e m`, `data x`, `pair`. 끊긴 기기가 유도하는 것 = 가진 것 + 키를 유도한 모든 방의 트래픽의 닫힘 | `Rekey.wraps`, `Admit.wrap`, `keychain`의 고리 |
| `Branches.lean` | 문서 집합 위의 `Pick`(서열이 가장 높은, 나를 남긴 문서), `Win`, `Walk`, `Lost`(걷기 앞 세대에서 이긴 문서가 나를 끊음, Q6), 의도(`intent_left`), 늦게 켜진 기기의 문서 주고받기, 소개장 사슬(`ChainOk`, `Anchored`, 서명 위조 불가는 가정) | `choose`, `winner`, `intent_left`, `chain_ok`, `anchored` |
| `Dominance.lean` | 지금의 고르기 규칙(`removal-dominance.md`): 막음 `Bar`, 얼룩 `Dom`, 후보 `Cand`, 이긴 문서 `Win`, 다툼 `Contested`, 경로 `Route`. 이 파일의 R4가 `Branches`의 선택·서열 부분을 대신한다(`removal-dominance.md`) | `Tree::barred`, `find_barred`, `winner_id`, `contested`, `pick`, `walk` |
| `EpochIds.lean` | G4 이후의 라벨: 라벨이 세대 번호가 아니라 세대 id(`L : W → E`), 가드는 지금 세대이거나 내 경로의 세대이고 그 세대를 닫은 cut이 dot을 덮을 때(`IAdm`), 보내기는 어느 남겨 둔 레플리카에서든(형제 가지 포함). `lab = num ∘ L`이면 모든 단계가 `Epochs.Step`이라 `Amb`·`Inv2`를 다시 쓴다 | `Version.ef`, `id_label`, `label_admissible`, `takes_closed_from` |
| `EpochStore.lean` | `Store.lean`의 레플리카에 세대를 붙인 실행(발행, 따라오기 = `init`, 거절 = 그대로), 태그 붙은 id의 생애 | `reset_replica`, `rotate`, `epoch_device_id`, `commit`의 태그 검사 |

쓰기는 유령 속성을 가진다: 진짜 작성자 `wauth`, 만든 시각 `wtime`(전역 시계 한 칸에 쓰기 하나). 가드는 이것을 못 보고 `dot`(주장)과 `lab`(버전의 `e`, tomb을 쓴 id의 태그)만 본다. 위조 = 주장과 유령이 다른 쓰기.

**"cut 이후"의 정의.** 끊긴 기기의 쓰기 `w`가 `cut` 이후다(`Post`) ⇔ 세대 교체보다 늦게 만들었거나, 그 dot을 `cut`이 덮지 않는다(발행 기기가 보지 못함). 자기 dot이면 두 번째가 시뮬레이션의 정의와 같고, 위조한 dot은 `cut`이 덮어도 교체 뒤에 만든 것이면 이후다: 가드가 볼 수 없는 경우(G3).

## 2. 결과

| 명제 | 상태 | 정리 |
|---|---|---|
| R2 정상 경로 | 증명 | `r2_exclusion`: 남겨 둔 레플리카를 보내지 않는 한, 끊는 세대와 그 가지의 뒤 세대의 어떤 구성원 레플리카에도 끊긴 기기의 쓰기는 기준의 것뿐이다(교체 전에 만들었고 dot이 cut 아래). 끊긴 기기가 쓴 필드 쌍(스탬프·값)은 기준의 것이거나 교체 전에 만든 것(따라오는 기기가 옮겨 실은 것; 그 전에는 기준의 것뿐). 위조된 dot·스탬프, 옛 방에서의 접촉, 끊긴 뒤의 계속된 쓰기·삭제와 무관 |
| R2 가드, 라벨 = 세대 id (G4 뒤) | 증명, 조건은 (HC) 하나 | `EpochIds.r2_guard`: 어느 가지의 남겨 둔 레플리카를 보내도 cut 이후의 쓰기는 없고 끊긴 기기의 필드 쌍은 기준의 것이거나 교체 전의 것. (HB)·(HL)이 없다. `EpochIds.Cex.sibling_refused`: `Cex.sibling`의 실행은 보내기 직전(`b6`)까지 이 모델에서도 도달하고, 합친 쓰기(라벨 = 형제 세대)는 세대 1의 가드를 지나지 못해 보내기가 단계가 아니다. `EpochIds.Cex.dot_under_cut_id`: (HC)는 여전히 필요(코드는 G3의 settled 규칙). `EpochIds.never_screened` |
| R2 가드 | 조건을 붙여 증명, 조건마다 반례 | `r2_guard`: 남겨 둔 레플리카를 보내도 (HB) 그 세대가 받는 쪽의 경로에 있고 (HL) 세대 0이 모든 tomb을 받는 지금 규칙에서는 끊긴 기기의 라벨이 끊는 세대보다 크지 않고 (HC) 교체 뒤에 만든 쓰기의 dot을 cut이 덮지 않으면, cut 이후의 쓰기는 없고 끊긴 기기의 필드 쌍은 기준의 것이거나 교체 전의 것. 반례 `Cex.forged_tag`(HL), `Cex.sibling`(HB), `Cex.dot_under_cut`(HC) |
| 설계의 약속 "정직한 같은 세대끼리는 걸릴 것이 없다" | **지금 규칙으로는 거짓**, 고친 규칙으로 증명 | `never_screened`(세대 0도 태그를 거를 때) / 반례 `Cex.screened_base`(G1) |
| R3 | 증명(두 예외와 스탬프 유일성을 조건으로) | `replay_keeps`, `replay_elem`, `replay_preserves`, `keeps_shown`; 예외 `deleted_base_drops`, `never_held_waits`; 처음 설계가 깨진 경우 `superseded_example`; 스탬프 위조 `forged_stamp_breaks`(G5) |
| R4 | 증명(선택·수렴·의도). 선택·수렴은 지금의 고르기 규칙(막음/얼룩)으로 `Dominance.lean`에서 증명했다. 서로 끊기는 다툼이고, 이긴 가지에서 끊긴 기기는 이긴 문서를 바꾸지 못한다. 같은 가지·같은 세대에서 상태가 같아지는 것은 `never_screened` + 저장소의 `sync_both_ways`·`Chain.converge`. Q6: 걷기가 시작하는 세대(마지막 소개장의 세대) 앞의 세대도 본다(`Lost` = 코드의 `lost_on_path`): 진 형제 가지에 받아들여져도 이긴 문서의 끊김이 남고(`admitted_junior_lost`), 이긴 줄 위의 다시 연결은 영향이 없다(`main_not_lost`). Q6의 증명은 아직 서열만 보는 규칙(`Branches`)의 모델에 있다 | `Dominance.route_det`, `follows_main`, `same_epoch`, `mutual_bar`, `no_capture`, `removed_cannot_switch`, `removed_only_contests`; `Branches.admitted_junior_lost`, `main_not_lost`, `reissue_voids`, `intent_cases` |
| R5 | 증명(머무는 방이 열려 있는 동안. 서열만 보는 고르기 규칙의 모델) | `late_follower`, `gossip_path`, `path_mono` |
| R6 | 증명(서명 위조 불가는 가정 H2) | `anchored_intro`, `removed_not_member`, `no_puppet` |
| R1 | 기호 모델로 증명. 고리가 옛 방에 있으면 반례 | `secrecy`, `no_key`, `no_secret`, `protocol_ok` / `link_leaks`; R1의 세분 "쓴 기기가 끊김을 안 순간부터" `late_writer_readable` |
| §9: `Reach.vers_eq`·`converge` 세대마다 | 증명 | `EReach.reach`, `epoch_vers_eq`, `epoch_converge`, `epoch_never_deleted` |
| E1과 연결 끊기 | 증명(사라지는 경우의 완전한 목록) | `gone_after_follow`: 따라온 뒤 레코드가 없으면 (a) 그 레플리카가 그 레코드의 삭제를 보았거나 (b) 그 레코드의 쓰기를 하나도 보지 못했다 — 발행 기기가 그 버전을 못 봤고(끊긴 기기의 동기화 안 된 변경, 기준에 닿지 못한 남의 생성) 새 세대에서 아무도 다시 만들지 않았다(내 생성은 R3이 다시 적용) |
| E1과 연결 끊기: 남은 기기가 받은 것 (G16) | 증명(옮겨 싣기 걸음을 모델에 넣음) | `Cex.delivered_lost`: 정직한 기기 2가 쓴 7(필드 쌍 1)을 기기 1이 받는다. 그 쓰기를 못 본 기기 0이 기기 2를 끊는다(cut·기준 ∅). 기기 1이 따라오면 새 가지의 어느 레플리카에도 쌍 1이 없고, 쌍 1은 기준의 쌍이 아니다. 옮겨 싣기 전의 R2("끊긴 기기의 쌍은 기준의 것뿐")라면 영원히 없다: "남은 기기 어디에도 전달되지 않은 것만 잃는다"는 문구가 옮겨 싣기 없이는 거짓인 까닭. `Cex.delivered_carried`: 같은 실행에 기기 1의 옮겨 싣는 커밋(쓰기 8, 쌍 1)을 더하면 도달하고, 새 가지 구성원이 쌍 1을 가진다. 모델: `Doc.held : M → Set W`(발행 순간 모든 기기의 레플리카, 유령, `issueS`가 `s.rep`로 채움). `commit`의 쌍 출처에 `carryP`: 기기가 세대 `o`에 남겨 둔 레플리카의 쓰기 `w`로, 지금 경로에서 `o`의 경로에 없는 첫 문서 `d`(`d.frm`은 `o`의 경로 위, `d`의 세대는 아님)의 `d.held m`에 있던 것의 쌍. 코드 `carry::adopt`의 "새 경로에서 내 경로에 없던 문서들 가운데 가장 이른 `at` − 10분 전 체크포인트가 덮고, 옛 복제본에 있는 버전"이고, 전역 시계에서 "`at` − 여유 전에 가졌음" = "발행 순간에 가졌음". R2: `r2_exclusion`의 쌍 결론이 `BaseP ∨ ptime < d0.time`(`r2_guard`와 같은 형태)으로 약해지고, 쓰기 결론(끊긴 기기의 쓰기는 기준의 것, `Post` 없음)은 그대로. 증명: `o`가 `d0`의 가지 안이면 그 옛 레플리카가 이미 `Inv2.good_old`; 아니면 `d0`의 세대가 "`o`의 경로에 없는 새 경로의 세대"이므로 첫 문서 `d`는 `d0`이거나 그 앞이고(`Under.time_le`: 경로를 따라 발행 시각이 는다, `Amb.frm_time`) `w`의 시각 < `d.time` ≤ `d0.time`(`Amb.doc_held`). `Hyp.pre`가 보내기 조건(`F`) 없이 쓰인다. `EpochIds`(`IStep.commit`에도 같은 출처), `EpochIssueSplit`(`issueAt`의 `held` = 커밋 때 `s.rep`, `split_r2_exclusion`의 결론도 같이 약해짐) 함께 고침. **모델 밖의 가정**: 남은 기기들의 시계 차 < 10분(`CARRY_MARGIN_MS`). 모델의 시계는 전역이라 이 여유가 없다. 시계가 10분 넘게 어긋나면 끊긴 기기가 교체 직후 쓴 것이 "교체 전에 가졌음"으로 보일 수 있다(약속 35의 조건). 또 모델의 `held`는 쓰기 자체(유령, "그때 가진 내용")이고, 코드(`adopt`)는 체크포인트 벡터가 그때 덮은 dot의 **따라오는 시점의** 버전("그때 덮은 dot의 지금 내용")이다. 둘이 같으려면 덮인 dot 아래의 내용이 그 뒤 바뀌지 않아야 한다(**가정 C**). join은 덮인 dot을 다시 받지 않지만, 체크섬 복구 `restore_lost`(`store.rs`)는 "내 벡터가 덮지만 내가 안 가진 dot"의 버전을 hello를 마친 상대의 목록에서 받아 넣는다. 그래서 복구가 아무 조건 없이 받는다면, 끊긴 기기가 남은 기기가 따라오기 전에 옛 방에서 이미 덮인 옛 dot 아래에 끊긴 뒤 만든 내용을 넣어 그 내용이 옮겨 실릴 수 있다. `restore_lost`는 가진 dot의 내용은 못 바꾸고(`Collision`), 안 가진 dot의 내용은 U1을 믿고 받는다. 정직한 기기에서는 같은 dot에 다른 내용이 없으니 가정 C가 깨지지 않고, 되살릴 수 있는 것은 덮이거나 지워진 버전 자체뿐이다(VERIFY_FINDINGS A7, G16). **코드는 이것을 막는다**: 복구가 되살린 dot을 로컬 시각과 함께 적어 두고(`carry::Revived`), `adopt`는 체크포인트 시각 뒤에 되살린 dot을 싣지 않는다. 그래서 가정 C는 코드에서 지켜진다(체크포인트가 덮은 dot 중 그 뒤 되살아난 것은 "그때 가진 내용"이 아니므로 뺀다). 또 세대 교체의 시각은 `min(at, 이 기기가 그 문서를 처음 받은 로컬 시각)`이라 발행 기기의 시계가 빨라도 덜 싣는 쪽으로만 틀린다(다만 따라오는 기기가 문서를 10분 넘게 늦게 받고 발행 시계도 10분 넘게 빠르면 같은 구멍이 남는다: 약속 35의 조건). 이 정리는 가정 C 아래에서 코드에 대한 말이고, 코드가 가정을 지킨다 |
| U1과 태그 붙은 id | 증명(한 기기의 id 생애) | `tags_ok`(모든 dot의 태그 = 쓸 때의 세대: `admissible_tomb`의 가정), `ids_fresh`(한 dot 두 번 없음). 디스크·복사·복원은 `Identity.lean`의 `u1_clean` 그대로 |

모든 정리: `propext`, `Classical.choice`, `Quot.sound`만.

## 3. 모델이 코드와 다른 곳

| 모델 | 코드 | 이유 |
|---|---|---|
| 레플리카 = 받은 쓰기의 집합(대체로 버리지 않음) | `join`은 대체된 버전을 버린다 | 위로 근사: 안전성 명제(무엇이 들어올 수 없는가)는 더 강해진다 |
| `forward`의 보내는 쓰기는 남겨 둔 레플리카의 아무 부분집합 | delta(받는 쪽이 모르는 dot의 레코드 전부) 또는 목록 | 위로 근사. 반례는 실제 코드로도 재현했다 |
| 세대 번호는 id와 함께 고정(`World.num`) | `EpochId { n, id }` | 같음 |
| `EpochIds`: 라벨 = 세대 id | 라벨 = (번호, 지문 80비트) | 지문이 세대마다 다르다는 가정(구성원이 문서를 골라 남의 지문을 맞추려면 약 2^80번) |
| 문서 서명·감싸기 확인은 생략(유효한 문서만 나무에) | `Tree::build`의 `validate` | R6이 따로 다룬다 |
| 발행 기기는 자기 세대의 기준을 다 가진 뒤에만 발행(`settled`) | 앱이 따라오기를 마친 뒤에 발행 | cut의 단조성(경로를 따라 커짐)에 필요 |
| 옮겨 싣기: "가졌음" = 유령 `Doc.held`(발행 순간의 레플리카), 기준 시각 = 첫 새 문서의 발행 순간, 옮기는 것은 옛 레플리카 쓰기의 쌍 전부 | 벡터 체크포인트(`carry::Seen`)가 `at` − 10분 전에 덮은 dot, 옛 복제본의 cut 밖 현재 버전만, 기기·구성원·라이브러리 기록과 잠긴 버전은 빼고 `create` 하나로 | 모델의 시계가 전역이라 여유가 없다(시계 차 < 10분은 모델 밖 가정). 위로 근사: 더 많이 옮기는 모델에서 R2가 성립하면 코드의 더 좁은 옮겨 싣기에서도 성립 |
| R3: 한 레코드의 편집 기록 | 기기 전체의 기록, 레코드별로 묶어 다시 적용 | 레코드마다 독립 |
| R3 예외 `deleted_base_drops`: 지워진 레코드에 한 번 다시 적용하면 아무것도 쓰지 않는다 | 지우기가 모두 `cut` 아래면 항목을 버리고, `cut` 이후의 지우기면 항목을 `pending`(앱의 `held`)으로 남겨 레코드가 동시 편집으로 살아나면 그 위에 다시 적용한다(VERIFY_FINDINGS Q5) | 그 판의 결과는 모델과 같다(쓰기 없음). 기다리는 것은 `never_held_waits`와 같은 처리이고, 살아난 뒤의 다시 적용은 살아 있는 레코드 위의 `replay_keeps` |

## 4. 연결 테스트 `core/tests/member_model.rs`

- **G4 뒤** (라벨 = 번호와 지문): `sibling_branch_write_forwarded_into_the_winner_is_refused`(Lean `Cex.sibling`: 형제 가지 S에서 끊긴 기기의 cut 이후 필드를 합친 정직한 쓰기를 이긴 가지 M으로 옮긴 뒤 보냄 → 기준 전에는 출처 확인, 기준 뒤에는 가드가 delta·전체 대조 모두 거절), `a_sibling_replica_is_no_base_source`(S의 기준만 가진 복제본은 M의 cut을 덮어도 M의 기준 출처가 아니다: 번호만 보는 출처 확인이면 G3가 형제 가지를 통해 다시 열린다). 무작위 실행은 세대의 **나무**다: 첫 세대 교체는 적을 끊고, 뒤의 교체는 적이 구성원이면 반반으로 끊거나 남긴다(형제 가지), 기기는 자기 경로 뒤가 아닌 아무 세대로 따라가거나 옮긴다(옮기면 남겨 둔 레플리카가 형제 가지의 것), 적도 자기를 남긴 가지로 따라가 거기서 쓴다, 쓰기는 가진 버전의 필드 쌍을 합친다(R2의 필드 쌍 결론을 볼 수 있게), 적은 아무 세대의 라벨(번호만, 지어낸 지문 포함)로 버전과 tomb을 만든다(`replaying`으로 자기 가드를 건너뜀), 보내기는 어느 남겨 둔 레플리카든. 매 단계 `ILab`(가진 버전·tomb의 라벨은 모두 내 경로의 세대), `HAdm`, G3 불변식(지금 세대가 아닌 라벨의 버전은 내 세대의 기준의 것), 끊는 세대 교체마다 그 아래 모든 정직한 기기에서 R2 결론(끊긴 기기의 버전·tomb은 기준의 것이거나 교체 전 + cut 아래, 끊긴 기기의 필드 쌍은 기준의 것이거나 교체 전). 끝에 정직한 같은 세대 기기끼리 `Screened` 0회. 돌연변이(되돌린 뒤 확인): 가드가 지문을 보지 않음 → `Cex.sibling` 테스트, 무작위 seed 8 step 222(`ILab`; 그 단언을 끄면 seed 145 step 84에서 R2 결론이 깨짐: 끊긴 기기의 cut 이후 버전이 세대 1에), `membership.rs` 300 시드 중 17개(남은 기기의 상태가 갈림, 끊긴 기기가 열 수 있는 것이 새 세대에), 엔진 테스트; 커밋이 지문 없이 → seed 0 step 35; 출처 확인이 번호만 → `a_sibling_replica_is_no_base_source`(무작위 200 시드로는 안 잡혀서 더한 테스트).

- Lean 반례 셋을 실제 `Replica`로, G1–G3을 고친 뒤 **거절됨**을 단언한다: `forged_tag_tomb_is_refused_at_epoch_zero_and_the_first_base_is_taken`(G1), `forged_tag_tomb_from_a_removed_device_is_refused_at_epoch_zero`(G2), `forged_dot_under_the_cut_is_refused_and_the_real_write_arrives`(G3). 더해서 `a_library_from_before_g1_drops_a_forged_tag_tomb_and_rekeys`(G1 수정 전에 위조 tomb을 받은 라이브러리).
- 코드의 규칙: 세대 0도 tomb 태그를 거른다(`¬ lax0`); 기준을 받기 전의 복제본은 닫힌 세대의 쓰기를 이 세대의 태그를 단, 기준을 가진(벡터 ⊒ cut) 복제본에게서만 통째로 받는다(`Replica::screen_sender`, 엔진이 피어의 hello id로 부름). 뒤의 것은 (HC)를 없애는 "settled" 읽기로, Lean 정리는 없고 무작위 실행의 G3 불변식이 확인한다.
- `epoch_model_random`(200 시드 × 400 단계): 기기 5대(하나는 적), 커밋, 남의 dot 위조(cut이 덮는 것 포함), 적의 삭제, 세대 교체(1–3번, 첫 번째가 적을 끊음), 따라오기(새 레플리카, 태그 붙은 id), 같은 세대끼리의 동기화, 남겨 둔 레플리카 보내기(전체 또는 레코드 하나, 자기에게, 또는 다른 세대에 있는 채 그 레플리카의 세대에 있는 정직한 기기에게). 매 단계: `lab_ok`(라벨 ≤ 세대), `HAdm`(가진 모든 버전·tomb이 자기 가드를 통과), `Inv2.good`·`r2_guard`(끊긴 기기의 버전·tomb은 기준의 것이거나 교체 전 + cut 아래). 끝: 같은 세대 정직한 기기끼리 `Screened` 0회(`never_screened`). 세대 1 이상에서 도는 첫 연결 테스트다.
- 실행 통계(기본): 커밋 21,079, 위조 1,697, 적의 삭제 739, 세대 교체 600, 따라오기 1,445, 동기화 13,545, 보내기 494(거절 3,469), dot 충돌 24.
- 돌연변이(`core/src/store.rs`, 되돌린 뒤 `git diff --stat`로 확인): 가드가 cut을 보지 않음(`x.e <= self.epoch`) → seed 1 step 84; 모든 tomb 허용 → seed 16 step 255; 커밋의 라벨을 0으로 → seed 0 step 30.
- 고친 뒤(무작위 실행은 태그 위조 삭제와 기준 전의 보내기를 더하고, 세대 0의 `HAdm`과 G3 불변식을 본다. 통계: 커밋 21,003, 위조 1,257, 태그 위조 555, 적의 삭제 686, 세대 교체 600, 따라오기 1,458, 동기화 13,511, 적에게서 온 `Screened` 94, 보내기 258(거절 4,386), 정직한 기기끼리 `Screened` 0): 세대 0이 모든 tomb을 받음 → 반례 테스트와 무작위 실행; 출처 확인 없음 → G3 테스트와 seed 9 step 261; 출처 태그 확인 없음 → G3 테스트; 가드가 cut을 안 봄 → seed 0 step 132.
