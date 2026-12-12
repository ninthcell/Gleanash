# 지금 코드의 동기화 엔진: Y1 다시 세우기와 Y2(진행)

`Engine.lean`은 `docs/VERIFY_FINDINGS.md`의 A 항목들을 고치기 전의 `sync/src/machine.rs`를 본뜬 모델이다(`notes/engine.md`). 여기서는 지금 코드의 레코드 동기화를 모델로 옮기고(`Engine2.lean`), 연결의 불변식을 모든 도달 가능한 상태에서 증명하고(`Engine2Inv.lean`, `Engine2Pair.lean`, `Engine2Step.lean`), Y2를 증명한다(`Engine2Progress.lean`). `Engine.lean`·`EngineInv.lean`·`EngineProgress.lean`은 고치기 전 코드의 모델로 남아 있다.

모든 정리에 `sorry`·`axiom`·`native_decide`가 없고 `#print axioms`는 `propext`, `Classical.choice`, `Quot.sound`뿐이다(`quiet_progress`, `not_stuck`, `LStep.refines`, `SReach2.inv2`, `SReach2.no_rot`, `lost_empty`, `deliver_dec`).

## 1. 모델에서 바뀐 것 (`Engine2.lean`)

| 코드 | 모델 |
|---|---|
| A1: hello·ack는 `hello_vector` = 마지막 flush의 벡터(`durable_v`, 모든 기기의 dot), 자기 항목은 내구 표시까지 | 기기의 `dv`. `durable`이 `dur := ctr`, `dv := V` |
| A1+F1: 적용한 `vs`를 `ack_need`에 합치고, hello 벡터가 그것을 덮으면 준비된 모든 피어에게 ack | 기기의 `need`(합치기만), 세션마다 `ackOwed`(적용 때 준비된 모든 세션에). `ackDue x y`: `need ≤ dv`이면 `ack dv`. 코드는 모두에게 한 번에 보내고 `ack_need`를 비운다 — 모델이 더 많은 순서를 허용한다 |
| F2: `ack.hold`, 큰 따라잡기는 한 번에 하나 | 전송은 메시지 하나(조각 없음)라 따라잡기가 두 걸음에 걸치지 않는다: "두 번째 따라잡기를 버리고 나중에 다시 hello"는 모델에 없다(§4). 보류 자체는 환경 걸음 `hold`(셋째 기기에게서 따라잡는 피어가 요청), 끝은 타이머 `unhold` |
| A7: 같은 벡터의 listing은 `repair_union`(fullIn 없음, `ack_need ⊔= vs`) | 그대로. 가져올 것(`lost_wants`)은 도달 가능한 모든 상태에서 비어 있다(`lost_empty`) |
| G3: `screen_sender` | 받아들인다고 가정(정직한 같은 세대, `Epochs.never_screened`) |
| 체크섬·수리·`Diverged` | 뺐다. 정직한 시스템에서 비교가 수리를 부르지 않음은 `converge`(`SReach2.converge`) |
| 기기 id | 처음부터 서로 다르고, 교체(직접·전달 중)는 아무도 쓰지 않고 본 적 없는 id로(`Fresh`; 코드의 무작위 id, `Identity.u3_clean`) |

`want`의 즉시 답(`serve_fetches`), `acks_due`, flush 뒤의 listing은 `Engine.lean`처럼 따로 떼어 낸 걸음이다(순서를 더 허용한다). 이 표에 없는 코드 걸음(delta 적용 실패, 얼린 기기, 더 좁은 `Ready`, ackOwed 없는 ack, 호스트 순서, PWA 내구 벡터, rotate 오류)은 §4-2.

## 2. 다시 세운 것 (Y1과 불변식)

| 정리 | 내용 |
|---|---|
| `LStep.refines`, `SReach2.reach`, `vers_eq`, `converge` | 어떤 걸음도 레플리카를 그대로 두거나 `Store.lean`의 전이 하나로 바꾼다(Y1, 지금 코드) |
| `SReach2.ha` (`HA`) | 메시지는 보낸 기기의 지금 벡터 이하(hello·ack는 `dv ≤ V`), 받는 중인 listing·나간 listing도. `need ≤ V`. id는 서로 다르고 자기 항목 = 카운터, 남이 본 내 id의 dot ≤ 카운터 |
| `SReach2.no_rot` | 정직한 시스템의 어떤 메시지도 받는 쪽을 교체시키지 않는다 |
| `SReach2.inv2` (`PI`, `DueN`) | 연결마다: 대칭, 내려간 세션은 비어 있음, hello가 처리되기 전에는 채널 맨 앞, `no_gap`(`Inv2.no_gap`), 믿음 ≤ 상대 벡터 ⊔ 전송 중인 delta, 전체 대조 파이프라인(받는 중이면 want/빚진 want/답이 어딘가에 있음), **나간 listing이 끝나는 길**(마지막 listing이 그것이거나, 상대가 그것을 받는 중이거나, 상대가 적용하고 `need ≥ L`로 ack를 빚졌거나, `≥ L`인 ack·hello·`full_req`가 돌아오는 중이거나, listing이 예정) |

마지막 항목이 `notes/engine.md`가 막혔다고 적은 "ack 벡터 ≥ listing 벡터"다. A1 이후 ack는 flush 뒤 `dv ≥ need`를 실으므로 성립한다.

## 3. Y2 (`Engine2Progress.lean`)

**설정 (`quiet_progress`의 전제).** 도달 가능한 상태에서 시작해, 두 기기 x, y의 연결이 계속 올라 있고(`hup`), 모든 걸음이 그 연결의 걸음(`PairLbl`: x–y 사이 전달, delta 타이머, 빚진 want 답하기, 예정된 listing, flush 뒤 ack, 보류 끝, flush, tomb 정리)이거나 x·y를 건드리지 않는 다른 기기의 걸음(`Away`)이다. 즉 x·y는 커밋·교체·stall·보류 요청을 하지 않고 셋째 기기와 주고받지 않는다. **H6 (`Fair`)**: 계속 유용한(`Useful`) 연결의 걸음 종류는 결국 일어난다(메시지 전달, 타이머, flush, 보류 끝).

**결론.** 어떤 시점에 두 벡터와 버전 집합이 같다.

| 정리 | 내용 |
|---|---|
| `not_stuck` | 연결이 올라 있고 유용한 걸음이 없으면(`¬ Busy`: 전송 중인 것 없음, 내구 대기 없음, 보류·빚진 ack·빚진 want·예정 listing·보낼 delta 없음) 두 벡터가 같다. 즉 도달 가능한 어떤 상태도 다른 벡터로 멈춰 서지 않는다 |
| `busy_useful` | 그 반대: 바쁜 연결에는 유용한 걸음 종류가 있다 |
| `mu`, `lexLt_wf` | 측도(사전식 5성분): (1) U(시작 때 두 벡터의 합) 아래 두 벡터의 부족분, (2) 전송 중인 hello, (3) 지평선 부족분 Σ(V−H), (4) 예정된 `NeedFull`(H ≰ 믿음) 수, (5) 가중합: 낡은 항목 ×6(벡터가 바뀐 뒤 만들어진 것이 아닌 listing·want·빚진 want·답·받는 중인 listing) + 전체 대조 회차 ×4 + 단계 무게 + 믿음 부족분 ×4 + 전송 중인 delta·ack, 빚진 ack·보낼 delta·보류·내구되지 않은 dot·flush되지 않은 벡터 |
| `deliver_dec` | x–y의 **모든** 전달은 측도를 엄격히 줄인다(메시지 8종, 각 분기) |
| `tick_dec`, `serve_dec`, `listDue_dec`, `ackDue_dec`, `unhold_dec`, `durable_dec`, `prune_dec` | 유용한 지역 걸음도 줄인다 |
| `qstep` | 허용된 모든 걸음은 측도를 줄이거나 연결의 모습(두 기기의 V·H·버전·카운터·내구·`dv`·`need`·서로의 세션, 두 채널)을 그대로 둔다 |
| `quiet_progress` | **Y2** |

**상한.** 유용한 걸음 수는 시작 상태의 `mu`에서 내려가는 사슬의 길이로 묶인다(잘 정초된 사전식 순서). 성분마다 숫자로 바꾼 하나의 상한은 증명하지 않았다: 높은 성분이 줄 때 낮은 성분(낡은 항목 수, 믿음 부족분)이 다시 커질 수 있어, 숫자 상한에는 그 증가량의 상한이 따로 필요하다.

전체 대조 고리(listing → want → data/gone → `Missing` → `full_req`)가 끝나는 이유: 두 벡터가 그대로인 동안 이 연결에서 새로 만든 listing·want는 "신선"하고, 신선한 listing의 want에 대한 신선한 답은 반드시 적용된다(`Missing`이면 둘 중 하나가 낡았다 — 증명의 핵심 분기). 낡은 항목 수는 벡터가 바뀔 때만 늘고, 그때는 성분 (1)이 준다.

## 4. 빠진 것 (정확히)

1. **셋째 기기.** x나 y가 다른 기기와도 연결된 실행은 정리 밖이다. 이유: F1(ack를 준비된 모든 피어에게)과 전달(forward) 때문에 x–z의 활동이 x→y 채널에 ack를 끝없이 넣을 수 있고(x–z가 끝없이 오르내리면), 그러면 x–y만 보는 측도가 오르고, 측도를 전역으로 잡아야 한다(모든 연결의 측도의 합 + 각 연결의 공정성). 지금 모델과 불변식은 그대로 쓸 수 있고, 걸음 분석을 연결마다 반복하면 된다고 본다(증명 안 함).
2. **조각.** 전송 하나 = 메시지 하나. 조각이 섞이면 생기는 F2의 "두 번째 따라잡기를 버리고 따라잡기가 끝나면 다시 hello" 길은 모델에 없다. 그 길은 셋째 기기가 있을 때만 생긴다(1과 함께).
3. **D3 전제**(코드 읽기, PROTOCOL §12.2): stall(조각 지연 < 60초), 1 GiB 미만. 모델에서 stall은 설정에서 빠진다.
4. 숫자 상한(§3).

## 4-2. 모델에 없는 코드 걸음·차이 (읽기 대조; 증명 아님)

`sync/src/machine.rs` 줄 번호는 대조한 때의 것이라 지금 코드와 조금 어긋날 수 있다. 아래는 모델의 걸음 목록에 없는 것이다. 증명된 `inv2`·`no_gap`·`not_stuck`은 이 경로를 다루지 않는다.

1. **delta 적용 실패.** `:2258-2274`: `Err(_) if no_space(...)`이면 delta를 버리고 ack도 hello도 보내지 않는다. 나중에 `space_wait`(`:999`)가 풀리면 모든 피어에 hello. 일반 오류는 `rehello`(`REHELLO_MS` 2000ms 제한). 보낸 쪽 `opt_v`는 이미 그 delta를 포함하므로 모델의 `PIp.bel`·`no_gap`은 이 상태를 만들지 않는다(추정). 보낸 쪽 `send_delta`의 일반 `Err`(`:2072-2075`)는 `dirty_at = None`만 하고 보내지 않아 `DueN`도 깬다(추정: 모델의 걸음에 이 "보내지 않음"이 없다).
2. **`serve_frozen` 엔진**(얼린 기기). 모델에 없다. 받은 메시지 중 hello·docs·ack·full_req·full_want·blob_want·blob_range·fetch_url만 처리하고 나머지는 버린다(`:1606-1609`). hello 팔의 `rotate`를 건너뛴다(`:1688`). `compare`는 비교·수리를 하지 않는다(`:1963`). 머무는 방 판정이 다르다(`lingering`, `:1162-1166`).
3. **`Ready`가 더 좁다.** 모델의 `Ready` = 연결 + hello. 코드 `Peer::ready()`(`:419-421`)는 `ignored`·`docs_only`·`too_large`로 더 거른다. 한 번 걸리면 그 세션에서 다시 준비되지 않는다. 정직한 같은 세대 가정이 이 경우를 덮는다(추정).
4. **`ackOwed` 없이 나가는 ack.** `acks_due`(`:2132-2141`)는 apply 뒤 hello한 피어에게도 보낸다(`ready()`인 모든 피어, hold 포함). `send_holds`(`:2166-2176`)와 `catchup_done`(`:2186-2195`, 적용하지 못한 경우)도 ack를 보낸다. 모델의 ack는 `ackOwed` 세션에만 나간다.
5. **호스트 순서 가정.** 호스트가 `peer_up`을 메시지보다 먼저 넣어야 한다는 가정이 어디에도 적혀 있지 않다. `:877-881`은 모르는 피어의 메시지를 버린다(`contains_key` 검사). `native.rs`는 지킨다(읽기로 확인).
6. **PWA `wasm`의 내구 벡터.** `track_durable_vector`를 부르는 곳은 `store/src/lib.rs`(`:1000`, `:1423`)와 테스트뿐이고 `wasm/src/sync.rs`에는 없다. 그래서 PWA의 `hello_vector()`는 `dv`가 아니라 현재 V에서 자기 항목만 자른 것이다. 웹은 어떤 동작 전에도 journal을 기다린 뒤 acts를 실행하므로(`web/js/1c-sync.js` 168–172행) 모델의 "apply 직후 durable"과 맞는다고 본다(증명 아님).
7. **hello 팔의 `host.rotate()` 오류**(`:1688-1694`): 오류를 `error`로 보고하고 재시도 없이 반환한다.
8. 체크섬 쪽 문서 정정은 별도 과제(restore_lost)에 있다.

## 5. 연결 테스트 (`sync/tests/model_progress.rs`)

`model_engine.rs`의 하니스를 복사해(그 파일은 고치지 않음) 조용한 단계를 정리의 설정대로 돌린다: 무작위 단계(커밋, tomb 한도 1–3, 끊김·재연결, 늦은 flush, 교체) 뒤 0–1 연결만 올리고 나머지는 내린 채, 공정한 무작위 스케줄(전달·flush·타이머). 매 걸음: 측도의 관찰 가능한 앞 세 성분(벡터 부족분, 전송 중인 hello, 지평선 부족분)이 사전식으로 오르지 않음, U가 상한으로 남음, 그리고 하니스의 기존 검사(`Step.refines`, `Hon`, 게이트, `no_gap`). 정지(전송 중인 것·예정 flush 없음, 마감 지난 타이머가 아무것도 보내지 않음)마다 벡터·체크섬이 같음(`not_stuck`). 결과와 돌연변이는 `README.md` §11.
