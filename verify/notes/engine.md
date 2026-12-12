# 동기화 엔진: 저장소 모델을 벗어나지 않음(Y1), 진행(Y2), 사슬(Y3), 어긋남 보고(Y4), ack(Y5)

`OBLIGATIONS.md`의 Y1–Y5를 모델링하고 증명한 것. 모델: `SyncModel/Engine.lean`(엔진 모델, Y1), `EngineInv.lean`(정직한 메시지, Y4·Y5), `EngineProgress.lean`(믿음 불변식, Y2), `EngineDigest.lean`(내용을 가진 Y4, Y3). 연결 테스트: `sync/tests/model_engine.rs`.

모델은 `sync/src/machine.rs`의 **레코드 동기화** 부분이다. 기기마다 레플리카(`Store.lean`의 `State` 그대로), 기기 id, 자기 dot 수(`ctr`), 내구 표시(`dur`), 피어마다 세션(`up`, `hello`, 믿음 `opt` = `opt_v`, `dirty` = `dirty_at.is_some()`, `fullOut`, `listingDue`, `fullIn`, `owe`, `repairing`, `diverged`)을 둔다. 네트워크는 방향마다 FIFO 목록 하나다. 연결이 끊기면(`down`, 그리고 모든 교체) 양쪽 방향이 비고 양쪽 세션이 처음으로 돌아간다(PROTOCOL §6.3: `PeerDown` 뒤에는 옛 연결의 것이 오지 않는다).

메시지는 코드의 메시지가 정하는 것을 모델 값으로 나른다: delta = (`for`, 그것을 만든 보낸 쪽의 상태). 코드는 `b.delta_for(for)`의 레코드와 `vs = b.V`를 보내는데, `Store.delta`가 `b`에서 읽는 것이 정확히 그것이다. listing = 보낸 쪽의 상태. `want`/`data`는 dot 집합. 체크섬은 버전 집합 자체로 둔다(정직한 체크섬; 내용과 충돌은 `EngineDigest.lean`).

`Step`의 생성자 하나가 `Machine::handle`의 입력 하나(또는 그 일부)다: 메시지 전달(`deliver`), delta 타이머(`tick` = 피어 하나에 대한 `send_due`), 빚진 `full_want` 하나에 답하기(`serve`), flush 뒤의 listing(`listDue`), flush 끝(`durable`), 로컬 커밋(`commit`, `Changed` 포함), tomb 정리(`prune`), `PeerUp`(`up`), `PeerDown`(`down`), 기기 id 교체(`rotate`), stall 재시작(`stall`). `send_due`를 그것을 부른 처리기(hello, ack, durable)에서 떼어 냈으므로 코드보다 많은 순서를 허용한다(적지는 않다).

## 결과

| 명제 | 결과 | 정리 |
|---|---|---|
| Y1 | 증명됨 | `Step.refines`, `Step.good`, `SReach.reach`, `SReach.vers_eq`, `SReach.converge`, `SReach.no_resurrection` |
| Y2 | **일부 증명**: gap 없음(다시 hello 고리 없음), 수리 고리 없음, delta 핑퐁 없음, 조용한 연결은 다른 벡터에 머물지 않음. 모든 순서에 대한 걸음 수 상한(측도)은 증명하지 못했다(아래) | `SReach.no_gap`, `SReach.deliver_delta`, `SReach.compare_quiet`, `SReach.no_diverged`, `tick_raises`, `SReach.quiet_equal` |
| Y3 | 증명됨(저장소 층, 기기 수 임의, 만남 순서 임의) | `Chain.converge`, `Chain.hub`, `Chain.flows_vle`, `Chain.flows_append`, `Chain.flows_mem` |
| Y4 | 증명됨. 보고는 건전하고, 정직한 실행에서는 보고도 수리 요청도 없다. 단 모델의 `again` 가지는 손상된 쪽의 유실을 건강한 쪽의 삭제로 퍼뜨린다(아래). 지금 코드에는 그 가지가 없다: 보내는 곳이 없고, 받으면 합집합으로 처리한다(README §9 A7 행, §11 `lost_empty`; 되살림의 대가는 VERIFY_FINDINGS A7) | `Y4.sound`, `Y4.no_report_if_unique`, `Y4.detect`, `Y4.again_drops`, `SReach.no_diverged`, `SReach.compare_quiet` |
| Y5 | 쓰인 그대로는 **거짓**(데스크톱은 fsync 전에 ack한다). 고친 명제("적용한 것만 ack한다")를 증명 | `SReach.ack_applied` / Rust 반례 `ack_goes_out_before_the_delta_is_durable` |

모든 정리에 `sorry`가 없고, `#print axioms`는 `propext`, `Classical.choice`, `Quot.sound`만 보인다(`Y4.again_drops`는 `propext`, `Quot.sound`).

### Y1 엔진은 저장소 모델을 벗어나지 않는다 (`Engine.lean`)

| 정리 | 내용 |
|---|---|
| `Step.refines` | 엔진의 한 걸음은 각 레플리카를 바꾸지 않거나 `Store.lean`의 전이 하나(`StoreStep`)로 바꾼다: 커밋, 정리, delta(받는 쪽의 지금 벡터가 `for`를 덮고(`Gap`), 보낸 쪽이 만들 때의 상태가 `Reach`이고 그 `H ≤ for`(`NeedFull`)), 전체 대조(보낸 쪽의 listing 상태가 `Reach`). |
| `Step.good` | 불변식 `Good`: 모든 레플리카, 받는 중인 모든 listing, 전송 중인 모든 delta·listing이 위 조건을 지킨다. 믿음(`opt`)이 틀려도, delta가 만들어진 뒤 양쪽에 다른 커밋·다른 피어의 delta가 끼어도, 전달(forwarding)이어도, 연결이 끊겨 받던 것이 버려져도. |
| `SReach.reach` | 엔진의 모든 실행에서 모든 레플리카가 `Reach`다. 그래서 `Reach.vers_eq`, `converge`, `no_resurrection`, `concurrent_survives`가 엔진의 모든 실행에서 성립한다(`SReach.vers_eq`, `SReach.converge`, `SReach.no_resurrection`). |

안전성은 믿음에 기대지 않는다: 받는 쪽은 적용할 때 `Gap`을 보고, 보낸 쪽은 만들 때 `NeedFull`을 본다. 전체 대조의 `want`는 listing을 받은 때의 벡터로 계산되고 적용은 그 뒤의 벡터로 하지만, `apply_full`이 적용할 때 다시 본다(`needed`; 모자라면 `Missing` → `full_req`). 나중에 온 `full_data`(옛 want의 답)도 dot이 한 쓰기를 뜻하므로 결과를 바꾸지 않는다.

### Y5 ack (`EngineInv.lean`)

| 정리 | 내용 |
|---|---|
| `SReach.ack_applied` | 전송 중인 `ack {v, digest}`는 보낸 기기가 지금 가진 것보다 많이 말하지 않는다(`v ≤ V`), 체크섬은 그 벡터를 정확히 가진 도달 가능한 상태의 것이다. 기계는 `after_apply`에서 적용과 같은 걸음에 ack한다. |
| Rust `ack_goes_out_before_the_delta_is_durable` | **반례.** 받는 쪽의 ack는 delta의 dot을 덮는데, 그 기기의 "디스크"(마지막 flush의 상태)에는 그 dot이 없다. |

**Y5가 거짓인 코드 경로(데스크톱):** `machine.rs` `apply_delta` → `StoreHost::apply_delta_owned` → `Store::apply_delta_owned`(`store/src/lib.rs`)가 저널에 단위를 `write`만 하고(fsync 없음) 돌아온다 → `after_apply` → `ack`가 같은 호출의 행동으로 나가고 `native.rs` `act`가 바로 보낸다. fsync는 백그라운드 writer가 `fsync_every`(0.4초)마다, 또는 `Flush` 행동 때 한다. 그 사이 전원이 나가면 ack한 delta를 잃는다.

결과: 세션 믿음은 문제없다(재시작하면 새 세션이 hello로 시작하고, 아래 `no_gap`이 다시 성립한다). 문제는 **`safe_v`**다: 캐시 기기는 보관 기기의 ack·hello·delta `vs`를 `learn_archive`로 합치고, `safe_v`는 줄어들지 않으며 저장된다. 보관 기기가 ack 뒤 0.4초 안에 전원을 잃으면, 캐시는 그 레코드를 "보관 기기에 있음"으로 계속 센다(`local_only`에서 빠짐, F2의 레코드 부분). 캐시가 살아 있으면 다음 연결에서 보관 기기의 hello가 더 작은 벡터를 보여 delta로 다시 보내지만, 그 전에 캐시를 잃으면 "이 기기에만 있음 0"인 채로 잃는다. hello도 남의 dot은 내구 여부와 무관하게 광고한다(`hello_vector`는 자기 항목만 자른다). **실제 버그(작은 창)이거나, Y5의 전제("ack는 내구성을 뜻하지 않는다")를 문서와 F2에 적어야 한다.** 고치지 않았다. 웹은 `ARCHITECTURE.md` §8이 "같은 호출의 행동이 나가기 전에 저널된다"고 말하지만, 이 작업에서 확인하지 않았다.

### Y4 어긋남 보고 (`EngineInv.lean`, `EngineDigest.lean`)

| 정리 | 내용 |
|---|---|
| `SReach.no_diverged` | 정직한 시스템(dot이 쓰기 하나를 뜻함)의 모든 실행에서 어떤 기기도 피어를 `Diverged`로 표시하지 않는다. |
| `SReach.compare_quiet`, `compare_honest`, `endCheck_honest` | 전송 중인 hello/ack의 체크섬 비교는 수리(`full_req`)를 요청하지 않는다. 전체 대조 끝의 검사도 `again`이나 보고를 내지 않는다. 같은 벡터면 `converge`로 같은 버전이기 때문이다. 그래서 수리 고리는 정직한 실행에 없다. |
| `Y4.sound` | 내용을 가진 모델(버전 = (dot, 내용), 체크섬 = 아무 함수): `finish_full`이 보고하면(벡터 같음, 체크섬 다름, `same_versions`) 버전 집합이 다르고, 더 나아가 양쪽이 가진 dot 하나가 서로 다른 내용을 가진다. |
| `Y4.no_report_if_unique` | 두 레플리카가 `Reach`이고 내용이 dot마다 하나(`pay`)면 보고되지 않는다. 즉 보고는 유일성 위반(U1)이나 손상을 뜻한다. |
| `Y4.detect` | 체크섬이 단사면, 같은 벡터에서 버전 집합이 다르면 체크섬이 다르다(`compare`가 수리를 요청한다). |
| `Y4.again_drops` | `again` 가지: 버전 `x`를 덮지만 잃은 레플리카의 listing을 건강한 레플리카가 받아들이면, 건강한 쪽도 `x`를 버린다. |

**실제 체크섬은 단사가 아니다:** 두 32비트 레인에서 버전마다의 해시(FNV 계열)를 더한 것이다. 대칭차의 해시 합이 두 레인 모두 0이 되는 차이는 못 본다(무작위로는 약 2⁻⁶⁴, 일부러 만들기는 쉽다: H8 밖).

**`again`은 손상을 삭제로 퍼뜨린다:** 같은 벡터에서 한쪽에 없는 버전은 `converge`에 의해 확실히 손상이다(정상 실행에서는 생길 수 없다). 그런데 수리는 그 버전을 손상된 쪽에 되살리지 않고 건강한 쪽에서도 지운다. PROTOCOL §12.4가 그렇게 적고 있으므로(의도된 동작) 코드와 문서는 맞다. 다만 "손상을 고친다"가 아니라 "잃은 것에 맞춘다"이고, 사용자 데이터의 살아 있는 버전이 건강한 기기에서도 사라진다는 점을 저니 D1에 적어야 한다.

### Y2 진행 (`EngineProgress.lean`)

| 정리 | 내용 |
|---|---|
| `SReach.no_gap` | 모든 도달 가능한 상태에서, 채널 맨 앞의 delta는 받는 쪽이 보낸 쪽의 hello를 이미 받았고 받는 쪽 벡터가 그 `for`를 덮는다. |
| `SReach.deliver_delta` | 그래서 그 delta의 전달은 언제나 적용이다(다시 hello가 아니다). |
| `NG`, `SReach.ng` | 믿음 불변식: 전송 중인 delta마다 `for ≤ 받는 쪽 V ⊔ (앞선 delta들의 vs)`; 보낸 쪽의 믿음 ≤ 받는 쪽 V ⊔ 전송 중인 delta들의 vs(listing이 나가 있으면 그 벡터를 더해서); 연결은 대칭이고, 열리지 않은 세션은 아무것도 나르지 않으며, 받는 쪽이 hello를 처리하기 전에는 그 hello가 채널 맨 앞에 있다. |
| `tick_raises` | delta는 보낸 쪽 벡터가 믿음 아래가 아닐 때만 나가고 믿음을 엄격히 올린다. 믿음은 `NG`로 두 벡터의 합 아래에 있으므로, 믿음이 다시 설정되기(hello, listing) 전까지 delta 수는 `Σ_j T j` 이하다(빈 전달은 건너뛴다). |
| `SReach.quiet_equal` | 연결이 열려 있고, 둘 사이에 전송 중인 것이 없고, 어느 쪽 listing도 나가 있지 않으면, 한쪽에 delta가 예정되어 있거나(`tick` 가능) 두 벡터와 버전이 같다. 조용한 연결은 다른 벡터인 채로 쉬지 않는다. |

**증명하지 못한 것:** 쓰기가 멈춘 뒤 모든 순서에서 유한한 걸음 안에 위 조용한 상태에 닿는다는 것(측도). 생각한 측도는 사전식 (벡터·지평선의 남은 양 + 전송 중인 hello + 내구화되지 않은 dot, `NeedFull` 지시자 수, 전체 대조 단위들의 무게, 믿음의 남은 양 + delta·ack·dirty 무게)이다. 막힌 곳은 전체 대조 고리다: listing → want → data/gone → (`Missing`이면) full_req → listing. 이것이 줄어든다는 것을 보이려면 want/owe/data에 어느 listing의 것인지(유령 상태)를 붙이고, 한 채널의 listing 순서와 반대 채널의 want 순서 사이의 FIFO 불변식이 필요하다(옛 want의 답이 새 listing에 세어져 `Missing`이 나는 경우: 옛 listing의 벡터 < 새 listing의 벡터임을 보여야 한다). 또 `fullOut`(나간 listing이 delta를 막음)이 결국 풀린다는 것은 ack 벡터 ≥ listing 벡터를 요구하고, 이것은 내구성 게이트("남이 내 내구되지 않은 dot을 갖지 않는다", 연결 테스트가 매 걸음 확인)에 기댄다. 둘 다 모델에 넣지 않았다.

**H6(공정성):** `quiet_equal`과 `no_gap`은 공정성을 쓰지 않는다(안전성 명제). 진행을 말하려면 "가능한 걸음은 결국 일어난다"(메시지 전달, flush 완료, 타이머)를 가정해야 하고, 그 가정은 모델에 공리로 두지 않았다.

**코드에서 찾은 진행의 구멍(정직한 실행에서는 생기지 않음, 전제로 적을 것):**

- `rehello`는 2초 안의 두 번째 hello를 버리고, 다시 시도하는 타이머가 없다. `Gap`, 조립 실패(`Broken`), 적용 오류 뒤 2초 안이면 그 피어에 대해 아무것도 다시 시작하지 않는다(보낸 쪽에 새 쓰기가 없으면 벡터가 다른 채로 멈춘다). `no_gap`이 정직한 실행에서 `Gap`이 없음을 보이므로 정직한 실행에서는 닿지 않는다. 조립 실패는 한 전송이 `MAX_ASSEMBLED`(1 GiB)를 넘을 때 생기고, 그러면 hello → 같은 크기의 delta → 실패 → hello …가 끝없이 돈다. **전제: 모든 delta·listing은 1 GiB 미만.**
- stall: 조각 하나가 `stall_ms`(60초) 안에 오지 않으면 처음부터 다시 한다. 192 KiB 조각을 60초에 못 나르는 링크(약 3 KB/s)에서는 영원히 다시 시작한다. **전제: 조각의 지연은 `stall_ms`보다 작다.** 모델에서 `stall`은 결함으로 두었다.
- listing을 보낸 쪽이 계속 쓰면(받는 쪽 왕복보다 자주 목록의 버전을 대체하면) `full_gone`/`Missing` 재시작이 끝나지 않는다. Y2의 "쓰기를 멈추면" 전제가 이것을 뺀다.
- `durable()`은 미뤄 둔 listing을 빚진 `full_want` 답보다 먼저 보낸다. 그러면 옛 want의 `full_data`가 새 listing의 답으로 세어져 `Missing` → `full_req` 한 바퀴를 낭비할 수 있다. 고리는 아니다(증명하지 않음, 코드 읽기).

### Y3 사슬 (`EngineDigest.lean`, 저장소 층)

| 정리 | 내용 |
|---|---|
| `Chain.flows_vle` | 만남 목록 `ms`(`(i, j)` = `i`가 `j`의 상태를 받아들임: delta, `NeedFull`이면 전체 대조)에서 `z`의 상태가 시간 순서를 지키는 경로로 `x`에 닿으면(`Flows`), `x`는 끝에 `z`가 처음 가진 모든 것을 갖는다. |
| `Chain.converge` | 모든 기기의 상태가 모든 기기에 닿으면, 모두 같은 벡터(모든 벡터의 합)와 같은 버전(그 `live`)으로 끝난다. 기기 수와 순서는 임의다. |
| `Chain.hub` | 모두가 허브 하나를 (아무 순서로) 만나고 다시 만나면 모두 같아진다. 허브 말고는 서로 만난 적이 없어도. |
| `Chain.flows_append`, `flows_mem` | 경로는 이어 붙일 수 있고, 목록 어디에든 있는 만남 `(i, j)`는 `j`를 `i`로 나른다. |

엔진 층에서는 링크마다 `quiet_equal`이 성립하고, 연결 테스트의 조용한 단계 절반은 줄(0 – 1 – 2 – 3, 양 끝은 만나지 않음)이다.

## 모델의 가정과 범위

- **dot 유일성**(`ev`가 함수)은 `Store.lean`처럼 가정이다(U1). 커밋은 `V[id] = ctr`일 때만(`NeedRotation`이 아닐 때) 일어나고 dot은 `(id, V[id])`다.
- **조각:** delta·listing 조각(`delta`/`delta_end`, `full`/`full_end`)은 모델에 없다. 한 전송은 메시지 하나다. 그 근거(한 연결 안에서 조립기는 온전한 전송만 낸다)는 Lean으로 증명하지 않았고, 연결 테스트가 작은 `delta_bytes`(200–600바이트)로 조각을 내면서 "적용되는 모든 delta는 어떤 보낸 쪽의 `delta_for` 출력과 정확히 같다"를 매번 확인한다. 1 GiB 상한(`over`)도 없다.
- **연결 끊김은 양쪽에서 원자적이다.** 실제로는 한쪽이 먼저 `PeerDown`을 받지만, 그 사이에 하는 일은 죽은 연결로 보내는 것뿐이라 결과가 같다.
- **시간 없음:** 타이머(전달 지터, stall 60초, 수리 백오프, 다시 hello 2초)는 비결정적 걸음이다. 다시 hello가 통과하는지는 매개변수 `rh`, 수리는 즉시 요청, stall은 아무 때나.
- `full_want`의 4,000 dot 나누기, `MAX_OWED`, 파일(blob) 흐름, `fetch_url`, 역할, `safe_v`는 모델에 없다.
- **교체:** 아무 id `d`(`V d = 0`)로, `check_device`처럼 그 기기의 모든 세션과 채널을 버린다. 전역 신선함은 가정하지 않는다(Y1·Y4·Y5에는 필요 없다).
- **체크섬:** 엔진 모델에서는 버전 집합(정직하고 단사). 실제 체크섬의 충돌은 `EngineDigest.lean`.
- 악의적인 피어(H8 밖)와 `Gap`·`Missing` 외의 오류(`Collision`, `Kind`, `Malformed`)는 모델에 없다.
- **내구성:** `dur`는 자기 dot의 내구 표시이고, `durable`은 아무 때나 일어날 수 있다. hello/ack는 `adv`(자기 항목을 `dur`에서 자른 벡터)와, 모든 자기 dot이 내구적일 때만 체크섬을 광고한다. 전원 차단·복구는 모델에 없다(D·U의 범위).
- 코드보다 많은 동작을 허용한 곳(`send_due` 분리, `prune` 아무 때나, `durable` 아무 때나, `stall` 아무 때나)이 있다. 안전성 정리는 그만큼 강하다.

## 연결 테스트 (`sync/tests/model_engine.rs`)

실제 `Machine` 3–4대를 메모리 호스트(게이트가 켜진 `Replica`, flush 때의 "디스크" 사본)로 돌린다. 네트워크는 모델대로: 방향마다 FIFO, 아무 큐나 다음에 처리(임의 지연), 연결 통째 끊김(양쪽 `PeerDown`, 전송 중인 것 버림), 다시 연결, `Duplicate`로 교체. 사건: 커밋(레코드 4개에 put/delete, tomb 한도 1–3이라 지평선이 움직이고 `NeedFull`이 난다), 전달, 타이머, 늦게 답하는 flush, 호스트가 스스로 하는 flush.

매 걸음 확인하는 것:

- (a) `Step.refines`: 레플리카는 호스트를 통해서만 바뀐다. 적용되는 delta는 어떤 보낸 쪽의 `delta_for(for)` 출력과 정확히 같고(온전, 섞이지 않음, 바뀌지 않음), 만들 때 `H ≤ for`, 적용할 때 `for ≤ V`. 적용되는 listing은 어떤 보낸 쪽의 `listing()` 출력이고, 받아 온 버전은 그 dot으로 실제 쓰인 버전이다. 모든 레플리카가 `Store.lean`의 `Inv` 전부를 지킨다(`model_refinement.rs`와 같은 검사).
- (b) `Hon`: hello/ack는 보낸 쪽이 가진 것보다 많이 말하지 않고, 체크섬은 전체 벡터와 함께만, 그 상태의 체크섬으로. 적용한 호출이 보낸 ack는 적용한 `vs`를 덮는다(Y5의 기계 부분). 아무도 다른 기기의 내구되지 않은 자기 dot을 갖지 않는다(게이트). `Gap` 없음(`no_gap`), 수리 없음(`compare_quiet`), `Diverged` 없음(`no_diverged`).
- (c) 진행: 무작위 단계 뒤 쓰기를 멈추고, 모든 링크를 열거나(반) 줄 모양 링크만 연다(반, Y3). 전송 중인 것도 예정된 것도 없을 때까지 돌린 뒤 모든 벡터와 체크섬이 같아야 한다. 걸음 수 상한 `quiet_bound`는 명시적 상한일 뿐 증명된 것이 아니다.

결과(150 seed × 400걸음, 기본값): 커밋 9,675, 전달 약 22,600, 연결 끊김 3,726, 교체 1,230, 적용된 delta 3,481, 전체 대조 917, listing 1,697. 조용한 단계의 최대 걸음 97(상한 최대 8,172). `Gap`, 수리, `Diverged`, 위반 0. 디버그 빌드로 약 40–70초.

**테스트가 버그를 잡는지:** `sync/src/machine.rs`에 버그를 하나씩 넣고(되돌림, 커밋하지 않음) 20 seed로 돌렸다. 모두 seed 0에서 실패했다.

| 넣은 버그 | 실패 |
|---|---|
| M1 `for` 확인 없이 delta 적용(`apply_delta`에서 `d.for_v`를 비움) | "applies a delta no sender made (partial, mixed or altered)" |
| M2 적용 전에 ack(`apply_delta` 앞에 `self.ack`) | "acks before what it applied is in its vector" |
| M3 `NeedFull`에서 listing을 보내지 않음(정리된 tomb을 전체 대조가 대신하지 않음) | 조용한 단계 뒤 "not converged" |
| M4 hello에서 믿음을 내 벡터와 합침(`opt_v = v ⊔ 내 V`) | "a delta hit a gap (no_gap)" |
| M5 적용 뒤 보낸 피어에게만 전달(forwarding 없음) | 줄 모양 조용한 단계 뒤 "not converged" (모든 링크를 여는 조용한 단계만 있을 때는 통과했다: 그래서 줄 모양을 넣었다) |

## 실행

```sh
cd verify
lake build                         # 또는 lake build SyncModel.EngineProgress SyncModel.EngineDigest

cargo test -p gleanash-sync --test model_engine -- --nocapture
# ENGINE_SEEDS / ENGINE_STEPS 로 규모 조정
```
