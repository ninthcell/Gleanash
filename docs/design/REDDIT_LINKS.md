# Reddit 링크 가져오기 설계 (GL-425)

Reddit 글 주소를 넣으면 그 글의 사진·갤러리·동영상을 스크랩북에 가져온다. YouTube·Bilibili·Vimeo·X 링크와 같은
경로(`src/fetch.rs` → `Page` → `backend.rs` `Job::ImportUrl` / `session_link.rs` 채우기 / `fetch_url`)에 얹는다.
웹 앱(Gleanash Go)은 지금처럼 주소만 저장하고 데스크톱이 받아 온다. 그래서 일은 거의 데스크톱의 `src/`에서 끝난다.

## 1. 지금 왜 안 되나 (2026-12-12 확인)

| 요청 | 결과 |
|---|---|
| `www.reddit.com/r/<sub>/comments/<id>/` | 200이지만 8 KB짜리 JS 작업증명 챌린지 페이지 (`<title>Reddit</title>`, og 태그 없음) → 지금 앱은 "그림을 찾지 못했습니다" |
| `old.reddit.com/...` | 로그인 페이지 |
| `www.reddit.com/....json`, `.rss` | 403 / 429 |

**방침 (halla, 코멘트 4504): 봇 챌린지를 뚫는 일은 하지 않는다.** 위 세 곳은 쓰지 않는다. 아래 두 가지만 쓴다.

## 2. 쓰는 것: 공식 임베드 페이지와 서버 리다이렉트

**임베드 페이지** `https://embed.reddit.com/r/<sub>/comments/<id>/`는 Reddit이 남의 사이트에 글을 넣으라고 내주는
페이지다(`robots: noindex,indexifembedded`). 서버에서 그려진 HTML로 오고 챌린지가 없다. 그 안에 다음이 있다.

- `<shreddit-screenview-data data="{&quot;post&quot;:{…,&quot;url&quot;:…,&quot;type&quot;:…}}">`: 글의 종류(`image`, `gallery`, `video`,
  그 밖의 값)와 주소.
  - `image`: `https://i.redd.it/<media>.<ext>`가 원본이다(확인: 1.1 MB JPEG).
  - `gallery`: `https://www.reddit.com/gallery/<id>`.
  - `video`: `https://v.redd.it/<vid>`.
- 제목: `<h1 …>제목</h1>` (`<title>`은 "Reddit - The heart of the internet"뿐이다).
- 갤러리: `<gallery-carousel>` 안의 `slot="page-N"`마다 `preview.redd.it/<slug>-v0-<media>.<ext>?…`가 하나씩 있다.
  원본은 `https://i.redd.it/<media>.<ext>`다(확인: 7장 모두).
- 동영상: `<shreddit-player … packaged-media-json="{playbackMp4s:{duration, permutations:[{source:{url, dimensions:{width,height}}}]}}" poster="…">`.
  - `packaged-media.redd.it/…/m2-res_<h>p.mp4?…&e=<만료>&s=<서명>`는 **소리까지 든 MP4 한 파일**이다(확인: `soun`·`vide`
    트랙이 둘 다 있다).
  - 로그인하지 않으면 최대 854p 정도다.
  - 이 값은 몇 시간 뒤 만료되므로 받을 때 바로 쓴다.
- `packaged-media-json`이 없는 동영상도 있다(확인 8개 중 1개). 이때는 HLS 재생목록만 있고, 비디오와 오디오가 따로
  나뉜 CMAF 조각이다. `v.redd.it/<vid>/DASH_*.mp4`는 403이다.
- 서브레딧 이름은 확인하지 않는다: `/r/x/comments/1yilojd/`도 같은 글을 준다.
- 없는 id는 200에 글 데이터 없이 온다.

**서버 리다이렉트**는 평범한 30x다(챌린지가 아니다). 따라가서 마지막 주소에서 id만 읽고, 그 페이지 본문은 버린다.

| 주소 | 가는 곳 |
|---|---|
| `v.redd.it/<vid>` | 302 → `www.reddit.com/video/<vid>` → 301 → 글 퍼머링크 |
| `www.reddit.com/r/<sub>/s/<code>` (앱 공유 링크) | 307 → 글 퍼머링크 (틀린 code는 서브레딧으로) |
| `redd.it/<id>`, `www.reddit.com/gallery/<id>` | 301 → `www.reddit.com/comments/<id>` (서브레딧 없음) |

`i.redd.it`, `preview.redd.it`, `packaged-media.redd.it`는 그냥 그림·동영상 파일이라 지금도 `Page::Media`로 받는다.

오임베드(`www.reddit.com/oembed?url=`)는 제목만 주고, 서브레딧이 없는 주소는 400으로 거절한다. 그래서 쓰지 않는다.

## 3. 동작 (권하는 안 기준)

1. 주소가 Reddit 글 주소면(§4 표) 바로 임베드 페이지를 받는다. 아니면 지금처럼 받는다. 리다이렉트가 Reddit 글
   주소에서 끝나면(`v.redd.it`, `/s/`) 그 주소에서 id를 읽어 임베드 페이지를 받는다.
   - 공개 주소 검사(`PublicOnly`)는 그대로 모든 요청에 걸린다.
2. 글 종류에 따라:
   - `image`: `i.redd.it` 원본 → 그림 항목. 이름은 글 제목, 출처 주소는 글 주소.
   - `gallery`: 원본 N장(최대 20장) → 항목 N개, 순서대로.
   - `video`에 `packaged-media`가 있으면: 높이가 가장 큰 MP4(200 MiB `LIMIT` 이하) → 동영상 파일 항목.
   - `video`에 `packaged-media`가 없으면: 링크 항목(▶ 누르면 Reddit 임베드 플레이어). 미리보기는 `poster`.
   - 그 밖(링크 글, 글만 있는 글, NSFW로 막힌 글, 없는 글): 결정 5·6.

## 4. 알아보는 주소

호스트는 정확히 다음 중 하나다(포트·`user@`가 있으면 아님, 지금 `embed_link`와 같은 규칙): `reddit.com`, `www.`, `old.`, `new.`, `np.`,
`m.`, `sh.`, `i.reddit.com`, 그리고 `redd.it`.

| 경로 | 글 |
|---|---|
| `r/<sub>/comments/<id>[/<slug>[/<comment>]]` | `<sub>`, `<id>` |
| `user/<u>/comments/<id>…`, `u/<u>/comments/<id>…` | 서브레딧 `u_<u>` |
| `comments/<id>…`, `gallery/<id>` (redd.it는 `<id>`) | 서브레딧 없음 → 결정 7 |

`<id>`는 base36 소문자·숫자 1~10자다. `<sub>`은 영문·숫자·`_` 2~21자다. 둘 다 이 검사를 통과한 것만 임베드 주소에 넣는다
(주소 주입 방지, `embed_link`처럼). `v.redd.it/<vid>`와 `/r/<sub>/s/<code>`는 글 주소가 아니다. 리다이렉트를 따라간
뒤에 판단한다.

## 5. 결정할 것 (번호로 답해 주세요)

1. **동영상을 파일로 받을지.** 권함: **MP4를 받아 동영상 항목으로**(`packaged-media`의 가장 큰 것). 이유: 이슈가 "동영상을 가져오기"이고, Reddit 글은 잘 지워지며, 소리가 든 한 파일이 이미 있다. (다른 안: X처럼 모두 링크 항목.)
2. **`packaged-media`가 없는 동영상.** 권함: **링크 항목 + Reddit 임베드 플레이어**(포스터가 미리보기). 이유: 조각 두 갈래를 먹싱하는 코드를 들이지 않고도 볼 수 있다. 대가는 `embed_link`에 `"reddit"`이 생기고 CSP `frame-src`에 `https://embed.reddit.com`가 붙는 것이다. Reddit 임베드는 추적 스크립트를 싣지만, X처럼 ▶를 누를 때만 불린다. (다른 안: 포스터 그림만 받기, 또는 "그림을 찾지 못했습니다".)
3. **갤러리.** 권함: **모든 장을 각각 항목으로, 최대 20장**. 이유: 사진을 모으는 앱이라 첫 장만 받으면 잃는 게 크다. 20은 한 번에 받는 양(약 20×수 MB)을 묶어 둔다.
4. **그림 해상도.** 권함: **`i.redd.it` 원본**. 이유: `preview.redd.it`은 최대 1080px webp로 다시 압축된 것이다.
5. **바깥 링크 글**(`post.url`이 imgur·YouTube 같은 다른 사이트). 권함: **그 주소를 한 번만 지금의 일반 경로로 받는다**(다시 Reddit이면 따라가지 않는다). 이유: 사람은 그 글의 그림·영상을 원한다. YouTube면 지금처럼 링크 항목이 된다.
6. **글만 있는 글, NSFW로 미디어가 막힌 글, 없는 글.** 권함: **"그 주소에서 그림을 찾지 못했습니다"**(`not_found`). 이유: 지금 그림 없는 페이지와 같은 결과고 새 문구가 필요 없다. 웹 앱에서는 주소만 남는다.
7. **서브레딧 없는 주소**(`redd.it/<id>`, `/comments/<id>`, `/gallery/<id>`). 권함: **임베드 주소에 자리표시 서브레딧을 넣는다**(`/r/u_/comments/<id>/`처럼 검사를 통과하는 고정값, 오늘 `/r/x/`로 확인). 이유: 다른 공식 경로(오임베드)는 이런 주소를 거절하고, `www` 페이지는 챌린지다. Reddit이 나중에 서브레딧을 확인하기 시작하면 이 형태만 "찾지 못함"이 된다. `real_sites`가 그걸 잡는다.
8. **HTML 구조에 기대는 위험.** 권함: **받아들인다.** 파서는 `screenview-data`의 `type`·`url`을 먼저 보고, 마크업에서 읽는 것(`packaged-media-json`, 갤러리 슬롯, `<h1>`)은 없어도 앞의 단계로 물러난다(동영상→링크 항목, 갤러리→`screenview`의 대표 그림 하나, 제목→글 주소). 이유: 공식 JSON API는 로그인·OAuth 앱 등록이 필요하다.

## 6. 단계 (Hard Worker 하위 이슈 하나씩)

각 단계는 앞 단계 위에 쌓이고, 끝나면 `cargo test -p gleanash --lib`가 통과해야 한다.

### 단계 1. 주소 알아보기: `src/reddit.rs` (새 파일)

- `pub fn post_of(url: &str) -> Option<Post>`, `Post { sub: Option<String>, id: String }`, `Post::embed_url()`(결정 7의
  자리표시 포함). §4 표 그대로.
- `fetch.rs`가 쓰는 데스크톱 전용 모듈이다(웹은 주소를 해석하지 않는다).
- 테스트: 표 형식 단위 테스트. 각 형태, 대소문자, 쿼리·조각, 틀린 id·sub, `reddit.com.evil.com`, 포트, `user@`,
  `v.redd.it`·`/s/`는 `None`.
- 결정 2를 권하는 안으로 받으면 이 단계는 `core/src/embedlink.rs`를 건드리지 않는다(단계 5에서).

### 단계 2. 임베드 페이지 파서: `src/reddit.rs`

- `pub fn parse_embed(html: &str) -> Embed`. 결과는 `Embed { title: String, kind: Kind }`이고, `Kind`는 `Image(url)`,
  `Gallery(Vec<url>)`, `Video { mp4s: Vec<(u32 /*height*/, url)>, poster: Option<url> }`, `Elsewhere(url)`, `Nothing` 중 하나.
- HTML 엔터티는 `fetch.rs`의 `unescape`를 다시 쓴다(`pub(crate)`로).
- 주소는 모두 검사한다: `https://`, 호스트가 `i.redd.it` / `preview.redd.it` / `external-preview.redd.it` /
  `packaged-media.redd.it` 중 하나(`Elsewhere`만 아무 `web_url`).
- 갤러리 원본은 `preview` 주소의 `-v0-<media>.<ext>`에서 `i.redd.it/<media>.<ext>`를 만든다. `<media>`는 영문·숫자,
  `<ext>`는 jpg/jpeg/png/gif/webp만. 20장에서 자른다.
- 결정 8의 물러나기를 여기서 한다.
- 픽스처: 실제 임베드 페이지에서 필요한 부분만 잘라 `src/reddit_fixtures/{image,gallery,video,video_hls,link,text,missing}.html`로 둔다.
  - 개인 정보가 없는 공개 글이어야 한다. 아래 id는 조사 때 쓴 것이다.
    - 그림: r/pics `haucpf`
    - 갤러리: r/pics `1yilojd`
    - 동영상: r/oddlysatisfying `1yiwfw9`
    - HLS만: r/interestingasfuck `1yiskcf`
  - 링크 글과 글만 있는 글은 직접 찾는다.
- 테스트: 픽스처마다 기대 `Embed`. 엔터티가 든 제목. 서명이 든 MP4 주소의 `&amp;`. 나쁜 호스트는 버린다.

### 단계 3. 받기: `src/fetch.rs`에 연결 (그림·동영상·링크 글)

- `fetch_with`에서:
  - 입력 주소가 `post_of`면 바로 임베드 페이지를 받는다.
  - 아니면 지금처럼 받은 뒤, `got.final_url`이 `post_of`면 임베드 페이지를 받는다(`t.co` 처리 옆).
- 결과:
  - `Image` → 원본을 받아 `Page::Image(bytes, file_name, title)`. 원본을 못 받으면(서버가 답한 오류) 같은 처리를 하되,
    `preview` 주소로 한 번 더 받는다.
  - `Video`에 MP4가 있으면 → 높이 순으로 큰 것부터 받는다. 실패하거나 `LIMIT`를 넘으면 다음 것. 결과는
    `Page::Image(mp4 bytes, "<id>.mp4", title)`.
  - `Elsewhere(u)` → `fetch_with`를 `u`로 한 번 더(재귀 깊이 1, Reddit 주소면 멈춤).
  - `Nothing` → `Err(not_found())`.
- `Page::Image`에 동영상 바이트를 실어도 되는 이유:
  - `add_file_named`(`src/session.rs`)는 `add_file_ex`와 같은 일반 경로다.
  - `fill_records`의 bare 경로는 `store_blobs`라 종류를 가리지 않는다.
  - 다만 이미 링크 항목인 레코드(`fill_links`)는 미리보기를 못 만든다(`make_preview` 실패). 이 경우는 미리보기 없는
    링크로 남는데, 지금 동작과 같다.
  - 이름이 헷갈리면 `Page::Image`의 문서 주석을 "그림 또는 글이 가리키는 미디어 파일"로 고친다.
- 테스트(`src/fetch_tests.rs` 가짜 웹에 `embed.reddit.com/...`, `i.redd.it/...`, `packaged-media.redd.it/...`, `v.redd.it` 302
  사슬, `/s/` 307, `www.reddit.com` 챌린지 페이지 흉내를 넣는다):
  - 각 형태 → 기대 `Page`.
  - `www.reddit.com` 본문을 읽지 않는다는 것: 챌린지 흉내에 og:image를 넣어도 쓰이지 않는다.
  - `real_sites`(`#[ignore]`)에 위 네 id를 더한다.

### 단계 4. 갤러리: 여러 항목

- `Page::Gallery(Vec<(Vec<u8>, String)>, String /*title*/)`를 더한다. 원본은 차례로 받는다. 한 장이 실패하면 빼고
  이어 가고, 다 실패하면 `not_found`.
- `backend.rs` `Job::ImportUrl`: 장마다 `add_file_named`(제목 + " (i/N)", 출처는 글 주소). `Reply::Added`에 모든 id,
  메시지는 `added_message`.
- `session_link.rs`:
  - `fill_records`(주소만 있는 항목)와 `fetch_for_peer`에서 그 레코드는 1장으로 채운다.
  - 나머지는 같은 폴더에 새 항목으로 더한다(`add_file_ex`처럼, 출처는 글 주소).
  - 같은 그림이 이미 있으면 지금 규칙대로 합친다.
  - 두 번 채워져도(자동 채우기 + 다른 기기의 `fetch_url`) 나머지가 두 번 생기지 않는지 확인한다. `claim_fill`이 막지만,
    내용 해시 합치기로도 같은 항목이 된다.
- `Page::picture`/`title`에 갤러리 팔을 더한다.
- 테스트: `control_tests.rs`의 가짜 fetcher로 ImportUrl 3장 → 항목 3개, 순서와 이름. 주소만 있는 항목 채우기 → 1 + 2.
  `fetch_url` 경로도 같다.

### 단계 5. HLS만 있는 동영상: 링크 항목과 임베드 플레이어 (결정 2를 권하는 안으로 받았을 때)

- `core/src/embedlink.rs` `embed_link`과 `web/js/1-core.js` `embedLink`에 `site: "reddit"`을 더한다.
  - §4 주소(서브레딧 있는 것만, 결정 7 자리표시는 임베드 주소에만) → `embed: https://embed.reddit.com/r/<sub>/comments/<id>/?embed=true`,
    `canonical: reddit:<id>`.
  - `web/tests/embed_links.json`에 사례를 더한다(두 쪽 테스트가 같은 표를 읽는다).
  - X처럼 모든 글 주소가 `embed_link`가 되지만, 링크 항목이 되는 건 `fetch`가 `Page::Link`를 낼 때뿐이다. 그림 글은
    그대로 그림이다.
- `fetch.rs`:
  - `Video`에 MP4가 없으면 → `Page::Link { title, thumb: poster, final_url: 퍼머링크 }`.
  - `is_video`에 `Some("reddit") => false`(브라우저에서 끌어 온 그림은 그림으로 둔다, `video_page`).
- CSP `frame-src`에 `https://embed.reddit.com`을 더한다. 바꿀 곳:
  - `desktop-tauri/tauri.conf.json`
  - `web/build.mjs`
  - `docs/DESKTOP_IPC.md` (791행 근처)
  - `web/tests/embed_viewer.mjs`의 `FRAMES`·`SITES`·사이트 목록
- 플레이어의 테마·언어를 X처럼 뷰어가 붙이는지 `web/js/4-viewer.js`에서 확인한다.
- `desktop-tauri/tools/e2e-embed.mjs`에 Reddit HLS 글 하나를 더한다(네트워크 필요, 스윕 밖).
- 테스트: `node web/tests/embed_links.mjs`, `cargo test -p gleanash-core embedlink`, `node web/tests/embed_viewer.mjs`.

### 단계 6. 문서와 마무리

- `docs/ARCHITECTURE.md` §7(주소 받기)에 Reddit 경로를 적는다: 임베드 페이지만 읽고 www·old·JSON은 읽지 않는다,
  갤러리, 동영상.
- `web/README.md`·`desktop-tauri/README.md`의 테스트 표 문장(사이트 목록)과 `fetch.rs` 주석의 사이트 목록을 고친다.
- 이 문서를 지우거나, 구현된 내용을 ARCHITECTURE로 옮기고 남은 위험(결정 7·8)만 남긴다.
- 수동 확인: 데스크톱(`GLEANASH_APPDATA=<임시>`)에 그림·갤러리·동영상·HLS·`/s/`·`v.redd.it` 주소를 하나씩 붙여 넣는다.
  Go에서 같은 주소를 넣어 데스크톱이 채우는지 본다.

## 7. 불변식

- 동기화·저장 형식은 바뀌지 않는다. 항목은 지금 있는 종류(그림·동영상 파일, 링크 항목)로만 생긴다.
- 단계 5는 `embed_link`의 결과를 바꾸므로 불변식 8(데스크톱과 웹의 같은 결과)에 닿는다. 공유 표
  `embed_links.json`이 두 쪽을 묶는다. `linkHash`/`link_hash`의 canonical이 `reddit:<id>`가 되므로, 같은 글의 다른
  주소 형태가 한 링크 항목으로 합쳐진다.
- 단계 4는 `fetch_url` 하나에 항목이 여러 개 생긴다. 그래도 커밋마다 지금의 `add_file_*` 경로를 거치므로
  불변식 2와 4(내구성, 자기 편집 기록)는 그대로다.
