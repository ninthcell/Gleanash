# 신원과 로컬 내구성 (U1–U6, D1–D5)

`Store.lean`의 정리는 모두 "dot 하나는 쓰기 하나"(`ev`가 함수)를 가정한다. 이 문서는 그 가정을 지킨다는 장치(내구성 게이트, 앱 데이터의 표식, id 교체, 브라우저의 단일 쓰기)를 모델링하고 증명한 결과다. 파일은 `SyncModel/Identity.lean`, `IdentityNecessity.lean`, `Durable.lean`, `Tabs.lean`이다.

**결론부터:** 지금 코드의 표식 규칙으로는 U1이 거짓이다(구체 반례 두 개, 실제 `Store`에서도 재현). 규칙에 "지난 세션이 깨끗이 닫혔는가"를 더하면 U1이 성립하고, 그때 `Store.lean`의 가정이 실행 전체에서 성립해 `converge` 등이 노출된 모든 상태에 그대로 적용된다. D4와 D3에도 각각 좁은 반례가 있다.

## 1. 결과

| 명제 | 상태 | 정리 |
|---|---|---|
| U1 | **코드 그대로는 거짓.** 고친 규칙으로 증명 | 반례 `copy_elsewhere_breaks_u1`, `restore_breaks_u1`. 증명 `u1_clean`, `no_dot_two_writes` |
| U2 | 증명 (어떤 표식 규칙에서도, 즉 지금 코드) | `u2_survives`, `gate_durable` |
| U3 | **코드 규칙은 거짓.** 고친 규칙으로 증명 | `u3_clean` (규칙이 id를 유지시키면 그 id의 다음 dot은 어디에도 없다) |
| U4 | 증명 (Web Locks + 잠금 안의 catch-up) | `u4_single_writer`, `no_dot_twice`. catch-up을 빼면 반례 `catchup_needed` |
| U5 | 증명된 부분: 형제는 서로 다른 device id에서 온다 | `one_live_per_device`, `reach_own_ctx` |
| U6 | 증명 (지금 코드) | `u6_new_id_durable` |
| D1 | 증명 (바이트 단위) | `recover_prefix`, `recover_has_durable`, `truncate_exact` |
| D2 | 증명 | `snapshot_journal` |
| D3 | **코드의 sweep은 조건부.** 플러시 직후 sweep으로 증명 | 반례 `sweep_unflushed_breaks_d3`, 증명 `file_before_record` |
| D4 | **남은 길이 기록이 있으면 거짓.** 없을 때 증명 | 반례 `stale_len_breaks_resume`, 증명 `resume_prefix` |
| D5 | 증명 | `cut_inside_unit` |
| 보상 | 고친 규칙에서 증명 | `store_assumption_holds`, `exposed_converge` |

### 정리 한 줄씩

| 정리 | 내용 |
|---|---|
| `u2_survives` | 폴더가 자기 id로 보인(hello·delta) dot은 fsync된 앞부분에 있다. 그 뒤 어떤 전원 차단(`dur` 이상을 남기는 어떤 자르기)에서도 같은 id로 돌아오고 그 dot의 쓰기를 갖는다 |
| `gate_durable` | 실행 중인 저장소가 보일 수 있는 자기 dot(내구 표시 아래)은 모두 fsync된 앞부분에 있다 |
| `u6_new_id_durable` | 현재 id의 내구 표시가 0보다 크면(그 id의 dot이 보일 수 있으면) 교체 단위가 fsync되어 있다. 어떤 전원 차단도 옛 id를 되살리지 않는다. 플러시가 교체와 겹쳐도 `raise`는 캡처한 id가 지금 id일 때만 표시를 올리므로 성립한다 |
| `copy_elsewhere_breaks_u1` | 커밋 → fsync 전에 폴더 복사 → 전원 차단으로 그 커밋 유실 → 복사본을 다른 컴퓨터에서 열면 교체하고 옛 id의 그 dot을 남의 dot으로 보임 → 원본은 카운터 = 표식이라 id를 유지하고 같은 dot을 다른 내용으로 씀 → 둘 다 보인다 |
| `restore_breaks_u1` | 같은 시작에서, 원본이 같은 dot을 다시 쓰고 보이고 깨끗이 닫힌 뒤, 옛 복사본을 제자리에 복원하면 카운터 = 표식이라 id를 유지하고 옛 쓰기를 보인다 |
| `u1_clean` | `cleanRule`에서는 전원 차단·강제 종료·복사·복원·다른 경로/컴퓨터에 놓기·저장소 삭제·동기화가 어떻게 섞여도 한 dot으로 다른 두 쓰기가 보이지 않는다 |
| `no_dot_two_writes` | 더 강하게: 폴더, 저장해 둔 복사본, 보인 것 어디에서도 한 dot은 쓰기 하나다 |
| `u3_clean` | `cleanRule`이 id를 유지시킨(또는 새 id로 시작한) 프로세스의 다음 dot은 세상 어디에도 없다 |
| `store_assumption_holds` | `cleanRule`에서 매 시점, 하나의 이력 `ev`가 보인 모든 쓰기를 설명하고, 보인 모든 상태와 실행 중인 모든 레플리카가 `Reach ev`다. 따라서 `Reach.vers_eq`, `converge`, `delta_vers_eq_full`, `no_resurrection`, `concurrent_survives`, `sync_both_ways`, `rejoin`이 그대로 적용된다 |
| `exposed_converge` | 어떤 두 기기가 보인 상태든 벡터가 같으면 버전이 같다(가정 없이) |
| `reach_replay` | 유효한 저널을 재생한 레플리카는 아는 쓰기와 덮는 dot이 정확히 같고, 그 쓰기들과 맞는 어떤 `ev`에 대해서도 `Reach ev`다(`Store.lean`과의 연결) |
| `one_live_per_device` | 한 레플리카는 한 레코드에 같은 device id의 살아 있는 버전을 둘 갖지 않는다(같은 id의 나중 쓰기는 앞의 쓰기를 보았으므로 대체한다) |
| `u4_single_writer` | 브라우저 탭들이 잠금 안에서 따라잡은 뒤에만 dot을 내면, 한 dot으로 다른 두 쓰기를 보이지 않는다. 트랜잭션 실패·탭 종료·브라우저 종료가 어디서 끼어도 |
| `catchup_needed` | 잠금은 잡되 따라잡지 않으면 두 탭이 같은 dot을 저널에 쓴다 |
| `recover_prefix` | 저널을 어느 바이트에서 자르든 `disk::parse`는 자르기 전에 본문·커밋 줄이 모두 있는 단위들, 즉 앞의 `n`개를 복구하고 `valid_end`는 그 끝이다 |
| `recover_has_durable` | 바이트가 모두 자르기 앞에 있는 단위(특히 fsync된 단위)는 복구된다 |
| `truncate_exact` | `valid_end`에서 파일을 자르면 정확히 그 `n`개 단위의 인코딩이 남는다(이후 추가가 깨끗한 줄에서 시작) |
| `cut_inside_unit` | 단위 `j`의 바이트 안에서 잘리면 정확히 `j` 앞까지 복구된다. 받은 delta(레코드·벡터·horizon이 한 단위)는 전부 적용되거나 전혀 안 된다 |
| `snapshot_journal` | seq `s`의 스냅샷 + `s+1` 이하에서 시작하는 연속 저널(옛 것, 새 것, 어디서 잘렸든)의 재생 = 전체 이력의 앞 `max s j`개. 압축의 모든 충돌 지점(스냅샷 rename 전, rename과 저널 교체 사이, 교체 뒤)이 여기에 든다 |
| `resume_prefix` | 길이 기록이 남아 있지 않은 새 부분 파일에서 시작하면, 쓰기·체크포인트·전원 차단·다시 열기가 어떻게 섞여도 열린 받기의 `[0, len)`은 보낸 쪽 바이트다 |
| `stale_len_breaks_resume` | 이전 부분 파일의 길이 기록이 남아 있으면 이어받기가 쓰레기 바이트 위에서 재개된다 |
| `file_before_record` | 파일을 먼저 쓰고(호출자 규약) sweep이 플러시 직후에만 지우면, 어떤 전원 차단 뒤에도 살아 있는 레코드의 파일이 있다 |
| `sweep_unflushed_breaks_d3` | 메모리 상태를 보는 sweep은 fsync 안 된 삭제를 보고 파일을 지울 수 있고, 전원 차단이 레코드를 되살린다 |

## 2. 모델

**폴더 = 한 경로의 라이브러리 폴더.** 저널 단위 목록(`init` = `Store::create`의 스냅샷, `loc` = 로컬 커밋(dot과 쓰기), `dlt`/`ful` = 받은 delta/전체 대조(보낸 쪽이 보인 상태와 그 쓰기를 실음), `prn` = tomb 정리, `rot` = 교체), fsync된 개수 `dur`, 실행 중인 프로세스. 스냅샷 + 저널은 하나의 단위 목록이다. 둘이 같다는 것이 D1·D2다. 쓰기 = `Store.lean`의 event + 페이로드(nonce). event가 같아도 봉인된 내용이 다르면 다른 쓰기다.

**세계:** 경로별 폴더, 경로별 표식(앱 데이터. 다른 컴퓨터는 다른 경로로 나타낸다), 저장해 둔 복사본들, 보인 것(`E` = 보인 상태 전체(delta·listing·fetch), `X` = 보인 쓰기 하나하나(hello 벡터 포함)).

**사건(임의 순서, 임의 개수):** create, open(표식 규칙을 만족하면 유지, 아니면 교체 후 fsync 후 표식), commit(`NeedRotation`이면 거부), recvD(`Gap`·`NeedFull` 검사 통과), recvF, prune, rotate(게이트가 열려 있을 때만), send(게이트가 열려 있을 때만), hello(자기 dot은 내구 표시까지), 플러시 3단계(fsync: 장치·카운터 캡처와 fsync / marker / raise: 캡처한 id가 지금 id일 때만 `mark_durable`. 플러시는 하나씩(writer 잠금), 사이에 무엇이든 끼어든다), close(깨끗한 종료), cut(전원 차단·강제 종료), copy(지금 읽히는 대로: fsync 안 된 것 포함, 단위 경계의 아무 앞부분), restore(같은 경로에 복사본), place(새 경로·다른 컴퓨터에 복사본), wipe(폴더·브라우저 저장소 삭제).

**가정(공리가 아니라 정의로):**
- H4 = `cut`의 정의: 쓴 단위의 앞부분 중 fsync된 단위를 포함하는 아무 것이 남는다. 단위가 입자인 것은 D1이 바이트 수준에서 보인다. 표식 쓰기(임시 파일 + rename)는 돌아오면 원자적이고 내구적이다.
- H5 = 브라우저 `persist`의 정의: 끝난 strict 트랜잭션은 저널에 있고, 실패하거나 끊긴 것은 없다.
- H7 = 위 사건이 폴더와 표식을 되감거나 복제하는 유일한 길이다(앱 데이터까지 통째 복원하는 경우는 밖).
- 새 device id는 서로 다르다(모델은 카운터에서 뽑는다. 코드는 70비트 난수).
- serde: 본문 줄은 자기 자신으로 읽히고, 커밋 줄 `{"c":seq}`는 본문이 아니며 자기 seq로 읽힌다(`Codec.Sound`). JSON 줄에는 생 줄바꿈이 없다.
- U5에서 남는 시계 가정: `tick`이 `observe`한 것보다 크다(최댓값 예외는 README 그대로). 스탬프 유일성 자체는 형제끼리는 device id 부분만으로 성립한다.

**범위 밖:** 엔진(`sync/`)이 이 전이만 한다는 것(Y1), 실기기의 fsync·rename 의미, Web Locks가 없는 브라우저의 `claimTab`(700ms 안 메시지 도착에 기댄다), 페이로드·암호화.

## 3. 찾은 것

### 3.1 U1이 지금 코드에서 깨진다 (실제 버그, 드묾)

**경로:** `Store::open`(`store/src/lib.rs`)의 `same = marker.device == rep.device() && rep.counter() >= marker.counter`. 표식은 "이 폴더가 보인 것"의 상한이지 "이 폴더의 사본 어딘가에 있는 것"의 상한이 아니다.

**실행:** 커밋(아직 fsync 전, 0.4초 창) → 그 순간 폴더가 복사됨(백업 도구, 클라우드 동기화, 앱이 도는 중이나 강제 종료 직후의 `cp`. 복사는 OS 캐시를 읽는다) → 원본 쪽 전원 차단으로 그 커밋 유실 → ① 복사본을 다른 경로/컴퓨터에서 열면 교체하고 옛 id의 그 dot을 보인다. 원본은 카운터 = 표식이라 id를 유지하고 같은 dot을 다른 내용으로 쓴다. ② 또는 그 복사본을 나중에 제자리에 복원하면, 원본이 그사이 같은 dot을 다시 쓰고 닫혔어도 카운터 = 표식이라 id를 유지한다. 결과: 같은 dot의 두 쓰기가 다른 피어들에 퍼지고, 둘을 다 가진 피어는 `Collision`, 하나씩 가진 피어들은 같은 벡터로 다른 버전(Y4의 "기록이 어긋났습니다")이 된다.

**고치는 법(증명한 것):** 표식에 "깨끗이 닫힘" 표시를 더한다. `close()`/`Drop`의 마지막 플러시 뒤에 `(device, counter, clean=true)`를 쓰고, `open`은 이것이 있고 id가 같고 카운터가 표식 이상일 때만 id를 유지하며, 유지하면 곧바로 `clean=false`를 쓴다(내구적으로, 아무것도 쓰기 전에). 강제 종료·전원 차단 뒤에는 항상 교체한다(비용: 충돌 때마다 벡터 항목 하나. `kill.rs`의 "강제 종료 뒤 id 유지" 단언은 바뀌어야 한다). 이 규칙에서는 플러시 중의 표식 갱신이 안전에 필요 없다.

**지금 코드가 지키는 범위:** 복사·복원을 깨끗이 닫힌 폴더에서만 하면 무작위 연결 테스트(아래)에서 U1이 깨지지 않았다(증명은 하지 않음).

### 3.2 D4: 남은 길이 기록 (실제 버그, 피해는 막힘)

`Incoming::finish_if`/`abort`는 부분 파일을 지우고 따로 `.len`을 지운다(둘 다 fsync 없음). 그 사이의 충돌이나, 전원 차단이 되돌린 삭제는 길이 기록 `n`을 남긴다. 같은 블롭을 다시 받을 때 `Store::incoming`은 0으로 되돌리고 `0`을 fsync 없이 기록한다. 체크포인트가 1바이트를 fsync하고 `1`을 fsync 없이 기록한 뒤 전원이 나가면 옛 `n`이 돌아오고, 부분 파일이 `n`보다 길면(fsync 안 된 꼬리) 쓰레기 위에서 재개한다. `finish_if`의 파일 키 검사(H1)가 결국 버리므로 데이터 손상은 없지만 받기를 처음부터 다시 한다. 고치는 법: `incoming`에서 기록이 실제와 맞지 않아 되돌릴 때 새 기록을 fsync(또는 `.len`을 먼저 지우고 폴더 fsync).

### 3.3 D3: sweep은 메모리 상태를 본다 (유예 기간에 기댐)

`Inner::sweep`은 `writer_loop`에서 플러시 뒤에 돌지만 원자적이지 않고, "죽었는가"를 메모리의 레플리카에서 본다. 30일 동안 매 sweep에서 죽어 있던 레코드가 마지막 순간 되살아났다가(받은 delta) 다시 지워지고, 그 삭제가 fsync되기 전에 sweep이 파일을 지우고 전원이 나가면, 레코드는 살아 있고 파일은 없다. 플러시와 sweep 사이의 창이 몇 ms라 드물고, 파일은 다른 기기에서 다시 받을 수 있다. 고치는 법: sweep에서 삭제 전에 `flush_now`(또는 내구적인 상태 기준으로 판정).

### 3.4 그 밖에

- **교체 직후의 `flush_now`는 안전에 필요 없다.** 새 id의 dot은 교체 단위보다 뒤에 저널에 들어가고, 그것을 보이려면 교체 단위까지 fsync하는 플러시가 필요하다(`u6_new_id_durable`). 열 때 교체의 `sync_data`도 같다: 빠져도 다음 열기에서 한 번 더 교체할 뿐이다. 필요한 것은 `Replica::rotate`의 게이트(돌연변이 M6이 보여 줌)와 `expose`의 "캡처한 id = 지금 id" 검사다.
- **fsync 안 된 꼬리의 중간이 망가지면(0으로 채워짐 등)** `parse`는 그 줄을 버리고 뒤의 온전한 단위를 받아들여 `journal skips from unit …`으로 열기를 거부한다. 안전하지만(접두사 아닌 상태는 나오지 않음) 전원 차단 뒤 라이브러리가 안 열릴 수 있다. 첫 틈에서 자르는 편이 낫다. H4를 "앞부분이 남는다"로 둔 것이 이 경우를 뺀다.
- **Windows에서 rename의 내구성.** `sync_dir`은 Windows에서 아무것도 안 한다. 표식·스냅샷·저널 교체의 rename이 돌아온 뒤 내구적이라는 것은 NTFS에 거는 가정이다(H4에 넣었다). rename이 전원 차단으로 되돌려지면 표식이 뒤처질 수 있다.
- **폴더 잠금이 없다.** 같은 폴더를 두 프로세스가 열면(앱 데이터가 다른 두 프로필 `GLEANASH_APPDATA`, 네트워크 공유를 두 컴퓨터에서) 둘째는 표식이 없어 교체하므로 U1은 지켜지지만 같은 저널에 번갈아 써서 다음 열기가 `Damaged`가 된다.
- **브라우저 `claimTab`**(Web Locks 없을 때)은 700ms 안 메시지 도착이라는 시간 가정에 기댄다.

## 4. 연결 테스트

`store/tests/identity_model.rs`:
- `identity_and_durability_follow_the_model`: 실제 `Store` 여러 개(실제 폴더와 실제 표식, 컴퓨터 둘 = 앱 데이터 둘)와 피어 `Replica` 둘로, 모델의 사건을 무작위로 섞는다: 커밋, 플러시, hello만, delta·전체 대조로 보이기, 피어에게서 받기(피어가 더 본 경우의 교체 포함), 교체, 압축, 저널의 fsync된 길이 이상 아무 바이트에서 자르는 전원 차단, 깨끗한 종료, 다시 열기, 닫힌 폴더의 복사, 제자리 복원, 다른 경로·다른 컴퓨터에 놓기, "깨끗한 복사 → 더 커밋하고 보이기 → 닫기 → 복원 → 열기"의 연쇄. 디스크는 파일 내용으로 본다(`sync: false`. "fsync됨" = 마지막 플러시·교체·열기·압축이 돌아왔을 때의 저널 길이). 매 단계:
  - U1: 보인 모든 쓰기(delta·fetch의 버전과 tomb)를 dot별로 기록, 한 dot이 다른 쓰기를 보이거나 피어가 `Collision`을 내면 실패.
  - U2/U6: 전원 차단 뒤 다시 열면 id가 그대로이고 카운터가 이 폴더가 보인 자기 dot을 덮는다.
  - D1/D2/D5: 바이트 `c`에서 자른 뒤 연 상태(벡터·digest·horizon) = `c` 이전에 끝나는 마지막 단위 뒤의 상태. 압축이 그 전에 있었어도.
  - 40 seed × 200 단계: 커밋 2,133, 보인 쓰기 1,702, 받기 740(전체 대조 22), 교체 306, 전원 차단 553(그중 fsync 안 된 꼬리 안 281), 복사 301, 복원 187, 다른 곳에 놓기 98, 압축 221.
  - `IDENTITY_UNCLEAN=1`이면 열린 폴더도 아무 때나 복사한다. 그러면 U1이 깨지는 실행을 찾아 보고한다(40 seed 중 1).
- `copy_before_fsync_then_power_cut_shows_one_dot_twice`, `restored_copy_with_equal_counter_shows_one_dot_twice`: 두 U1 반례를 실제 `Store`로 그대로 재현한다(충돌이 실제로 일어남을 단언한다. 버그를 고치면 이 두 테스트를 뒤집어야 한다).
- `stale_length_record_resumes_on_garbage`: D4 반례를 실제 `Incoming`으로 재현한다.

**버그를 일부러 넣어 확인(모두 되돌림):**

| 돌연변이 | 결과 |
|---|---|
| M1 `Replica::commit`이 곧바로 내구 표시를 올림(fsync 전) | seed 0 step 5: 보인 자기 dot을 전원 차단 뒤 잃음 |
| M2 `Store::open`의 표식 검사를 뺌(항상 유지) | seed 0 step 49: U1 깨짐(복원본이 id를 유지하고 같은 dot을 다시 씀) |
| M3 열 때 찢어진 꼬리를 자르지 않음 | seed 0 step 11: 다음 열기가 `journal skips from unit 2 to 4` |
| M4 표식의 카운터 비교를 뺌(id만 비교) | seed 0 step 49: U1 깨짐 |
| M5 `hello_vector`가 자기 항목을 내구 표시로 자르지 않음 | seed 2 step 179: hello로 보인 dot을 전원 차단 뒤 잃음 |
| M6 `Replica::rotate`가 내구 표시를 0으로 되돌리지 않음 | seed 5 step 139: 보인 dot을 전원 차단 뒤 잃음 |

처음 판에서는 M1·M4·M5가 살아남았다. 테스트가 모든 `delta_for`를 플러시로 셌고(이제 저장소가 노출 불가였을 때만), 복원이 대개 다른 id의 복사본이었고, hello가 늘 delta와 함께였다. 셋을 고친 뒤 모두 잡힌다.

`Tabs.lean`(U4)과 `Durable.lean`의 D1/D2는 기존 `store/src/tests.rs`의 "모든 바이트에서 자르기"·"압축의 모든 단계"·`web/tests/store_crash.mjs`가 같은 것을 고정된 이력으로 확인한다. 브라우저 쪽의 새 연결 테스트는 만들지 않았다.

## 5. 실행

```sh
cd verify
lake build SyncModel.Identity SyncModel.IdentityNecessity SyncModel.Durable SyncModel.Tabs

cargo test -p gleanash-store --test identity_model -- --nocapture
# IDENTITY_SEEDS / IDENTITY_STEPS 로 규모 조정, IDENTITY_UNCLEAN=1 이면 아무 때나 복사
```

`#print axioms`(모든 주요 정리): `propext`, `Classical.choice`, `Quot.sound`만. 구체 반례 중 `restore_breaks_u1`, `catchup_needed`는 `propext`만. `sorry`, `axiom`, `native_decide` 없음.
