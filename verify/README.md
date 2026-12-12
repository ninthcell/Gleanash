# 동기화의 형식 검증 (Lean 4)

동기화를 층으로 나눠 Lean 4로 모델링하고 증명한 것이다. 실제 코드가 각 모델대로 움직이는지는 연결 테스트(실제 코드를 무작위로 돌리며 모델의 불변식과 전이를 매 단계 확인하는 Rust·JS 테스트)가 확인한다. 명제 목록과 각 명제의 상태는 `OBLIGATIONS.md`, 증명이 찾아낸 코드 수정 목록은 `docs/VERIFY_FINDINGS.md`에 있다. 층마다의 자세한 기록(모델의 정의, 반례의 실행, 돌연변이 결과)은 `notes/`에 그대로 두었고, 아래 §3–§8은 그것을 모은 것이다.

| 층 | 코드 | 모델 | 연결 테스트 | 자세히 |
|---|---|---|---|---|
| 저장소: 어떤 버전이 남는가 | `core/src/store.rs` | `SyncModel/Store.lean`, `Necessity.lean` | `core/tests/model_refinement.rs` | §1 |
| 화면: 남은 형제 버전을 어떻게 합쳐 보여 주는가 | `core/src/merge.rs`, `hlc.rs` | `SyncModel/Merge.lean` | `core/tests/merge_model.rs` | §2 |
| 신원과 로컬 내구성 (U, D) | `store/src/lib.rs`, `store/src/disk.rs`, 웹 `1a-store.js` | `Identity.lean`, `IdentityNecessity.lean`, `Durable.lean`, `Tabs.lean` | `store/tests/identity_model.rs`; 브라우저 탭은 `web/tests/store_crash.mjs`(고정 이력, 무작위 아님) | §3, `notes/identity-durability.md` |
| 동기화 엔진 (Y) | `sync/src/machine.rs` | `Engine.lean`, `EngineInv.lean`, `EngineProgress.lean`, `EngineDigest.lean` | `sync/tests/model_engine.rs`; 지금 엔진의 진행은 `sync/tests/model_progress.rs`(§11) | §4, `notes/engine.md` |
| 파일 (F) | `sync/src/machine.rs`, `store/src/lib.rs`, 웹 `1a-store.js` | `Blobs.lean`, `BlobsCex.lean`, `BlobsKey.lean`, `BlobsTunnel.lean`, `BlobsProgress.lean`, `BlobsGrace.lean` | `sync/tests/model_blobs.rs` | §5, `notes/blobs.md` |
| 잠긴 폴더와 키 (V, K) | `core/src/merge.rs` (`Tree`, `view`), `src/session.rs`, `store/src/lib.rs`, `core/src/member/keychain.rs` | `Tree.lean`, `TreeBuild.lean`, `Locks.lean`, `Vault.lean`, `Keys.lean`, `KeyEpochs.lean`, `KindM.lean` | `core/tests/vault_model.rs`, `store/tests/library_folder.rs` | §6, `notes/vault-keys.md`, `notes/tree-build.md`, `notes/kind-m-key-epochs.md` |
| 사용자의 다섯 명제 (E) | 위 전부 | `UserProps.lean`, `Joint.lean`(저장소+화면 결합) | `core/tests/user_props.rs`, `web/tests/edit_buffer.mjs` | §7, `notes/user-props.md` |
| 중복 합치기 (G) | `core/src/dedupe.rs`, `merge.rs` | `Dedupe.lean` | `core/tests/dedupe_model.rs` | §8, `notes/dedupe.md`, `notes/dedupe-model.md` |
| 전송과 페어링 (P1–P5) | `docs/PROTOCOL.md` §2–§4, §9 (`net/src/`, `web/js/net.js`) | ProVerif 2.05 `proverif/hs.pvl`, `p1_p2.pv`, `p3.pv`, `p4.pv`, `p4b.pv`, `p5.pv` — 모두 실행, 증명됨(예상된 추측 공격만), `proverif/run.ps1` | 없음 | `notes/protocol-pv.md` |
| 연결 끊기 (R) | `core/src/member/`, `store.rs`의 세대 가드 | `Epochs.lean`, `Follow.lean`, `Secrecy.lean`, `Branches.lean`, `Dominance.lean`, `EpochStore.lean`, `EpochIssueSplit.lean` | `core/tests/member_model.rs`(무작위: 세대의 나무, 가드·가지·위조·전달, 매 단계 불변식); 따라오기의 다시 적용과 비밀성은 `core/tests/membership.rs`·`sync/tests/member.rs`가 시뮬레이션에서 단언(걸음마다 대조하지 않음); 두 걸음 발행은 무작위 테스트 없음(`src/safety_tests.rs` 대본 하나, `store/src/lib.rs` `hold_writes`) | §10, `notes/disconnect.md` |

모든 증명에 `sorry`가 없고, Lean 표준 공리(`propext`, `Classical.choice`, `Quot.sound`)만 쓴다(`#print axioms`; 일부 정리는 그 부분집합이다. 층마다의 기록은 `notes/`). `axiom`, `native_decide`도 없다.

**§1–§7의 모델은 연결 끊기(R1/R2)와 중복 합치기보다 먼저 만들어졌다.** 그 뒤 코드가 모델과 달라진 곳은 §9에 정리했다. 그 연결 테스트들은 세대 0에서만 돈다. 연결 끊기(§10)와 중복 합치기(§8)는 따로 모델이 있고, `member_model.rs`가 세대 1 이상에서 도는 첫 연결 테스트다.

## 1. 저장소 (`Store.lean`)

| 정리 | 내용 |
|---|---|
| `Reach.vers_eq` | 어떤 실행에서든(기기 수, 커밋·delta·전체 대조·tomb 정리의 순서와 조합 무관) 레플리카가 가진 버전 = `live V`, 즉 벡터가 덮는 put 중 덮인 다른 쓰기가 대체하지 않은 것. 가진 버전은 벡터만으로 정해진다. |
| `converge` | 벡터가 같으면 버전 집합이 같다(따라서 digest도 같다, `docs/ARCHITECTURE.md` §4.5). |
| `delta_vers_eq_full` | `Gap`·`NeedFull` 검사를 통과한 delta는 전체 대조와 같은 결과를 낸다. |
| `full_comm` | A←B 병합과 B←A 병합의 결과가 같다. |
| `no_resurrection` | 본 쓰기가 대체·삭제한 버전은 다시 살아나지 않는다. |
| `concurrent_survives` | 상대가 못 본 버전은 상대가 그 레코드를 지웠어도 살아남는다(동시 편집 > 삭제). |
| `sync_both_ways` | 두 기기가 한 번씩 양방향으로 주고받으면(delta, 거절되면 전체 대조) 벡터와 버전이 같아진다. |
| `rejoin` | 오래 꺼져 있던 기기 C(그사이 A·B가 tomb을 정리해서 전체 대조가 필요한 경우 포함)가 A와 주고받고, A가 B와 주고받으면 셋이 같아진다. 각자의 쓰기는 모두 남고 대체된 것은 남지 않는다. |
| `needFull_needed`, `gap_needed` | 두 검사 중 하나라도 빼면 벡터는 같은데 버전이 다른 실행이 실제로 생긴다(구체 반례). |

## 2. 화면의 병합 (`Merge.lean`)

문서 = 값과 스탬프(HLC)를 가진 필드들 + 추가·삭제 스탬프를 가진 원소들(태그, 폴더 소속). `merge`는 `merge_item`/`merge_folder` 그대로다. 필드마다 스탬프가 가장 큰 형제 중 dot이 가장 작은 것의 값을 쓰고, 스탬프는 합친다. `Hist`는 한 레코드에 쓰인 모든 버전이다. 각 쓰기는 버전 몇 개를 합친 것 위에 op 하나를 적용하고, 합친 것의 모든 스탬프보다 큰 새 스탬프를 찍는다.

정책: 같은 필드의 동시 편집은 스탬프가 큰 쪽이 이긴다. 수동 충돌 처리는 없다. 영구 삭제와 동시 편집이 만나면 편집이 이긴다(저장소 층 `concurrent_survives`).

| 정리 | 내용 |
|---|---|
| `Hist.uniq` | 어떤 이력에서든 한 스탬프는 한 값만 뜻한다. |
| `shown_is_latest` | 필드는 그 필드의 가장 늦은 스탬프의 쓰기 값을 보여 준다. |
| `merge_congr` | 형제의 순서는 상관없다. 같은 형제 집합이면 같은 화면이다. |
| `merge_collapse` | 편집이 형제를 하나로 합쳐도 화면은 바뀌지 않는다. |
| `seen_loses`, `write_wins` | 쓰기는 그것이 본 모든 쓰기를 이긴다. |
| `lost_only_to_later` | **정책 그 자체:** 어떤 필드에 쓴 값이 화면에서 사라지는 경우는, 같은 필드에 더 늦은 스탬프의 쓰기가 있을 때뿐이다. 다른 필드의 편집은 동시든 아니든 그 값을 가리지 않는다. |
| `add_lost_only_to_later_remove`, `remove_lost_only_to_later_add` | 태그·폴더 소속도 같다(동률이면 추가가 이긴다). |

## 3. 신원과 로컬 내구성 (U1–U6, D1–D5)

`Store.lean`의 정리는 모두 "dot 하나는 쓰기 하나"(`ev`가 함수)를 가정한다. 이 층은 그 가정을 지킨다는 장치(내구성 게이트, 앱 데이터의 표식, id 교체, 브라우저의 단일 쓰기)를 모델링한다. **결론:** 지금 코드의 표식 규칙으로는 U1이 거짓이다(구체 반례 두 개, 실제 `Store`에서도 재현). 규칙에 "지난 세션이 깨끗이 닫혔는가"를 더하면 U1이 성립하고, 그때 `Store.lean`의 가정이 실행 전체에서 성립한다. D3·D4에도 좁은 반례가 있다.

| 명제 | 상태 | 정리 |
|---|---|---|
| U1 | **코드 그대로는 거짓.** 고친 규칙으로 증명 (`VERIFY_FINDINGS` A9) | 반례 `copy_elsewhere_breaks_u1`, `restore_breaks_u1`. 증명 `u1_clean`, `no_dot_two_writes` |
| U2 | 증명 (어떤 표식 규칙에서도, 즉 지금 코드) | `u2_survives`, `gate_durable` |
| U3 | **코드 규칙은 거짓.** 고친 규칙으로 증명 (A9) | `u3_clean` |
| U4 | 증명 (Web Locks + 잠금 안의 catch-up) | `u4_single_writer`, `no_dot_twice`. catch-up을 빼면 반례 `catchup_needed` |
| U5 | 증명된 부분: 형제는 서로 다른 device id에서 온다 | `one_live_per_device`, `reach_own_ctx` |
| U6 | 증명 (지금 코드) | `u6_new_id_durable` |
| D1 | 증명 (바이트 단위) | `recover_prefix`, `recover_has_durable`, `truncate_exact` |
| D2 | 증명 | `snapshot_journal` |
| D3 | **코드의 sweep은 조건부.** 플러시 직후 sweep으로 증명 (A10) | 반례 `sweep_unflushed_breaks_d3`, 증명 `file_before_record` |
| D4 | **남은 길이 기록이 있으면 거짓.** 없을 때 증명 (D6) | 반례 `stale_len_breaks_resume`, 증명 `resume_prefix` |
| D5 | 증명 | `cut_inside_unit` |
| 보상 | 고친 규칙에서 증명 | `store_assumption_holds`, `exposed_converge` |

| 정리 | 내용 |
|---|---|
| `u2_survives` | 폴더가 자기 id로 보인(hello·delta) dot은 fsync된 앞부분에 있다. 그 뒤 어떤 전원 차단에서도 같은 id로 돌아오고 그 dot의 쓰기를 갖는다 |
| `gate_durable` | 실행 중인 저장소가 보일 수 있는 자기 dot(내구 표시 아래)은 모두 fsync된 앞부분에 있다 |
| `u6_new_id_durable` | 현재 id의 내구 표시가 0보다 크면 교체 단위가 fsync되어 있다. 어떤 전원 차단도 옛 id를 되살리지 않는다 |
| `copy_elsewhere_breaks_u1` | 커밋 → fsync 전에 폴더 복사 → 전원 차단으로 그 커밋 유실 → 복사본을 다른 컴퓨터에서 열면 교체하고 옛 id의 그 dot을 보임 → 원본은 카운터 = 표식이라 id를 유지하고 같은 dot을 다른 내용으로 씀 |
| `restore_breaks_u1` | 같은 시작에서, 원본이 같은 dot을 다시 쓰고 보이고 깨끗이 닫힌 뒤 옛 복사본을 제자리에 복원하면 id를 유지하고 옛 쓰기를 보인다 |
| `u1_clean`, `no_dot_two_writes` | `cleanRule`(깨끗이 닫힘 표시)에서는 전원 차단·강제 종료·복사·복원·다른 경로/컴퓨터에 놓기·저장소 삭제·동기화가 어떻게 섞여도 한 dot은 쓰기 하나다 |
| `u3_clean` | `cleanRule`이 id를 유지시킨(또는 새 id로 시작한) 프로세스의 다음 dot은 세상 어디에도 없다 |
| `store_assumption_holds` | `cleanRule`에서 매 시점, 하나의 이력 `ev`가 보인 모든 쓰기를 설명하고, 보인 모든 상태와 실행 중인 모든 레플리카가 `Reach ev`다. 따라서 §1의 정리가 그대로 적용된다 |
| `exposed_converge` | 어떤 두 기기가 보인 상태든 벡터가 같으면 버전이 같다 |
| `reach_replay` | 유효한 저널을 재생한 레플리카는 아는 쓰기와 덮는 dot이 정확히 같고 `Reach ev`다(`Store.lean`과의 연결) |
| `one_live_per_device` | 한 레플리카는 한 레코드에 같은 device id의 살아 있는 버전을 둘 갖지 않는다 |
| `u4_single_writer`, `catchup_needed` | 브라우저 탭들이 잠금 안에서 따라잡은 뒤에만 dot을 내면 한 dot으로 다른 두 쓰기를 보이지 않는다. 따라잡지 않으면 두 탭이 같은 dot을 쓴다 |
| `recover_prefix`, `recover_has_durable`, `truncate_exact` | 저널을 어느 바이트에서 자르든 복구는 온전한 단위들의 앞부분이고, fsync된 단위는 복구되며, 자른 뒤의 추가는 깨끗한 줄에서 시작한다 |
| `cut_inside_unit` | 단위 안에서 잘리면 정확히 그 앞까지 복구된다. 받은 delta는 전부 적용되거나 전혀 안 된다 |
| `snapshot_journal` | 스냅샷 + 이어지는 저널의 재생 = 전체 이력의 앞부분. 압축의 모든 충돌 지점이 여기에 든다 |
| `resume_prefix`, `stale_len_breaks_resume` | 길이 기록이 남아 있지 않으면 이어받기의 `[0, len)`은 보낸 쪽 바이트다. 이전 부분 파일의 기록이 남아 있으면 쓰레기 위에서 재개된다 |
| `file_before_record`, `sweep_unflushed_breaks_d3` | 파일을 먼저 쓰고 sweep이 플러시 직후에만 지우면 살아 있는 레코드의 파일이 있다. 메모리 상태를 보는 sweep은 fsync 안 된 삭제를 보고 지울 수 있다 |

연결 테스트 `store/tests/identity_model.rs`: 실제 `Store` 여러 개(실제 폴더와 표식, 앱 데이터 둘)와 피어 `Replica` 둘로 모델의 사건을 무작위로 섞고 매 단계 U1, U2/U6, D1/D2/D5를 확인한다. 코드가 `cleanRule`을 따른 뒤(A9) 세 반례 테스트는 뒤집었다: `copy_before_fsync_then_power_cut_shows_each_dot_once`, `restored_copy_after_a_power_cut_shows_each_dot_once`, `stale_length_record_never_resumes_on_garbage`. 무작위 실행은 전원 차단마다 새 id를 기대하고, fsync 안 된 꼬리를 깨뜨리기도 하며(D7), `IDENTITY_UNCLEAN=1`(열린 폴더를 아무 때나 복사)에서도 통과한다. 돌연변이: 표식의 `clean` 검사를 빼면 seed 0 step 1에서 실패.

## 4. 동기화 엔진 (Y1–Y5)

모델은 `sync/src/machine.rs`의 **레코드 동기화** 부분이다. 기기마다 레플리카(`Store.lean`의 `State`), 기기 id, 내구 표시, 피어마다 세션(믿음 `opt_v`, `dirty`, 전체 대조 상태 등), 방향마다 FIFO 채널. `Step`의 생성자 하나가 `Machine::handle`의 입력 하나(또는 그 일부)다.

| 명제 | 결과 | 정리 |
|---|---|---|
| Y1 | 증명됨 | `Step.refines`, `Step.good`, `SReach.reach`, `SReach.vers_eq`, `SReach.converge`, `SReach.no_resurrection` |
| Y2 | 옛 모델에서는 일부. **지금 코드의 모델(§11)에서 증명**: 연결된 두 기기(셋째 기기와는 연결 없음)는 약한 공정성 아래 같은 벡터·버전에 닿고, 어떤 도달 가능한 상태도 멈춰 서지 않는다 | `SReach.no_gap`, `SReach.deliver_delta`, `SReach.compare_quiet`, `SReach.no_diverged`, `tick_raises`, `SReach.quiet_equal` |
| Y3 | 증명됨(저장소 층, 기기 수 임의, 만남 순서 임의) | `Chain.converge`, `Chain.hub`, `Chain.flows_vle`, `Chain.flows_append`, `Chain.flows_mem` |
| Y4 | 증명됨(§4 모델). 단 모델의 `again` 가지는 손상된 쪽의 유실을 건강한 쪽의 삭제로 퍼뜨린다 (A7). **지금 코드에는 그 가지가 없다**: 보내는 곳이 없고 받으면 합집합으로 처리한다. 합집합 수리의 증명은 §9의 A7 행과 §11(`lost_empty`), 되살림이라는 알려진 대가는 VERIFY_FINDINGS A7 | `Y4.sound`, `Y4.no_report_if_unique`, `Y4.detect`, `Y4.again_drops`, `SReach.no_diverged`, `SReach.compare_quiet` |
| Y5 | 쓰인 그대로는 **거짓**(데스크톱은 fsync 전에 ack한다, A1). 약한 명제("적용한 것만 ack한다")를 증명 | `SReach.ack_applied` / Rust 반례 `ack_goes_out_before_the_delta_is_durable` |

| 정리 | 내용 |
|---|---|
| `Step.refines` | 엔진의 한 걸음은 각 레플리카를 바꾸지 않거나 `Store.lean`의 전이 하나(커밋, 정리, `Gap`·`NeedFull`을 지키는 delta, 전체 대조)로 바꾼다 |
| `Step.good`, `SReach.reach` | 믿음이 틀려도, 끼어든 커밋·전달·연결 끊김이 있어도 모든 레플리카와 전송 중인 delta·listing이 위 조건을 지킨다. 그래서 §1의 정리가 엔진의 모든 실행에서 성립한다 |
| `SReach.ack_applied` | 전송 중인 `ack {v, digest}`는 보낸 기기가 지금 가진 것보다 많이 말하지 않는다 |
| `SReach.no_diverged`, `compare_quiet` | 정직한 시스템에서는 어떤 기기도 `Diverged`를 표시하지 않고, 체크섬 비교는 수리를 요청하지 않는다 |
| `Y4.sound`, `Y4.no_report_if_unique`, `Y4.detect` | 보고는 dot 하나가 두 내용을 가질 때만 나오고, 체크섬이 단사면 같은 벡터의 다른 버전 집합은 감지된다(실제 체크섬은 단사가 아니다: D4) |
| `Y4.again_drops` | 버전을 잃은 레플리카의 listing을 건강한 쪽이 받아들이면 건강한 쪽도 그 버전을 버린다 |
| `SReach.no_gap`, `SReach.deliver_delta` | 채널 맨 앞의 delta는 받는 쪽 벡터가 그 `for`를 덮는다. 그래서 그 전달은 언제나 적용이다 |
| `NG`, `tick_raises` | 믿음 불변식. 믿음이 다시 설정되기 전까지 delta 수는 유한하다 |
| `SReach.quiet_equal` | 열린 연결에 전송 중인 것이 없으면, delta가 예정되어 있거나 두 벡터와 버전이 같다 |
| `Chain.converge`, `Chain.hub` | 모든 기기의 상태가 만남의 사슬로 모든 기기에 닿으면 모두 같아진다. 허브 하나만 만나도 |

증명하지 못한 것(Y2의 측도)과 진행의 구멍(2초 안의 두 번째 hello, 1 GiB 넘는 전송, 60초 stall: D3)은 `notes/engine.md`. 연결 테스트 `sync/tests/model_engine.rs`: 실제 `Machine` 3–4대를 모델대로의 네트워크로 돌리며 매 걸음 `Step.refines`, 정직한 메시지, `no_gap`, 수리·`Diverged` 없음을 확인하고, 쓰기를 멈춘 뒤 모두 같아지는지 본다. A1을 고친 뒤 그 테스트는 `ack_waits_until_the_delta_is_durable`로 뒤집었고, 매 걸음 hello·ack ≤ 보낸 기기의 디스크(마지막 flush의 상태)와 "ack는 그 전 ack 뒤에 적용한 모든 것을 덮는다"를 확인한다. 돌연변이: ack가 flush를 기다리지 않게 하면 seed 0에서 실패.

## 5. 파일 (F1–F7)

모델은 **항목 하나**의 파일 층이다(규칙이 모두 항목 id별이다). 기기마다 역할, 원본 사본(없음 / 받는 중 / 키 `k`로 봉인된 온전한 사본 / 손상된 사본), 병합된 레코드가 가리키는 파일 키, 저장되는 `acked`·`unverified`, 웹의 `L.localOnly`, 전송 중인 확인된 `blob_have`. AES-GCM은 해석하지 않는 술어이고 H1은 구조체 필드로 받는다(공리 아님).

| 명제 | 결과 | 정리 |
|---|---|---|
| F1 | 조건을 붙여 증명. 조건이 깨지면 실제로 잃는다(반례 4개, 그중 2개는 실제 `Machine`으로 재현) | `f1_evict_safe`, `f1_no_loss` / 반례 `cex_role_switch`, `cex_other_key`, `cex_web_archive_lru`, `cex_web_delete` / 고친 규칙 `keyed_evict_safe`, `keyed_no_loss` |
| F2 | 원본: 증명됨. 레코드: 항목 레코드의 살아 있는 버전에 대해서만. 삭제와 항목이 아닌 레코드는 세지 않는다(반례) | `f2_originals`, `f2_records` / 반례 `f2_gap` |
| F3 | 증명됨(측도 + 공정성) | `f3_progress`, `f3_enabled`, `f3_bounded`, `f3_verified`, `f3_parked` |
| F4 | **거짓**(작은 구멍, 실제 `Machine`으로 재현). 고친 규칙으로 증명 | 반례 `cex_f4` / `f4_emit`, `f4_large` |
| F6 | 증명됨(정지 상태). 단 코드에서는 "이긴 키의 사본이 하나는 있다"가 성립하지 않는다(`cex_other_key`). 확인 응답에 키를 붙이면 성립 | `f6_quiescent`, `keyed_no_loss` |
| F7 | 증명됨. 파일은 항목이 이 기기에서 끊김 없이 30일 죽어 있었을 때만 지운다(되살아나면 무덤을 곧바로 지우는 지금 규칙, A14) | `f7_delete`, `f7_revived`, `f7_continuous` / 예 `f7_between_kept` |

| 정리 | 내용 |
|---|---|
| `Reach.inv`, `f1_evict_safe`, `f1_no_loss` | (역할 변경·저장 뒤 손상·기기 분실·거짓 have·동시 채우기가 없을 때) 캐시가 지울 수 있으면 다른 보관 기기가 그 키로 열리는 사본을 갖고 있고, 추가된 원본의 온전한 사본은 늘 어딘가에 있다 |
| `cex_role_switch` | 두 보관 기기가 서로의 사본을 확인한 뒤 둘 다 캐시가 되면 둘 다 지운다 (A12, A6) |
| `cex_other_key` | 주소 항목을 다른 키로 동시에 채우면 보관 기기가 제 키로 확인 → 캐시가 지움 → 캐시의 키가 이김 → 보관 기기의 사본이 치워진다 (A11) |
| `cex_web_archive_lru`, `cex_web_delete` | 웹 정리(LRU)가 역할과 무관하게 지운다 (A2). 지운 뒤 되살아난 항목은 보호를 잃는다 (A5) |
| `kinv_reach`, `keyed_evict_safe`, `keyed_no_loss` | (고친 규칙: 확인에 파일 키를 싣고 같은 키일 때만 지움) 동시 채우기가 몇 번이든 이긴 키의 사본은 늘 어딘가에 있다 |
| `f2_originals`, `f2_records`, `f2_gap` | local-only가 비면 이 기기가 추가한 원본과 항목 레코드의 버전은 보관 기기에 있다. 삭제·항목 아닌 레코드는 빠진다 (A13) |
| `f3_progress`, `f3_bounded`, `f3_parked` | 준비된 기기가 있으면 받아 오기는 유한 걸음에 끝나고, 멈추는 것은 화면에 보이는 경우뿐이다 |
| `cex_f4`, `f4_emit`, `f4_large` | 멈춘 전송의 거절된 조각이 터널로 나간다 (D10). 고친 규칙에서는 한도를 넘는 원본이 요청 없이 터널로 가지 않는다 |
| `f6_quiescent` | 정지 상태에서 파일을 가진 모든 기기의 사본은 이긴 키로 열린다 |
| `f7_delete`, `f7_revived`, `f7_continuous`, `f7_between_kept` | 파일을 지우는 정리는 30일 이상 전부터의 모든 정리에서 죽어 있음을 보았고, 항목이 이 기기에서 마지막으로 살아 있던 때는 30일 이상 전이다. 되살아나는 걸음이 무덤을 지우므로 정리 사이의 되살아남도 센다(A14의 코드 규칙). 옛 규칙의 반례 실행은 이제 파일을 남긴다 |

연결 테스트 `sync/tests/model_blobs.rs`: 실제 `Machine` 3–4대와 메모리 호스트로 모델의 사건을 섞고 매 입력 뒤 `Inv`, `f1_no_loss`, F2, F4를 확인한다. 고친 뒤 셋은 `role_switch_withdraws_acknowledgements`, `acknowledgement_is_for_its_file_key`, `refused_chunks_stay_after_stop`으로 뒤집었다. 무작위 실행은 역할 변경과 두 키의 동시 채우기를 섞고, `BlobsKey.lean`의 키 기준 불변식(확인한 기기가 그 키로 온전한 사본을 가졌거나 그 키가 졌음, 지울 때 `keyed_evict_safe`, `keyed_no_loss`)과 A13(`local_writes`가 0이면 모든 자기 dot이 보관 기기에)을 확인한다. 돌연변이: `may_evict`가 키를 보지 않게 하면 seed 15에서 `keyed_evict_safe` 실패, 반례 테스트도 실패.

## 6. 잠긴 폴더와 키 (V1–V4, K1–K2)

암호화는 기호로 둔다. 버전은 키 id를 가진다(`none` = 라이브러리 키, `some k` = 볼트 레코드 `k`). 열 수 있다 = "볼트 레코드 `k`를 가지고 있고 그때 설정된 비밀번호를 안다"(`Vault.CanOpen`, 정의). 묶음은 "DK를 비밀번호 하나로 감싼 것"(`Keys.openBundle`).

| 명제 | 결과 | 정리 |
|---|---|---|
| V1 | 증명됨 (`key_of` 기준). 강한 V1(위의 모든 잠금)은 지금 코드의 규칙으로 `Locks.lean`에서 증명(`v1_strong`, `shown_iff`, `above_spec`). 더 강한 읽기는 **거짓**(반례 3개: C1–C3), 조건을 붙여 증명 | `shown_keys_open`, `lock_wins`, `sealed_sibling_hides`, `in_folder_of_add` / 반례 `two_locks_counterexample`, `nested_counterexample`, `cycle_unlocks_example` / 고친 명제 `shown_single_lock` |
| V2 | 증명됨. 단 §3.4의 "한 번에 끝난다"는 기기·상태마다만 참 (C4) | `fires_iff`, `reseal_quiet`, `merge_nil`, `reseal_bound`, `reseal_count_le` / 반례 `one_round_not_enough` |
| V3 | 증명됨 | `vault_held`, `vault_survives`, `old_password_opens`, `never_broken` |
| V4 | 증명됨 (폴더 수 무관). **코드의 순회도**(`TreeBuild.lean`): `Tree::build`의 루프는 끝나고 결과가 `tree`다 | `no_cycle`, `reaches_top`, `lifted_exists`, `lifted_unique`, `lifted_on_cycle`, `tree_top`, `tree_edge`, `tree_congr` / `reach_inv`, `step_mu`, `progress`, `build_terminates`, `build_tree`, `build_order_free`, `build_no_cycle`, `build_reaches_top` |
| K1 | 증명됨 (모델) + 실제 저장소 테스트. 세대 1 이상은 `KeyEpochs.lean`: 묶음 + 앞으로 가는 고리가 경로 전체의 키를 준다. 가지를 옮긴 뒤 채택 전의 창은 옛 규칙의 반례(VERIFY_FINDINGS K1)이고, 고친 규칙(기준이 경로 밖이면 세대 0부터)으로 증명 | `open_same`, `unlock_same`, `open_rotates`, `open_keeps_id` / `unlock_ok`, `unlock_sound`, `unlock_wrong`, `chain_unique`, `honest_wf`, `issue_good`, `chpw_good`, `adopt_good` / 고친 규칙 `unlockK_ok`, `unlockK_sound`, `unlockK_wrong`, `follow_opens`, `follow_crash_safe`, `Ex.after_follow_fixed` / 옛 규칙의 반례 `off_path_locked`, `Ex.after_follow` |
| K2 | 증명됨. 충돌(크래시) 창은 있으나 잠기는 상태는 없음 (D2) | `no_lockout`, `adopt_latest`, `adopted_agree`, `opens_iff`, `others_keep`, `crash_window`, `wrong_order_reverts` |

| 정리 | 내용 |
|---|---|
| `tree_edge`, `tree_top`, `lifted_*`, `no_cycle`, `reaches_top`, `tree_congr` | 나무의 간선은 저장된 `parent`이고, 순환마다 `(parent 스탬프, id)`가 가장 큰 것 하나만 꺼내며, 결과에 순환이 없고, 방문 순서와 무관하다. `tree`는 선언적 정의다 |
| `reach_inv`, `step_mu`, `progress`, `build_tree`, `build_order_free` | `Tree::build`의 순회(경로와 끝남 표시로 걸어 올라가며 순환마다 하나를 자름)를 전이 체계로 옮긴 것: 루프 불변식(끝난 폴더는 지금의 `parent`로 맨 위에 닿음, 경로는 `parent`를 따른 걸음, 잘린 폴더는 모두 `Lifted`)이 성립하고, 측도가 걸음마다 줄어 끝나며, `unwrap`이 실패하지 않고, 끝난 결과가 `tree`이고 `lifted`가 정확히 순환마다 하나다. 시작점 순서와 무관. `notes/tree-build.md` |
| `shown_keys_open`, `lock_wins`, `sealed_sibling_hides` | 화면에 나온 항목은 모든 형제의 키와 계산된 키가 열려 있다. 합친 소속이 잠긴 폴더 아래이면 형제가 모두 DK여도 숨긴다 |
| `two_locks_counterexample`, `nested_counterexample`, `cycle_unlocks_example` | 두 잠긴 폴더에 든 항목은 한쪽 키로 보인다. 안쪽 잠금만으로 보인다. 동시 이동의 순환 규칙이 잠금을 풀고 재봉인한다 |
| `fires_iff`, `reseal_quiet`, `reseal_bound`, `reseal_count_le` | 재봉인 조건은 정확히 `view.reseal`이고, 결과는 다시 걸리지 않으며, 기기 여럿에서도 재봉인 수 ≤ `|기기| · |낡은 형제|` |
| `vault_survives`, `old_password_opens`, `never_broken` | `k`로 봉인된 버전을 가진 레플리카는 볼트 레코드 `k`를 가지므로 그때의 비밀번호로 열리고, `broken`이 되지 않는다 |
| `open_same`, `unlock_same`, `open_rotates`, `open_keeps_id` | 앱 데이터가 무엇이든 열린 상태·`keys.json`·blob은 폴더의 것이고 비밀번호는 같은 DK를 준다. 앱 데이터가 정하는 것은 device id뿐이다 |
| `no_lockout`, `adopt_latest`, `opens_iff`, `crash_window` | 모든 기기의 묶음은 늘 DK를 감싸고 어떤 설정된 비밀번호로 열린다. 채택은 가장 늦은 변경으로 간다. 커밋과 `replace_keys` 사이의 크래시는 옛 비밀번호만 통하는 짧은 창을 남긴다 |

연결 테스트 `core/tests/vault_model.rs`(실제 `Replica`·`view`·`Merger`·`Tree`에 기호 봉인, 매 단계 `classify`·V1·V3, 끝에 V2의 정지 단계). C1–C3을 고친 뒤 테스트의 `classify`는 새 규칙(저장된 부모를 따른 모든 잠금, 라이브러리 키로의 재봉인은 잠금이 사라졌을 때만)이고, 매 단계 "보이면 위의 모든 잠금이 열림"과 "남아 있는 잠금에서 멀어지는 재봉인 없음"을 확인한다. 돌연변이: 위의 잠금을 보지 않으면 seed 0 step 211, 보이는 나무로 올라가면 seed 38 step 105에서 실패와 `store/tests/library_folder.rs`(K1: 자기 앱 데이터로 한 번, 빈 앱 데이터로 한 번 열어 같은 상태).

## 7. 사용자의 다섯 명제 (E1–E5, `UserProps.lean`)

| | 판정 |
|---|---|
| E1 | 저장소 층에서는 아래의 정확한 형태로 성립한다. 실제 코드에는 예외 경로가 있다(`notes/user-props.md` §1.3 D, 연결 끊기). |
| E2 | 모델에서는 반례(`cx_duplicate`, 내용 해시가 없던 코드). 오늘의 페어링에서는 한쪽이 비어 있으니 공허하게 참이다. 같은 라이브러리 안에서는 화면 층에서 성립(E2′ = G2, `entries_distinct_keys`). |
| E3 | 오늘의 페어링(빈 기기 합류)에서 정확히 성립한다. 같은 라이브러리의 두 비어 있지 않은 기기에서도 성립한다. |
| E4 | (a) 동기화가 항목을 만들지 않는다: 성립한다. (b) 같은 내용의 레코드가 둘이 되는 것은 저장소 층에서 그대로다(반례 `cx_duplicate`). 화면에서는 성립한다: 중복 합치기(§8)의 `entries_distinct_keys`(E4(b)′, 두 레코드에 해시가 있고 잠금 범위가 같을 때). |
| E5 | (a) 커밋된 편집: 스탬프 순서로 성립한다. 시계 단서가 붙는다(D5). 저장소와 화면을 한 모델에서(`Joint.field_fate`). (b) 입력 중인 글자: 테스트 대상. 웹의 태그·폴더·별점과 데스크톱의 옛 값 되쓰기 버그(B1–B5)는 고쳐졌고 `web/tests/edit_buffer.mjs`, `src/edit_buf.rs`의 테스트가 확인한다. |

| 정리 | 내용 |
|---|---|
| `frontier` | 도달 가능한 레플리카가 덮은 모든 쓰기 `d`에 대해, 그 레코드의 덮인 쓰기 중 극대인 `k`(= `d`이거나 `d`를 대체한 것)가 있다. put이면 들고 있고, 아니면 삭제다 (`reach_wf`, `Wf.fin`, `Wf.fresh`) |
| `never_deleted` | **E1.** 레코드 `r`의 삭제를 하나도 덮지 않은 레플리카는, `r`에 대해 덮은 모든 쓰기마다 그것이거나 그 후손인 버전을 들고 있다 |
| `gone_only_by_delete` | 쓰기 `d`를 본 레코드의 버전을 하나도 들고 있지 않으면, `d`를 본 기기가 쓴 삭제를 덮고 있다 |
| `held_stays` | 이후 몇 단계를 거치든, 그사이 삭제를 덮게 되지 않는 한 들고 있던 버전의 후손이 남는다 |
| `join_empty`, `pair_empty` | **E3.** 빈 레플리카가 기존 레플리카를 받아들이고 거꾸로도 하면 둘 다 정확히 기존 것의 벡터와 버전을 가진다 |
| `pair_nothing_lost`, `kept_or_replaced_by_other` | 비어 있지 않은 두 레플리카가 한 번씩 주고받은 뒤, 사라진 버전은 상대가 교환 전에 쓰거나 본 대체 쓰기 때문이다 |
| `reach_issued`, `held_was_committed`, `sync_vers_sub`, `sync_rids_sub` | **E4(a).** 들고 있는 모든 버전은 어떤 기기가 커밋한 put이고, 교환은 새 버전도 새 레코드 id도 만들지 않는다 |
| `same_entry` | 레코드 하나 = 화면의 항목 하나, 벡터가 같은 모든 레플리카에서 같은 문서 |
| `cx_duplicate` | 두 기기가 같은 파일을 서로 다른 레코드로 추가하고 양방향 동기화하면 레코드가 둘이다 |
| `older_never_changes`, `older_never_changes_elem` | **E5(a).** 스탬프가 화면의 것 이하인 새 형제는 그 필드(원소)를 바꾸지 않는다 |
| `keeps_merge`, `keeps_apply`, `keeps_write`, `user_write_shown` | 사용자의 쓰기를 가진(본) 형제가 있는 한 화면은 그 값이거나 엄격히 더 늦은 스탬프의 값이다 |
| `cx_clock_ahead`, `cx_hist` | 시계가 앞선 기기의 실제로는 더 오래된 편집이 이긴다(정상적인 `Hist`) |

저장소 층과 병합 층을 잇는 E5(a)는 결합 모델 `Joint.lean`으로 증명했다(`field_fate`, `elem_fate`, `fate`, `screen_congr`, 불변식 `JReach.carries`; `notes/joint.md`): 레플리카가 본 쓰기의 필드 값은 그 쓰기를 본 기기의 삭제가 없는 한 화면에 그대로이거나, 들고 있는 버전의 엄격히 늦은 스탬프 값으로만 바뀐다. 가정은 `SUniq`(한 스탬프 = 한 값) 하나, 커밋의 전제 `Written`은 `edit_items`의 코드 읽기. 연결 테스트 `core/tests/user_props.rs`(`e1_e4a_on_replicas`, `e5a_on_merge_item`), `web/tests/edit_buffer.mjs`.

## 8. 중복 합치기 (G1–G8)

`Dedupe.lean`이 `notes/dedupe.md` §7의 정의(묶음 = (잠금 범위, `ch`)의 같음, 대표 = 가장 작은 레코드 id, `merge_entry` = 구성원 문서의 형제 합치기, 구현된 휴지통 규칙, `plan_edit` = 모든 구성원에 쓰는 스탬프 하나의 쓰기)를 옮겼다. 자세히 `notes/dedupe-model.md`.

| 명제 | 정리 |
|---|---|
| G1 | `entryDoc_congr`, `entryDoc_one`, `entryDoc_idem`, `entries_congr` |
| G2 = E2′, E4(b)′ | `entries_distinct_keys`: 다른 두 엔트리는 (잠금 범위, 내용 해시)가 같지 않다(사용자 명제 4를 화면 층에서) |
| G3 | `rep_mem`, `shown_once` |
| G4 | `entry_lost_only_to_later`, `entry_add_lost` (M2·M3을 구성원 사이로) |
| G5 | `trash_iff_all`, `out_copy_keeps_out`, `covered_trash` (§10 편차 2의 규칙 그대로) |
| G6 | `plan_edit_hist`(한 스탬프를 여러 레코드에 쓰는 것은 "모든 레코드의 이력 하나"로 읽은 `Hist`의 쓰기 하나: `Hist.uniq`가 레코드 사이에서도 성립), `plan_edit_shown`, `plan_edit_keeps` |
| G7 | `scopes_apart`, `entries_lock_invariant` |
| G8 | 정의가 함수(레플리카를 돌려주지 않음) |
| 증분 묶기 | `regroup_local` |

연결 테스트 `core/tests/dedupe_model.rs`가 실제 `merge_entry`·`in_trash`·`plan_edit`·`view`를 모델의 정의와 매 단계 대조한다(돌연변이 셋이 seed 0에서 걸림, 하나는 동치). 그 전부터 있던 테스트:

| 명제 | 확인하는 곳 |
|---|---|
| G1 결정성 | `core/src/dedupe/tests.rs`(순서 무관·멱등), `core/tests/sim.rs`(매 단계 증분 = 전체, 끝에 모든 기기의 화면이 같음) |
| G2, G3 엔트리와 레코드 | `core/tests/sim.rs` `check_entries` (매 단계 모든 기기) |
| G4 레코드 사이의 M2·M3 | 단위 테스트 |
| G5 휴지통 규칙 | 단위 테스트(네 경우), `src/session_dedupe_tests.rs` |
| G6 합친 엔트리의 편집 | `plan_edit` 단위 테스트, 데스크톱·브라우저 흐름 테스트, 그리고 연결 끊기를 넘어서: `merged_entry_edit_is_replayed_by_a_follower` (따라오는 기기의 내 편집 기록이 합친 엔트리의 편집을 두 레코드 모두에 다시 적용하고, 끊긴 기기의 cut 이후 쓰기는 들어오지 않으며, 남은 기기들의 화면이 같다) |
| G7 잠긴 폴더 | 단위 테스트, `locked_folder_copies_stay_apart`, `web/tests/dedupe_flow.mjs` |
| G8 합치기는 쓰지 않는다 | 뷰 함수의 타입(`&Replica`), 시뮬레이션의 병합 전후 벡터·체크섬, 데스크톱 새로 고침 전후 카운터 |

## 9. 모델과 코드가 달라진 곳

§1–§7의 모델은 연결 끊기 R1·R2와 중복 합치기 전의 코드를 본떴다. 아래는 그 뒤 코드가 모델과 달라진 곳과, 그것이 닿는 정리다. **정리 자체(모델 안의 명제)는 그대로 참이다.** 새 모델이 다시 세운 것은 표 아래 "다시 세운 것"에 있다. 달라진 것은 "코드가 모델대로 움직인다"는 연결이고, 그 연결 테스트는 모두 세대 0(연결 끊기를 한 번도 하지 않은 라이브러리)에서만 돌며 통과한다. 세대 0에서는 R1·R2의 새 형식이 나타나지 않는다(`e` 생략, 태그 없는 id, 가드는 모든 것을 받아들임). 각 항목의 "영향" 칸은 코드를 읽은 판단이고 증명이 아니다.

| 바뀐 것 | 코드 | 모델에서는 | 닿는 정리 | 영향 |
|---|---|---|---|---|
| **R1: 버전의 세대 `Version.e`** | `core/src/store.rs` `Version` | 버전 = dot과 쓰기(내용). 세대 없음 | `Store.lean` 전부, `Engine*.lean`, `Identity.lean`(쓰기의 같음) | `e`는 봉인한 쓰기의 일부라 "dot 하나 = 쓰기 하나"(U1)는 `e`까지 포함해 같아야 한다. 모델의 쓰기를 (내용, `e`)로 읽으면 그대로다 |
| **R1: 세대 가드** (`admissible`, `admissible_tomb`, `Replica::set_epoch`의 `cuts`) | `core/src/store.rs` `screen` | delta·전체 대조는 `Gap`·`NeedFull`만 본다 | `delta_vers_eq_full`, `sync_both_ways`, `rejoin`, `SReach.deliver_delta`, `SReach.no_gap`, `SReach.quiet_equal`, `Chain.converge`, `Chain.hub`, `pair_nothing_lost`, `pair_empty` | 거절은 레플리카를 바꾸지 않으므로 안전성 정리(`Reach.vers_eq`, `converge`, `no_resurrection`, `concurrent_survives`, `Step.refines`)는 남은 실행에 그대로다. 진행·수렴 정리는 "받아들여진다"를 쓰므로 세대가 다른 레플리카 사이에서는 성립하지 않는다(설계대로: 닫힌 세대의 쓰기를 막는 것이 목적) |
| **R1: kind `m`의 join은 커지기만 한다** (구성원 기록의 버전을 버리지 않음) | `core/src/store.rs` `join`, `apply_delta_owned`, `write_once` | 모든 레코드에 같은 join 규칙: 덮인 다른 쓰기가 대체한 버전은 버린다 | `Reach.vers_eq`, `converge`, `no_resurrection`, `frontier`, `never_deleted`, `gone_only_by_delete`, `Step.refines` | 로컬 커밋은 kind `m`을 만들기만 하고 대체·삭제하지 못하므로(`write_once`) 정직한 실행에서는 kind `m`을 대체하는 쓰기가 없고 두 규칙의 결과가 같다. 정직하지 않은 피어(H8 밖)가 대체를 흉내 내면 코드는 버전을 남기고 모델은 버린다: 그 경우 `Reach.vers_eq`의 "가진 버전 = `live V`"가 kind `m`에서 깨진다 |
| **R1: digest에 `e`** | `core/src/store.rs` `version_hash` (`e` 포함, 0이면 생략) | 엔진 모델의 체크섬 = 버전 집합, `EngineDigest.lean`은 아무 함수 | `Y4.sound`, `Y4.detect`, `SReach.compare_quiet` | 세대 0은 `e`가 생략되어 예전 digest와 같다. `e`가 쓰기의 일부이면(위) 체크섬은 여전히 버전 집합의 함수다 |
| **R2: 세대가 붙은 레플리카 id** (`<무작위>0<n>`, G4부터 `<무작위>0<n>_<지문>`, `id_label`; 다른 세대의 id로는 커밋 못 함) | `core/src/store.rs` `id_epoch`, `epoch_device_id`, `store/src/lib.rs` | 새 device id는 그냥 서로 다르다(카운터에서 뽑음) | `u1_clean`, `u3_clean`, `u6_new_id_durable`, `store_assumption_holds`, `one_live_per_device` | 유일성은 무작위 부분이 지킨다. 교체(`rotate`)가 태그를 유지하는 것, 커밋이 다른 세대 id를 거부하는 것은 모델에 없다 |
| **R2: `Screened`는 delta·목록 전체를 거절**하고, 그 피어와는 그 세션 동안 문서만 주고받는다 (`docs_only`) | `core/src/store.rs` `screen`, `sync/src/machine.rs` `screened` | 엔진 모델의 오류는 `Gap`·`Missing`뿐, 전달은 언제나 적용(`deliver_delta`) | `SReach.deliver_delta`, `SReach.quiet_equal`, `Chain.converge`, Y2의 진행 조각 전부 | 세대 가드와 같다. 정직한 같은 세대 구성원끼리는 걸릴 것이 없다는 것은 `Epochs.never_screened`(세대 0도 tomb 태그를 거르는 규칙)로 증명됐고 코드가 그 규칙을 따른다(G1, 아래 "다시 세운 것"). 기준을 받기 전의 출처 확인(`Replica::screen_sender`, G3)도 같은 `Screened`로 거절한다 |
| **R2: 세대마다 엔진 하나, 지난 세대의 방에 머무는 엔진**(`NullHost`, `linger`, hello의 `epoch`·`chain`, 문서 메시지 `Docs`, 엔진의 판단 알림) | `sync/src/machine.rs`, `sync/src/native.rs`, `sync/src/lib.rs` | 기기마다 엔진 하나, 방 하나 | `Engine.lean`의 `Step` 전체(Y1–Y5) | 머무는 엔진은 레플리카를 만지지 않으므로(`NullHost`의 모든 레플리카 호출이 실패) Y1의 "레플리카는 `Store.lean`의 전이로만 바뀐다"에 새 전이를 더하지 않는다. 문서 교환·판단은 모델 밖 |
| **R2: 따라오기**(`Store::reset_replica`: 새 id의 빈 레플리카, 파일 유지, 내 편집 기록의 다시 적용 `carry::replay`) | `store/src/lib.rs`, `core/src/member/carry.rs`, `src/member.rs` | 레플리카는 비워지지 않는다(`wipe`는 폴더 전체 삭제). 쓰기는 합친 것 위에 새 스탬프를 찍는다 | `held_stays`, `never_deleted`(E1), `pair_nothing_lost`, `Hist.uniq`, `write_wins`, `keeps_write`, `user_write_shown`, `f1_no_loss`, `f2_records` | 따라오기는 모델의 실행이 아니다: 레플리카가 새로 시작하고, 다시 적용한 쓰기는 기록의 **옛 스탬프**를 그대로 쓴다(새 스탬프가 아니다). R2·R3(새 세대의 상태, 남은 기기의 편집 보존)은 `core/tests/membership.rs`의 시뮬레이션만 확인한다 |
| **R2: `commit_logged`** (내 편집 기록을 커밋과 같은 저널 단위에) | `store/src/lib.rs` | 저널 단위 `loc` = dot과 쓰기 | `recover_prefix`, `cut_inside_unit`, `snapshot_journal`, `reach_replay` | 기록은 같은 단위의 덧붙은 내용이라 단위의 원자성(D1, D5)은 그대로 닿는다고 본다. 기록 자체(압축 `carry::compact`)는 모델 밖 |
| **R2: 키 세대와 열쇠고리**(묶음의 기준 세대 `KeyBundle.e`/`eid`, `keyring.json`의 앞으로 가는 고리, DPAPI가 열쇠고리 전체를 기억) | `store/src/lib.rs` `KeyBundle`, `src/member.rs` `KeyRing`, `src/crypto.rs` `Keys::for_version` | 묶음 = DK 하나를 비밀번호 하나로 감싼 것 | `open_same`, `unlock_same`(K1), `no_lockout`, `adopt_latest`, `adopted_agree`, `opens_iff`, `crash_window`(K2) | 세대 1 이상에서 "폴더와 비밀번호면 충분하다"는 비밀번호가 기준 세대의 DK를 열고 라이브러리 폴더의 `keyring.json`이 그다음 세대들로 잇는다는 데 기댄다. 모델에 없고, `library_folder.rs`는 세대 0만 본다(데스크톱 `disconnect_follow_and_reopen` 테스트가 세대 1에서 비밀번호로 다시 여는 것을 확인한다) |
| **중복 합치기: `ch`는 파일 묶음 안** (`FileInfo.ch`, `h.file`), 채우기 `set_ch`가 파일 묶음을 **같은 파일 키, 새 스탬프**로 다시 쓴다 | `core/src/merge.rs` `FileInfo`, `ItemDoc::set_ch`, `src/session_dedupe.rs` `backfill_hashes` | `Merge.lean`: 파일 묶음은 값 하나(내용은 보지 않음). `BlobsKey.lean`: 파일 키는 그것을 채운 쓰기의 스탬프 순서로 정해지고, 쓰기 = 주소 항목 채우기 | `Merge.lean` 전부는 그대로(값의 내용을 보지 않는다). `f6_quiescent`, `kinv_reach`, `keyed_evict_safe`, `keyed_no_loss` | 채우기(back-fill)는 BlobsKey 모델에 없는 쓰기다: 다른 기기의 동시 채우기를 아직 못 본 기기가 자기 키의 파일 묶음을 더 늦은 스탬프로 다시 쓰면, 먼저 채운 그 키가 병합에서 이길 수 있다(모델의 "키의 순서 = 채운 쓰기의 스탬프 순서"가 깨진다). 새 키를 만들지는 않으므로 "이긴 키는 누군가 채운 키"는 그대로다 |
| **중복 합치기: 한 편집이 묶음의 모든 레코드에 같은 스탬프로 쓴다**(`plan_edit`), 정리(`plan_tidy`)는 다른 레코드를 지운다 | `core/src/dedupe.rs`, `src/session.rs` `edit_items` | `Hist`는 레코드 하나의 이력, 새 스탬프는 이전에 쓰인 적 없음 | `Hist.uniq`, `write_wins`, `lost_only_to_later`(레코드마다는 그대로), E1(`never_deleted`: 정리의 삭제는 사용자의 삭제로 본다) | 같은 스탬프가 여러 레코드에 나오지만 값도 같다(`notes/dedupe.md` §1). 레코드 사이의 성질(G4, G6)은 모델이 없다 |
| **A1: hello·ack가 모든 기기의 dot을 fsync된 만큼만 보인다**(`track_durable_vector`), ack는 flush 뒤 모든 피어에게(F1), 큰 따라잡기는 한 번에 하나(`ack.hold`, F2), hello가 늦은 피어에게 ack 하나 | `core/src/store.rs`, `sync/src/machine.rs` | `EngineInv.lean`: hello/ack는 자기 항목만 내구 표시로 자른다, ack는 적용한 피어에게, 따라잡기 규칙 없음 | `SReach.ack_applied`, `Step.refines`, `NG`, `tick_raises`, `quiet_equal` | 광고하는 벡터가 모델보다 작거나 같고(더 보수적), 늘어난 ack는 믿음을 올리기만 한다. 보류(`hold`)는 delta를 늦출 뿐 안전성 정리에 닿지 않는다. 진행 정리는 "보류가 끝난다"(최대 60초, 갱신)를 더 가정한다 |
| **A7: 같은 벡터의 수리는 합집합**(`restore_lost`, 저널 단위 `restore`) | `core/src/store.rs`, `sync/src/machine.rs`, 웹 저널 | `Store.lean`에 없는 전이(덮인 dot의 버전을 다시 넣음). `EngineDigest.lean`의 `again` 가지 | `Reach.vers_eq`(손상 상태에서만 일어나므로 도달 가능한 상태에는 닿지 않음), `Y4.again_drops`(이제 그 가지가 없다) | 정직한 실행에서는 잃은 버전이 없어 아무것도 하지 않는다(`converge`). 손상 뒤에만 쓰이고, 버전을 더할 뿐 지우지 않는다 |
| **A6/A12/A11: 확인은 누가·어느 키로**, 역할 변경·비구성원이면 무름, 보관 기기로 확인한 것은 지우지 않음(`vouched`) | `sync/src/machine.rs`, `SyncState` | `BlobsKey.lean`: 확인은 키를 싣는다(같음). 역할 변경과 무름·고정은 모델에 없다(`Blobs.lean`은 역할 변경을 반례로만) | `keyed_evict_safe`, `keyed_no_loss` | 모델의 규칙을 그대로 따르고, 역할 변경에 대해 더한 것(무름, 고정)은 `model_blobs`가 확인 |
| **A13: `local_writes`** | `sync/src/machine.rs` | `f2_records`는 항목 레코드만 | `f2_records`, `f2_gap` | 더 많이 센다(모든 자기 dot). 연결 테스트가 확인 |
| **A9: 표식의 `clean`, 폴더의 `lock` 파일(D8), 첫 틈에서 자르는 저널 읽기(D7)** | `store/src/lib.rs`, `disk.rs` | `Identity.lean` `cleanRule`(같음). `Durable.lean`의 `parse`는 망가진 줄을 건너뛴다 | `u1_clean`, `store_assumption_holds`, `recover_prefix` | 표식 규칙은 `cleanRule` 그대로(`Store::shut`도 "깨끗한 닫기"). 저널: 앞부분이 온전한 경우(H4) 두 `parse`의 결과가 같아 `recover_prefix`가 그대로 닿는다. 잠금 파일은 두 프로세스가 한 폴더를 여는 실행을 없앤다(모델은 그 실행을 다루지 않았다) |
| **C1–C3: 위의 모든 잠금, 저장된 부모, 재봉인은 잠금 쪽으로** | `core/src/merge.rs` (`Tree::above`, `locks_of`, `access`) | `Vault.lean`의 `classify`·`keyOf`는 예전 규칙(가장 가까운 잠금 하나, 보이는 나무) | `shown_keys_open`, `lock_wins`, `fires_iff`, `reseal_bound`, `reseal_count_le`; 반례 셋 | 강한 V1(위의 모든 잠금)이 코드에서 성립하도록 바꿨다: 반례 셋은 이제 코드의 실행이 아니다. `fires_iff`는 예전 재봉인 조건의 정리라, 바뀐 조건(라이브러리 키로는 잠금이 사라졌을 때만)에는 모델을 고쳐야 닿는다. `vault_model`이 새 규칙을 확인 |
| **정리(tidy)를 의도로 기록**(`EditOp::Tidy`), 따라오기에서 `plan_tidy`를 다시 | `core/src/member/carry.rs`, `src/session_dedupe.rs` | 모델 없음(R2·G 모두) | R2·R3(시뮬레이션) | 아래 메모의 결정 |
| **중복 합치기: 잠긴 폴더 변경이 묶음을 함께 재봉인**(`reseal_groups`: 키를 묶음의 합친 폴더에서 정함) | `src/session_dedupe.rs` | V2의 재봉인 = 레코드 자기 형제의 합친 소속으로 정한 키 | `fires_iff`, `reseal_bound`, `reseal_count_le` | 폴더를 바꾸는 사용자의 커밋 안에서 일어나는 쓰기라 V2의 "사용자 쓰기가 멈춘 뒤" 단계에는 들지 않는다. 그 뒤의 `view.reseal`(= `fires_iff`)은 레코드마다 그대로다 |
| **지금 엔진(Y): delta 적용 실패**(디스크 가득 참 → delta 버림, ack·hello 없음, `space_wait`로 나중에 hello; 일반 오류 → `rehello`; 보낸 쪽 `send_delta` 일반 오류 → `dirty_at`만 지움) | `sync/src/machine.rs` `:2258-2274`, `:2072-2075`, `:999` | `Engine2.lean`의 걸음 목록에 없음 | `SReach2.inv2`, `Inv2.no_gap`, `SReach2.not_stuck` | 증명 밖. 보낸 쪽 `opt_v`가 그 delta를 담아 `no_gap`을 깨지 않는다고 읽었으나(추정), 일반 `send_delta` 오류는 `DueN`을 깬다(추정). §11과 `notes/engine2.md` §4-2 (1) |
| **지금 엔진(Y): `serve_frozen`**(얼린 기기: 받는 메시지 제한, hello의 rotate 건너뜀, compare 없음, 머무는 방 판정) | `sync/src/machine.rs` `:1162-1166`, `:1606-1609`, `:1688`, `:1963` | 없음 | 없음 | 모델 밖. 얼린 기기는 정리의 전제에 없다. `notes/engine2.md` §4-2 (2) |
| **지금 엔진(Y): `Ready`가 더 좁음**(`ignored`, `docs_only`, `too_large`) | `sync/src/machine.rs` `Peer::ready()` `:419-421` | `Ready` = 연결 + hello | `SReach2.inv2`(`PI`), `quiet_progress` | 한 번 걸리면 그 세션에서 준비되지 않음. 정직한 같은 세대 가정이 덮는다(추정). `notes/engine2.md` §4-2 (3) |
| **지금 엔진(Y): ack를 `ackOwed` 없이 보냄**(`acks_due`, `send_holds`, `catchup_done`) | `sync/src/machine.rs` `:2132-2141`, `:2166-2176`, `:2186-2195` | ack는 `ackOwed` 세션에만 | `SReach2.inv2`, `Y2` | 모델이 허용하지 않는 ack가 나간다. 믿음을 올리기만 하므로 안전성은 그대로로 읽었다(추정). `notes/engine2.md` §4-2 (4) |
| **지금 엔진(Y): 호스트 순서 가정**(`peer_up`이 메시지보다 먼저) | `sync/src/machine.rs` `:877-881`; `native.rs`는 지킴 | 가정 없음(연결이 먼저) | `SReach2.inv2` | 가정이 문서에 없음. 모르는 피어의 메시지는 버려진다. `notes/engine2.md` §4-2 (5) |
| **지금 엔진(Y): PWA의 내구 벡터**(`wasm`은 `track_durable_vector`를 부르지 않음) | `wasm/src/sync.rs`; 웹 journal `web/js/1c-sync.js` | "apply 직후 durable" (`dv` = 내구된 V) | `SReach2.ha`, `hello` 관련 `inv2` | 웹은 동작 전에 journal하므로 맞는다고 읽었다(증명 아님). `notes/engine2.md` §4-2 (6) |
| **지금 엔진(Y): hello의 `rotate()` 오류** | `sync/src/machine.rs` `:1688-1694` | 없음 | 없음 | 재시도 없이 반환. `notes/engine2.md` §4-2 (7) |


**다시 세운 것 (§8·§10).**

| §9의 줄 | 이제 |
|---|---|
| R1: 버전의 세대, 세대 가드 | `EpochStore.EReach.reach`: 발행(레플리카 그대로 새 세대로), 따라오기(`init`), 거절(그대로)이 섞인 어떤 실행의 레플리카도 `Store.Reach`다. 그래서 `Reach.vers_eq`, `converge`, `no_resurrection`, `concurrent_survives`, `never_deleted`가 세대마다, 세대를 넘어서도 그대로다(`epoch_vers_eq`, `epoch_converge`, `epoch_never_deleted`). 진행 정리는 가드가 받아들여야 하는데, 같은 세대의 정직한 기기끼리는 받아들인다는 설계의 주장은 예전 코드에서 거짓이었고(세대 0의 tomb 규칙, `VERIFY_FINDINGS` G1) 고친 규칙에서 증명(`Epochs.never_screened`). **코드는 이제 고친 규칙(`¬ lax0`)이다**: `admissible_tomb`이 세대 0에서도 태그를 거르고(G1 ✅), 고치기 전에 받은 tomb은 열 때 버린다(`drop_inadmissible_tombs`: 정직한 레플리카에서는 아무것도 하지 않으므로 `HAdm`이 코드에서도 불변식). 연결 테스트가 세대 0부터 `HAdm`과 `Screened` 0회를 확인 |
| R2: 세대가 붙은 id | `EpochStore.tags_ok`(모든 dot의 태그 = 쓸 때의 세대), `ids_fresh`. `u1_clean`의 디스크·복사 논증은 그대로. G4부터 태그는 (번호, 지문)이고 `EpochIds`가 그것을 세대 id로 읽는다(아래) |
| R2: 라벨 = 세대 id (G4, `Version.ef`, `Replica::label_admissible`) | `EpochIds.lean`: `World.lab`(번호)을 `L : W → E`(세대 id)로 읽고 가드를 "지금 세대이거나 내 경로의 세대이고 그 cut이 덮음"(`IAdm`)으로, 보내기를 어느 남겨 둔 복제본에서든으로 바꾼 `IStep`. 보내는 기기와 받는 기기의 세대에는 가정이 없다(`Epochs.Step.forward`도 같다: 얼려 둔 복제본을 다른 세대에서 건네는 경우). `lab = num ∘ L`이면 모든 `IStep`은 `Epochs.Step`이라(`IStep.step`) `Amb`과 보내기가 아닌 단계의 `Inv2`가 그대로 오고, 보내기만 새로 증명한다(`forward_inv2`). `r2_guard`가 (HB)·(HL) 없이, `never_screened`, `Cex.sibling_refused`, `Cex.dot_under_cut_id`. 지문(80비트)이 세대 사이에서 겹치지 않는다는 것은 가정 |
| R2: `Screened`, 머무는 엔진, 따라오기 | `Epochs.lean`이 방·가드·따라오기·적을 모델링: `r2_exclusion`, `r2_guard`(+ 반례 셋), `never_screened`. `Follow.lean`이 옛 스탬프 그대로의 다시 적용: `replay_keeps`(R3), 예외 둘, `forged_stamp_breaks`. `Hist`는 옛 스탬프를 다시 쓰는 쓰기를 허용하지 않으므로 R3은 "스탬프 풀 `T`에서 한 스탬프 = 한 값"(`UniqT`)으로 다시 세웠다 |
| E1(`never_deleted`)과 연결 끊기 | `EpochStore.gone_after_follow`: 따라온 뒤 사라지는 경우의 완전한 목록(삭제를 봄, 또는 그 레코드의 쓰기를 하나도 못 봄 = 발행 기기가 못 본 버전이고 새 세대에서 아무도 다시 만들지 않음) |
| 중복 합치기: `plan_edit`의 한 스탬프 여러 레코드 | `Dedupe.plan_edit_hist`: 전역 이력으로 읽은 `Hist.write` 하나. `Hist.uniq`가 레코드 사이에서 성립 |
| C1–C3: 위의 모든 잠금 | `Locks.lean`: 강한 V1을 지금 규칙으로(`v1_strong`), `Tree::above`의 순회 = 저장된 부모의 닫힘(`above_spec`) |
| A6/A12/A11: 확인은 누가·어느 키로, 무름, `vouched` (F1) | 코드 읽기로 대조(Lean은 그대로): `may_evict`는 `BlobsKey.lean`의 키 규칙 + "보관 기기로서 확인한 것은 지우지 않음"이고, 무름(역할 변경, 비구성원)은 확인 집합을 줄이기만 하므로 `keyed_evict_safe`의 불변식(확인한 기기가 그 키의 온전한 사본을 가짐)을 지킨다. 역할을 내린 기기의 hello가 닿기 전의 틈은 `vouched`가 막는다(내린 기기가 자기가 확인한 사본을 지우지 않음. 역할을 내릴 때는 가진 살아 있는 원본을 모두 고정한다). 남은 차이: 끊긴 기기의 확인을 믿고 이미 지운 사본(VERIFY_FINDINGS G7) |
| A13: `local_writes` (F2) | 코드 읽기로 대조: 이 기기의 모든 id의 dot 중 보관 기기의 벡터가 덮지 않은 것 = `f2_records`를 모든 dot으로 넓힌 것(`f2_gap`이 없어짐). 따라온 뒤 다시 적용을 기다리는 내 편집 기록(dot이 없음)은 호스트가 알리는 수(`Input::PendingEdits`)로 더한다(G6 ✅): F2의 "0이면 잃을 것이 없다"가 세대를 넘어서도 맞다. 기록 항목은 필드 단위라 dot 수와 단위가 다르다(경고의 수로는 더 많이 셀 뿐) |
| R1: kind `m`의 커지기만 하는 join | `KindM.lean`: 정직한 실행에서 코드의 join = 모델의 join(`greach_reach`: 코드의 저장소 상태는 모두 `Store.Reach`), 적대적 피어가 무엇을 보내도 들고 있는 구성원 기록은 남는다(`once_kept_steps`; 모델의 join은 버린다: `model_drops`). `notes/kind-m-key-epochs.md` |
| R2: 키 세대의 묶음(K1·K2) | `KeyEpochs.lean`: `unlock_ok`, `chpw_good`, `honest_wf` 외. 반례 하나(가지를 옮긴 뒤 채택 전의 창, VERIFY_FINDINGS K1)는 고쳤다: `unlockK_ok`, `follow_opens`, `follow_crash_safe` |
| R1: digest의 `e` | 아직 모델 밖 |

**메모: 내 편집 기록과 중복 합치기 (모델 밖).** 내 편집 기록(`carry::edits_of`)은 커밋이 쓴 문서를 그 커밋이 바탕으로 한 문서와 비교해 내 필드만 담는다(남의 필드, 특히 끊긴 기기의 cut 이후 쓰기가 새 세대로 딸려 오지 않게). 합친 엔트리의 편집(`plan_edit`)은 각 레코드에 묶음 전체의 합친 상태를 쓰므로, 레코드 자기 문서와 비교하면 다른 레코드에서 온 필드가 남의 스탬프 그대로 기록에 들어간다. 그러면 끊긴 기기의 cut 이후 쓰기가 따라오기 전의 기기에 닿은 뒤 그 기기가 합친 엔트리를 편집할 때 그 쓰기가 새 세대로 다시 적용된다(R2 위반, 데스크톱 테스트 `merged_entry_edit_is_replayed_by_a_follower`가 이 경우를 확인한다). 그래서 편집과 묶음 재봉인은 "사용자의 변경 없는 같은 쓰기"와 비교한다(`Session::commit_with_base`). **정리(`plan_tidy`)는 비교로 풀리지 않는다**: 남기는 레코드에 다른 레코드의 필드를 쓰고 그 레코드들을 지우는데, 그 필드를 기록에서 빼면 따라오기에서 지운 레코드의 필드(정직한 기기의 것 포함)를 잃고, 넣으면 위와 같은 경로로 끊긴 기기의 cut 이후 쓰기가 들어올 수 있다. **그래서 정리는 의도로 기록한다**(`EditOp::Tidy`: 내용 해시, 잠금 범위, 남기는 레코드). 따라오기의 다시 적용이 새 바탕의 묶음에 `plan_tidy`를 다시 돌린다(남기는 레코드가 없거나 혼자면 아무것도 하지 않음). 그래서 남의 필드도 끊긴 기기의 cut 이후 쓰기도 기록에 들어가지 않고, 정직한 기기의 필드는 바탕에 있으므로 남는다(`tidy_is_replayed_as_an_intent_by_a_follower`). 브라우저는 아직 구성원이 아니라(R3 전) 내 편집 기록이 없다.

## 10. 연결 끊기 (R1–R6)

모델: 세대의 나무(세대 교체 문서 = 발행 기기, `cut`, 남는·끊는 구성원), 기기(현재 세대, 레플리카, 남겨 둔 레플리카, 내 편집 기록), 방(그 세대의 키를 가진 기기만, 정직한 기기는 현재 세대의 방에서만 레플리카를 주고받음), 가드(`admissible`·`admissible_tomb`, 하나라도 걸리면 통째 거절), 적(끊긴 기기: 옛 키를 다 갖고 계속 쓰고, 남의 dot·라벨·스탬프를 위조하고, 따라오기 전의 구성원과 옛 방에서 만남). 쓰기는 가드가 못 보는 유령 속성(진짜 작성자, 만든 시각)을 가진다. 자세히 `notes/disconnect.md`, 찾은 것 `docs/VERIFY_FINDINGS.md` G.

| 명제 | 결과 | 정리 |
|---|---|---|
| R1 | 기호 모델(Dolev–Yao)로 증명. 앞으로 가는 고리가 세대 교체 문서나 옛 방에 하나라도 있으면 반례. "쓴 기기가 끊김을 안 순간부터" | `secrecy`, `protocol_ok` / `link_leaks`, `late_writer_readable` |
| R2 | 정상 경로(따라오기 = 새 레플리카 + 기준 + 옮겨 싣기(첫 새 문서의 발행 순간에 가졌던 옛 레플리카의 쓰기, `carryP`) + 내 편집 기록)에서 증명. 끊긴 기기의 필드는 기준의 것이거나 교체 전의 것이고, 시계 차 < 10분은 모델 밖 가정(`Cex.delivered_lost` → `Cex.delivered_carried`). 남겨 둔 레플리카를 보내는 경로(가드)에서는 세 조건으로 증명하고 조건마다 반례. 코드: (HL)은 고친 tomb 규칙으로 필요 없어졌고(G2 ✅), (HC)는 "기준 전에는 닫힌 세대의 쓰기를 기준을 가진 이 세대의 복제본에게서만" 규칙이 대신한다(G3 ✅, 연결 테스트가 확인하는 읽기, Lean 정리 아님). (HB)는 라벨을 세대 id로 바꿔 없앴다(G4 ✅): `EpochIds.r2_guard`는 어느 가지의 복제본을 보내든 (HC)만으로 성립하고, `Cex.sibling`의 실행은 보내기 직전까지 도달하지만 보내기가 단계가 아니다 | `r2_exclusion` / `r2_guard`, `Cex.forged_tag`(G2), `Cex.sibling`(G4), `Cex.dot_under_cut`(G3); `EpochIds.r2_guard`, `EpochIds.Cex.sibling_refused`, `EpochIds.Cex.dot_under_cut_id` |
| 같은 세대끼리 거절 없음 | 예전 코드에서 거짓(G1), 고친 규칙에서 증명. **코드가 고친 규칙을 따른다**(G1 ✅). 라벨이 세대 id여도(G4) | `Cex.screened_base` / `never_screened`, `EpochIds.never_screened` |
| 세대 교체를 두 걸음으로 | `Epochs.lean`의 발행은 한 걸음이라 `cut`과 기준이 같은 상태의 것이다. 데스크톱 코드(`src/member.rs` `issue_now` → `finish_issue`)는 cut을 잡고 문서를 서명·저장한 뒤에야 동기화를 멈추고 `set_epoch`로 넘어간다. `EpochIssueSplit.lean`이 이것을 `begin`(cut = 그때의 벡터)과 `commit`(기준 = 그때의 레플리카, 새 세대로)으로 나누고 그 사이에 다른 단계가 끼게 했다. **그 사이를 막지 않으면 거짓**: 발행 기기의 커밋이나 발행 기기로의 동기화가 끼면, 발행 기기와 따라온 기기가 같은 새 세대에 있고 발행 기기가 가진 세대 0 쓰기를 따라온 기기의 가드가 거절한다(기준에 cut 밖의 dot이 있다). **고친 규칙**(`Hold`: 발행이 걸려 있는 동안 그 기기에 커밋·받기·따라오기·발행·페어링 없음 = 동기화를 cut 전에 멈추고 `set_epoch`까지 쓰기를 잡아 둠, 웹이 한 트랜잭션에서 하는 것)에서는 나눈 실행이 한 걸음 실행과 같아(`SReach.sim`: 도달한 상태는 `Epochs.Reach`이고 걸린 발행의 cut·레플리카·세대는 그대로) 정리가 그대로 온다. 라벨이 번호인 `Epochs` 모델 위에서만 했다(`EpochIds` 쪽은 같은 모양이라 하지 않음) | `Cex.commit_between`, `Cex.recv_between` / `frozen_or`, `hold_frozen`, `SReach.sim`, `commit_is_issue`, `split_hadm`, `split_never_screened`, `hold_never_screened`, `split_r2_exclusion`, `split_r2_guard` |
| R3 | 증명. 두 예외(기준이 지운 레코드, 기준에 없고 내가 만들지 않은 레코드)와 스탬프 유일성이 조건. 처음 설계가 깨진 경우 포함 | `replay_keeps`, `replay_elem`, `keeps_shown`, `superseded_example` / `forged_stamp_breaks`(G5) |
| R4 | 증명(`Dominance.lean`, 막음/얼룩 규칙): 경로는 문서 집합과 기기의 답의 함수, 본선에 남은 구성원은 같은 세대에, 서로 끊기는 서열로 가리지 않고 다툼, 이긴 가지에서 끊긴 기기는 이긴 문서를 바꾸지 못함. 의도는 다시 내거나 무효. Q6(진 형제 가지의 받아들임)은 옛 규칙의 모델(`Branches`)에서만 증명 | `Dominance.route_det`, `follows_main`, `same_epoch`, `mutual_bar`, `contested_of_all_barred`, `no_capture`, `barred_forever`, `removed_cannot_switch`, `removed_only_contests`; `Branches.admitted_junior_lost`, `main_not_lost`, `intent_cases` |
| R5 | 증명(옛 고르기 규칙의 모델): 머무는 방에서 문서를 한 번씩 주고받으면 같은 선택 | `late_follower` |
| R6 | 증명(서명 위조 불가 H2는 가정) | `anchored_intro`, `removed_not_member`, `no_puppet` |

연결 테스트 `core/tests/member_model.rs`: 고르기 규칙(`Dominance`) 쪽은 `Dominance.Cex`·`Cex2`와 끊기의 고리·사슬을 실제 `Tree`로 돌린다. 구성원 시뮬레이션 `membership.rs`는 새 세대 교체 문서마다 `removed_cannot_switch`를 단언한다. 세대 가드 쪽은 Lean 반례 넷을 실제 `Replica`로 돌려 **이제 거절됨**을 확인하고(G1–G3을 고치기 전에는 셋 다 버그를 단언했다. G4의 `Cex.sibling`은 `sibling_branch_write_forwarded_into_the_winner_is_refused`, 형제 가지의 복제본이 기준의 출처가 되지 않는 것은 `a_sibling_replica_is_no_base_source`), 고치기 전에 위조 tomb을 받은 라이브러리가 열 때 그것을 버리고 다시 세대 교체할 수 있음을 확인한다. 무작위 실행(세대의 나무: 세대 교체, 끊긴 기기를 남기는 형제 가지, 가지 옮기기, 남의 dot 위조, 라벨·태그 위조, 적의 삭제, 따라오기, 어느 가지의 남겨 둔 레플리카든 보내기 — 기준 전과 후 모두, 엔진처럼 `screen_sender` 뒤 적용, 쓰기는 가진 버전의 필드 쌍을 합침)에서 매 단계 `ILab`(가진 라벨은 모두 내 경로의 세대), `HAdm`(세대 0의 tomb 포함), 끊는 세대 교체마다 그 아래에서 `r2_guard`의 결론(버전·tomb·필드 쌍), G3 불변식(정직한 세대 n 복제본의 닫힌 세대 버전은 모두 기준 n의 것)을, 끝에 정직한 같은 세대 기기끼리 `Screened` 0회(세대 0부터)를 확인한다. 돌연변이(되돌린 뒤 `git diff --stat`로 확인): 세대 0이 모든 tomb을 받음 → 반례 테스트 셋과 무작위 실행이 걸림; 출처 확인 없음(`takes_closed_from`이 늘 참) → G3 테스트, 무작위 seed 9 step 261; 출처의 태그 확인 없음 → G3 테스트; 가드가 cut을 안 봄(`x.e <= epoch`) → 무작위 seed 0 step 132(G3 때의 기록). G4 뒤의 돌연변이: 가드가 지문을 보지 않음(번호만, 예전 가드) → `Cex.sibling` 테스트("expected Screened, got Ok"), 무작위 seed 8 step 222(`ILab`; 그 단언을 끄면 seed 145 step 84에서 끊긴 기기의 cut 이후 버전이 세대 1에), `membership.rs` 300 시드 중 17개, 엔진 `a_sibling_branch_replica_is_refused_through_the_engine`; 커밋이 지문 없이 라벨을 씀 → 무작위 seed 0 step 35; 출처 확인이 번호만 봄 → `a_sibling_replica_is_no_base_source`(무작위 실행 200 시드는 이것을 잡지 못해 이 테스트를 더했다). 엔진: `sync/tests/member.rs`의 `a_follower_takes_closed_epoch_writes_only_with_the_base`(G3, 출처 확인을 끄면 걸림), `pending_log_entries_count_as_local_writes`와 시나리오의 매 접촉 뒤 단언(G6, 기록 수를 빼면 걸림). 두 걸음 발행에는 무작위 연결 테스트가 없다: `src/safety_tests.rs`의 대본 하나(발행 사이에 들어온 쓰기가 기준 밖에 남는지)와 `store/src/lib.rs`의 `hold_writes`가 맡는다. 구성원 시뮬레이션 `membership.rs`의 기본 시드는 60이고, 300은 `tools/sweep.mjs`의 전체 실행이 나눠 도는 수다.

## 모델의 가정과 범위

- **dot과 스탬프가 유일하다.** 저장소 층에서는 dot 하나가 쓰기 하나만 뜻하고, 병합 층에서는 새 스탬프가 이전에 쓰인 적이 없다. 둘 다 device id의 유일성에 기대며, 이를 지키는 장치는 §3의 모델이 다룬다(고친 표식 규칙에서 `store_assumption_holds`).
- **스탬프는 합친 것보다 크다(`Above`).** HLC가 `observe` 후 `tick`하므로 성립한다. 시계가 한 시간 늦은 기기, 시계 재시작이 섞여도 성립함을 `merge_model.rs`가 확인한다. **예외:** 시계가 최댓값(서기 2527년, 카운터 `ffff`)에 닿은 스탬프를 본 뒤에는 다음 스탬프가 그보다 작아진다(`hlc.rs` `tick`). 기기 시계가 터무니없이 앞서 있거나 깨진 스탬프가 들어온 경우에만 생긴다. 연결 끊기 뒤의 다시 적용은 새 스탬프를 찍지 않는다(§9).
- 페이로드와 실제 암호화는 모델에 없다(잠긴 폴더와 파일은 기호 봉인으로). 연결 끊기의 두 가정 H1(봉인과 래핑은 자기 키로만 열린다)과 H2(서명은 위조할 수 없다)는 형식 v4에서 각각 AES-256-GCM과 HPKE base 모드(ML-KEM-1024, RFC 9180)의 래핑, 순수 ML-DSA-87(FIPS 204)에 기댄다. 알고리즘은 모델에 들어가지 않으므로 v3(P-384 하이브리드)에서 v4로 바꿀 때 Lean 증명은 바뀌지 않았다. 페어링과 전송 암호화(P)는 ProVerif 2.05의 기호 모델로 증명했다(Lean 밖, `notes/protocol-pv.md`: 질의, 결과, 시간, 공격 흔적의 판단, 다시 돌리는 명령). 연결 끊기는 §10(키는 기호, R1은 Dolev–Yao).
- `prune`이 아무 tomb이나 버리게 하는 등, 실제 코드보다 더 많은 동작을 허용한 곳이 있다. 정리는 그만큼 더 강하다.
- tomb 집합은 수렴 대상이 아니다(기기마다 정리 시점이 다르고 digest에서도 빠진다).
- 저장소 모델의 dot 번호는 0부터 센다(Rust의 `n` = 모델의 `n + 1`).

## 연결 테스트

**`model_refinement.rs`:** 실제 `Replica` 3개를 무작위 커밋, delta(오래되었거나 틀린 상대 벡터 포함), 전체 대조, tomb 정리(한도 1–3)로 돌리며 매 단계 `Inv`의 모든 항목을 검사한다. 엔진이 쓰는 `apply_delta_owned`가 `apply_delta`와 똑같이 끝나는지도 매번 비교한다. 100 seed × 300단계에서 delta 10,586회, `Gap` 444회, `NeedFull` 1,015회, 전체 대조 4,539회를 지난다. 이 테스트가 버그를 실제로 잡는지 `store.rs`에 버그를 일부러 넣어 확인했다. 아래 세 경우 모두 첫 seed에서 실패했다: join이 동시 편집을 버림, `apply_delta_owned`가 본 버전을 되살림, `NeedFull` 검사를 뺌.

**`merge_model.rs`:**
- 실제 `ItemDoc`, `Clock`, `merge_item`으로 기기 3대가 한 항목을 편집하는 이력을 무작위로 만든다(한 대는 시계가 1시간 늦고, 시계 재시작도 섞음). 이력 전체에서 모델의 가정(스탬프 유일성, 미설정 필드는 기본값, `Above`)을 확인한다. 무작위 형제 집합마다 `merge_item` = 모델의 `merge`, 순서 무관, 합쳐도 화면 불변, `lost_only_to_later`를 확인한다.
- `Tree::build`(폴더 순환과 끊긴 부모 규칙)는 폴더 4개 이하의 모든 부모 지도와 스탬프 순서에 대해 전수 검사하고, 6–7개는 2만 개를 무작위로 검사한다.
- 버그를 일부러 넣어 확인했다: `observe`를 빼면 첫 seed에서 실패, 태그 삭제 스탬프 합치기를 거꾸로 하면 첫 seed에서 실패.

§3–§7의 연결 테스트와 그 돌연변이 결과는 각 절과 `notes/`에 있다. "버그가 있음을 단언하는" 테스트(§3, §4, §5)는 `VERIFY_FINDINGS`의 수정이 들어가면 뒤집어야 한다.

## 실행

```sh
cd verify
lake exe cache get    # 처음 한 번: Mathlib 빌드 캐시
lake build            # 오류 없이 끝나면 모든 정리가 성립한다
lake env lean ../tools/lean-axioms.lean   # 모든 SyncModel 상수가 쓰는 공리의 합집합과 표준 공리 밖의 것(상수 7,582개, 공리는 propext·Classical.choice·Quot.sound뿐)

cargo test --release -p gleanash-core --test model_refinement --test merge_model --test user_props --test vault_model --test member_model --test dedupe_model
cargo test --release -p gleanash-store --test identity_model --test library_folder
cargo test --release -p gleanash-sync --test model_engine --test model_blobs
# 규모: MODEL_SEEDS / MODEL_STEPS, MERGE_SEEDS / MERGE_STEPS, USER_SEEDS / USER_STEPS,
# VAULT_SEEDS / VAULT_STEPS, IDENTITY_SEEDS / IDENTITY_STEPS, ENGINE_SEEDS / ENGINE_STEPS,
# MEMBER_MODEL_SEEDS / MEMBER_MODEL_STEPS, DEDUPE_MODEL_SEEDS / DEDUPE_MODEL_STEPS,
# MODEL_BLOB_SEEDS / MODEL_BLOB_STEPS
node web/tests/edit_buffer.mjs [msedge.exe]
```

Lean 툴체인은 `elan`으로 설치한다(Windows: `scoop install elan`). 버전은 `lean-toolchain`, Mathlib은 `lakefile.toml`에 고정되어 있다.

## 11. 지금 코드의 동기화 엔진과 Y2 (`Engine2*.lean`)

§4의 모델은 A1·F1·F2·A7·G3 전의 엔진이다. `Engine2.lean`이 지금 코드(내구 벡터 `dv`로 hello·ack, flush 뒤 준비된 모든 피어에게 ack, 보류, 같은 벡터의 합집합 수리, 출처 확인은 받아들임으로 가정)를 다시 모델링했다. 자세히 `notes/engine2.md`.

| 명제 | 결과 | 정리 |
|---|---|---|
| Y1 (지금 코드) | 증명됨 | `LStep.refines`, `SReach2.reach`, `SReach2.vers_eq`, `SReach2.converge` |
| 정직한 메시지, 교체 없음 | 증명됨 | `SReach2.ha`, `SReach2.no_rot` |
| 연결의 불변식 (믿음, `no_gap`, 전체 대조 파이프라인, 나간 listing이 끝나는 길) | 증명됨 | `SReach2.inv2`, `Inv2.no_gap` |
| A7: 정직한 시스템의 합집합 수리는 아무것도 가져오지 않는다 | 증명됨 | `lost_empty` |
| **Y2** | 증명됨: 연결된 두 기기(다른 기기와의 연결은 내려가 있음), 쓰기·교체·stall 없음, 약한 공정성 H6 | `quiet_progress`, `not_stuck`, `busy_useful`, 측도 `mu`(`deliver_dec`, `useful_dec`, `qstep`, `lexLt_wf`) |

남은 것: x·y가 셋째 기기와도 연결된 실행, 조각 단위 전송, 숫자 상한(`notes/engine2.md` §4).

연결 테스트 `sync/tests/model_progress.rs`: `model_engine.rs`의 하니스로 정리의 설정을 돌리고, 매 걸음 측도의 관찰 가능한 앞 세 성분(벡터 부족분, 전송 중인 hello, 지평선 부족분)이 사전식으로 오르지 않음과 U 상한을, 정지마다 벡터·체크섬이 같음(`not_stuck`)을 확인한다. 옛 테스트의 증명되지 않은 상한 `quiet_bound` 대신 증명된 측도의 성분을 확인한다(나머지 성분은 기계 내부 상태라 공개 API로 보이지 않는다).

결과(디버그 빌드): 300 seed × 300걸음, 조용한 단계 최대 35걸음(합 5,612), 커밋 14,398, 전체 대조 339, listing 1,049, 시작 때 벡터가 다른 경우 296/300, 위반 0. 돌연변이(`sync/src/machine.rs`, 하나씩, 되돌린 뒤 `git diff --stat`로 소스 변경 없음 확인, 50 seed):

| 넣은 버그 | 결과 |
|---|---|
| ack가 나간 listing을 풀지 않음 (`full_out` 해제 조건을 거짓으로) | seed 12: "quiescent with different vectors (not_stuck)" |
| hello를 받으면 hello로 답함 | seed 0: 20만 걸음 안에 정지하지 않음 (hello 수는 그대로라 측도의 앞부분 검사는 못 잡고, 진행 검사가 잡는다) |
| `Missing` 뒤 `full_req`를 보내지 않음 | 무작위 단계만으로는 잡지 못했다(50 seed 통과: 두 기기만으로는 낡은 답의 `Missing`이 드물다). 그래서 대본 테스트 `stale_missing_is_reached_and_recovered`를 더했다(listing 둘이 엇갈려 첫 want의 답이 둘째 listing을 만남: 40번 중 23번 `Missing` → `full_req`). 이제 seed 2에서 "quiescent with different vectors (not_stuck)"로 잡힌다 |

## 12. 고친 규칙과 정리의 전제

§9의 "아직 다른" 줄을 규칙마다 코드와 대조했다: `notes/refresh-fixes.md`. 새 정리: `F2Full.f2_full` — `local_writes`(모든 자기 id의 dot + 다시 적용을 기다리는 기록)가 0이고 `safe_v`가 보관 기기의 도달 가능한 상태 아래이면 이 기기의 모든 쓰기(삭제·항목 아닌 레코드 포함)가 그 상태에 반영되어 있다(F2의 완전한 형태). 예외: 보관 기기를 더 오래된 사본으로 복원, `mine`을 잃음, 나중에 끊긴 보관 기기. `cex_role_switch`는 코드의 `vouched`가 막지만 Lean 확장(누가 확인했나, 역할 변경)은 하지 않았다.

릴리스 빌드: 200 seed × 300걸음 통과(조용한 단계 최대 35걸음, 전체 대조 212, listing 691), 대본 테스트 40번 중 23번 `Missing`.
