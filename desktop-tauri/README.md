# Gleanash desktop

The desktop app on Tauri 2 + WebView2: the
`gleanash` library (session, sync, the command dispatcher) behind a frameless window running the shared web UI, the `gl://` protocol for
decrypted previews and originals, tray, single instance, start with Windows.
Transport and protocol: docs/DESKTOP_IPC.md §11.

| Path | What |
|---|---|
| `src/lib.rs` | `Shell`: the dispatcher plus path grants, desktop settings (`desktop-beta.json`), one entry for every transport |
| `../shell/` | `gl://`: previews, originals with ranges, the envelope over `POST /ipc`; worker pool, cancellation; the page's origin and navigation rule (shared with the mobile shell) |
| `src/app.rs` | Tauri: commands `gl`, `gl_json`, `shell`; events; window lifecycle; tray; exit |
| `src/win.rs` | Windows: Run entry, session end, process tree, drag out |
| `src/main.rs` | arguments, single instance, the run loop |
| `src/runtime.rs` | the WebView2 Runtime check at start: no Runtime and a window wanted → a message box offering Microsoft's download, then exit |
| `dev/` | the diagnostic page (served at `/dev/`; `--page dev`) |
| `../web/` | the page shown by default: the web app with its desktop layout (`web/js/7-desktop.js`) over this shell (`web/js/1g-tauri.js`) |
| `capabilities/main.json` | what the page may call: three commands and event listening, nothing else |
| `tests/` | `cargo test -p gleanash-desktop`: IPC (mock runtime), protocol, cancellation, grants, Run entry rules |
| `tools/e2e.mjs` | end-to-end of the shell with a real window (the diagnostic page), CDP only |
| `tools/e2e-ui.mjs` | end-to-end of the web UI in the shell: start screen, create, drop, selection, inspector, folders, viewer, search, an Eagle library import (made up in the test) twice, data safety (최근 삭제, out of space and read-only open through the test-only `test_space`, backup with an unplugged drive), add device, a second profile joins, 연결 끊기, tray, theme, quit, a fourth profile restores the backup, is admitted with 다시 연결 and disconnects the "lost PC"; `--shots` for screenshots |
| `tools/e2e-webdrop.mjs` | end-to-end of a browser's picture dropped on the window: `test_web_drop` → an item at once (name, source address, toast), the hint for `web: true`, the trash refuses, an address alone, a video page's picture as a link item, a mood board's drop point, a file drop still an upload. `gui:webdrop_e2e` in `tools/sweep full` |
| `tools/e2e-plain.mjs` | end-to-end of the "풀어 둔 원본" screen in the shell: a decrypted copy → the line and the first-time toast → the sheet → a file another app saved (written by the test) → 지금 모두 지우기 keeps it → 버리기 / 라이브러리에 추가 / 내보내기 (a folder nobody picked is refused) → no path in any answer or on screen → the sheet opens by itself at the next start; `--shots` |
| `tools/e2e-board.mjs` | end-to-end of the mood board's window in the shell: "always on top" remembered apart for the library and the board; click-through on and off (the window's styles, a hit test and a pixel read from outside through Win32, the tray item, keyboard focus after activation), ended by closing the board, closing to the tray and a restart; F5 / Ctrl+R do not reload; sweep suite `gui:board_window` |
| `tools/e2e-mvhevc.mjs [file…]` | MV-HEVC videos in the shell: two synthetic files (ffmpeg HEVC with the `lhvC` box; `moov` at the end and in front; more files can be named) are dropped in, get a preview and play and seek in the viewer from `gl://`, while the same bytes as a blob URL fail; needs a GPU that decodes HEVC; `GL_EXE`; sweep suite `gui:mvhevc_e2e` |
| `tools/e2e-avif.mjs [file…]` | pictures the `image` crate does not read: an AVIF, an ICO and a TIFF made with ffmpeg (more files can be named) are dropped in and get their previews at once from Windows WIC (`src/wic.rs`) without the page storing any; an SVG is dropped too: the shell has no decoder for it, so the page rasterizes it in an `<img>` and stores its preview with one `set_preview` (PNG, its own size), with no CSP violation; each has its own size, and the grid shows them from `gl://p/`; `GL_EXE` |
| `tools/e2e-embed.mjs [shot dir]` | the embedded players of link items against the real sites (needs the network, so no sweep suite): YouTube, Bilibili, Vimeo and X videos play after ▶, a mixed X post's video goes to the browser (recorded only), a player's frame gets no Tauri object and no command; muted window; `GL_EXE` |
| `tools/e2e-mac.mjs` | (macOS) the Mac app's page in its real WKWebView, a debug build with its window off the screen: a preview of every kind of file, the viewer, the PDF frame, the board's crop key, which navigations the window lets through, the window closed to the menu bar and back; own profile, no network, no input; `--shots`, `--work`, `GL_EXE` (also the sandboxed bundle of `packaging/mac-dev-sandbox.sh`); sweep suite `mac:app` |
| `tools/mac-app.mjs` | (macOS) starts the debug app and drives it over the control channel for a test (WKWebView has no debugging port): `ask` for commands, `evaluate` and `shot` for the page |
| `tools/update-swap.mjs` | the app's own update with real processes (docs/DESKTOP_UPDATE.md §3 B): the swap of `gleanash.exe` and the watcher's "well", the new exe dying or never saying it is well (rolled back, the release marked failed), a rename that fails, a running import (`waiting`, forced, waited for); the Run value `GleanashTest-<pid>` is unchanged; tray only (no window, no input), exe copies in a temporary folder, own profile; `GL_EXE`, `--only=well,dies,timeout,locked,job`; sweep suite `desk:update_swap` |
| `tools/update-measure.ps1` | the four measurements behind the update's design: renaming a running exe, `Zone.Identifier` on a `ureq` download, the swapped exe's streams (SmartScreen's input), Windows Defender (`MpCmdRun -Scan`); results in `results/update-measure-*.json` |
| `tools/eagle-run.mjs <X.library>` | a real Eagle library imported twice into a temporary library and profile; prints numbers only (counts, time, the shell's memory, sizes) and whether the Eagle folder is unchanged |
| `tools/bigvideo.mjs` | a 1.5 GB video (ffmpeg, `BIG_MB`) dropped in, played and seeked ten times with the shell's memory sampled (segmented files: only the covering segments are decrypted); `GL_EXE` for another build |
| `tools/videothumb-bench.mjs` | 동영상 프레임 미리 만들기의 비용 측정: 만든 사진·영상을 가져오고 웹 화면 안의 큐 시제품으로 프레임을 만들며 시간·CPU·메모리·화면 반응을 잰다. `videothumb-media.mjs`(ffmpeg 시험 파일), `proc-sample.ps1`(프로세스 트리 표본) 사용 |
| `tools/cdp.mjs`, `mem.ps1`, `endsession.ps1` | CDP client; memory of the process tree; the two session-end messages |
| `tools/osinput.ps1` | real OS input (SendInput: keys by scan code, VK_HANGUL/VK_HANJA, the mouse) into one window of one process, the foreground checked before every burst, screenshots; for the checks below that need it |
| `tools/ime-check.mjs` | go condition 1: the Microsoft Korean IME into the tag and note fields of the web UI and the diagnostic page (results and screenshots in `results/ime/`) |
| `tools/mouse-check.mjs` | real mouse: files from Explorer, items out to Explorer and Paint, tray icon, caption buttons, snap, window place restored |
| `results/` | outputs of the two scripts |

## Build and run

```
node web/build.mjs                                   # build the web UI to embed at /
cargo build --release -p gleanash-desktop          # target/release/gleanash-desktop.exe
```

The scripts in `tools/` that drive a release-profile exe need its test mode:
build with `--features test-hooks` (debug builds always have it; a release
never does).

For the release artifact, run `packaging/build-release.ps1`. The script writes `dist/windows/gleanash.exe`. No Tauri CLI. The pages are embedded in the executable (`build.rs` assembles
`dist/` from `web/dist` and `dev/`). Embedded rather than a folder beside the
exe: one file to copy, the pages always match the program that serves them,
and nobody can swap the page that sees decrypted pictures by writing to a
folder.

### Building on a Mac

The Mac app is for the Mac App Store: sandboxed, macOS 13 or later, arm64 and x86_64. The development build:

```
export PATH="$HOME/.cargo/bin:$PATH"   # rustup's toolchain first: Homebrew's rust has no wasm32-unknown-unknown target
node web/build.mjs                     # the page and core.wasm (needs the wasm target)
cargo check --workspace --all-targets
GLEANASH_APPDATA=$(mktemp -d) cargo run -p gleanash-desktop   # a temporary profile, never your own
```

- `.cargo/config.toml` sets `MACOSX_DEPLOYMENT_TARGET=13.0` (the lowest macOS of the Mac app); only Apple builds read it.
- `packaging/build-mac.sh --relay wss://…` makes the universal app and the `.pkg` for the store. Its header names the variables
  for signing; without them the app is signed ad hoc and runs on that Mac only, without `--relay` it has no default relay (no
  sync until an address is typed into the settings). `packaging/mac-dev-sandbox.sh` puts a development build in a
  sandboxed bundle with an id of its own, to try what the sandbox allows.
- Not on the Mac: the app's own update (the store does it), the window icon and snap overlay, the folder that keeps dragged-out
  files (a drag out hands over file promises, `src/macdrag.rs`) and the player of YouTube links. The tests of these are Windows
  only. The Keychain stands for DPAPI, ImageIO for WIC, AVFoundation for the shell's thumbnails, `src/mac_drop.rs` for the drop target.
- On the Mac (`src/mac.rs`): "start at login" is `SMAppService.mainApp` (off until the person agrees; asked once after the
  first scrapbook), the tray is a menu bar icon (template image), closing the window leaves the app running with no Dock icon
  (`Accessory`; every way back to a window sets `Regular`), and the first close posts a `UNUserNotificationCenter` notice. All of
  it needs an `.app` bundle (`SMAppService` and the notification centre mean nothing, or raise, outside one); a `cargo run` build
  skips them. Test mode (stdin control) adds `test_close_window`, `test_show_window` and `test_login_prompt`; it records the
  login question and the notice as marks without showing them (`GLEANASH_TEST_REAL_LOGIN_PROMPT=1`, `GLEANASH_TEST_REAL_NOTICE=1`
  show them, the second raises the system's permission dialog); `GLEANASH_TEST_LOGIN_TIME=<epoch s>` stands for the log-in time
  of the "was this start the login item's" check.
- `node tools/sweep.mjs affected` runs on a Mac: the Rust tests as `mac:rust`, the app as `mac:app`, its sync with
  Gleanash Go as `web:desktop_e2e`, and the browser tests in Chrome; the suites that need Windows are skipped and counted.

Arguments: `--background` (tray only, as at sign-in), `--demo` (the demo
library), `--library DIR
[--password PW] [--create NAME | --join CODE]`, `--relay URL`, `--page app|dev` (the web app, the default; or the
diagnostic page), `--no-sync`, `--quit` (asks the running copy to quit). Two arguments belong to the app's own update and are never typed by a person:
`--update-watch <pid> [--background]` (run as `gleanash.exe.old`: the watcher that guards a swapped-in exe; handled first in `main`, before Tauri) and `--after-update`
(the watcher started this exe right after the swap; with `--background` when the window was hidden), docs/DESKTOP_IPC.md "The app's own update". In a test build (debug, or `--features test-hooks`) with `GLEANASH_TEST_CONTROL=1` and a separate
profile (`GLEANASH_APPDATA`) also `--cdp PORT` (WebView2 remote debugging)
and `--pos X,Y,W,H` (unfocused, fixed place).

### The web app (default)

The phone's web UI in its desktop layout: the start screen (create in a folder, open a
folder, join by a code), then the floating sidebar, toolbar and inspector over
the grid. Everything goes through the command surface; see
docs/ARCHITECTURE.md §2.1 for the data-source interface it uses.

### The diagnostic page (`--page dev`)

Start the program with `--page dev`; the page opens by itself. Left: open or create a library
(pick the folder with "폴더 고르기…", type the password), add files (dialog,
drop from Explorer, Ctrl+V), the two app switches, a list-transfer
measurement, the event log. Middle: the grid (virtualized; previews from
`gl://`). Right: the selected item — original/video viewer (double-click a
picture), open with the default app, show in folder, copy, tags and note
(element edits), and the IME check. Drag a picture out of the grid onto the
desktop or into another app. Window buttons top right; drag the window by
the title; double-click it to maximize; the pin keeps it on top.

To try it on a copy of your data without touching the real profile:

```
set GLEANASH_APPDATA=%TEMP%\gl-try
target\release\gleanash-desktop.exe
```

## Measurements (50,000 items)

The library: 50,000 items, 3,000 distinct previews, 300 originals, a 60 s 1080p video, made with the
maintainers' test-library generator and deleted afterwards. Release build, the
window 1440×900 logical, unfocused, in the bottom-right corner, driven over
CDP. Machine: Core Ultra 7 258V,
32 GB, 2880×1800 @ 200 %; another session's builds and tests ran at times
(CPU 28–43 % before the runs).

| | Tauri shell (this crate) |
|---|---|
| start → first previews on screen (spawn → all visible previews decoded; PBKDF2 included) | **1.77–2.87 s, median 2.10** (9 runs; 2.37–3.84 s before the library open was moved beside the window's creation) |
| ↳ process start → window / first paint | 0.50–1.10 s / 0.61–1.21 s, median 0.53 / 0.64 s (first run on a new WebView2 profile: 2.0 / 2.3 s) |
| memory, window open, 10 s after the first previews (private, process tree) | **576–605 MB**, 7 processes |
| memory after scrolling to the end (40,000 px/s) | **0.77–1.58 GB** (4 runs; 0.65–1.55 GB 5 s later) |
| memory in the tray | **338–349 MB, 1 process** (webview destroyed; WebView2 gone after 0.35–8 s, or ended by the shell at 10 s in 2 of 4 runs; in one of those, before the reaper looked twice, 3 processes and 445 MB stayed) |
| tray → window again (a second start) | window 0.45–0.73 s, first paint 0.59–1.07 s, first previews 0.72–1.12 s (spawn of the second start →) |
| list, one page of 1,000 | **11–13 ms** (339 KB; Rust side 3–6 ms) |
| list, all 50,000 | **0.20 s** (50 pages at once; 0.51–0.55 s one after another) |
| ↳ by transport (all at once) | raw `gl` 205, `gl_json` 205–208, `POST /ipc` 202–216 ms |
| scroll to the end, frame interval | p50 17.8–18.0, p99 18.5 ms, no long stalls (max 36–107 ms) over 52 s |
| previews during that scroll | 29,627 decrypted and served, 6,256 cancelled before decryption |
| video (e2e, 8 s 720p) | first frame 0.40–0.72 s, seek 0.19–0.20 s |
| plaintext marker in the WebView2 profile | 0 (after a full scroll; and after originals, ranges, video) |
| binary (release, stripped) | **25.4 MB** incl. the embedded web app (2.5 MB, compressed inside) |

Notes: the frame interval sat at a steady 18 ms on a 60 Hz display in every
run (no misses beyond that); the window is unfocused and partly off-screen,
which WebView2 may pace differently — not investigated. The memory after a full scroll varies by run with how much
WebView2 keeps decoded. List transfer before `list`/`answer` stopped copying
items: 18–21 ms per page, 0.39–0.43 s for all at once.

### The web UI at 50,000 items

The same library and window (1440×900 logical, unfocused, bottom-right
corner), the default page (the web app, desktop layout: 6 columns of the
masonry grid at this width, glass sidebar and toolbar, inspector closed
unless said). Release build, 3 runs; another session was running
browser tests on the machine at the same time.

| | web UI (this page) | diagnostic page (above) |
|---|---|---|
| start → first previews on screen (spawn → every card on screen drawn with its picture) | **2.23–2.38 s** (3 runs) | 1.77–2.87 s, median 2.10 |
| memory, window open, 10 s after the first previews | **707–808 MB**, 7 processes | 576–605 MB |
| the whole list into the page (50 pages of 1,000 at once) | **212–274 ms** | 205 ms |
| a person's fast wheel, 4,000 px/s for 10 s, blur **on** | **p50 18.0, p99 18.6 ms**, max 19–36, 0–1 frames over 33 ms | – |
| the same, blur **off** (`html.no-blur`) | p50 18.0, p99 18.5–18.6 ms, max 19, 0 over 33 ms | – |
| stress: scroll to the end at 40,000 px/s, blur on | p50 18.0, **p95 54–88, p99 72–107 ms**, 313–452 of ~1,400–1,850 frames over 33 ms | p50 17.8–18.0, p99 18.5 ms |
| the same, blur off | p95 71, p99 90–106 ms | – |
| the same, blur on + the inspector open | p95 71–90, p99 90–130 ms | – |
| memory after those scrolls | 1.08–1.54 GB | 0.77–1.58 GB |
| one item edited → shown in the grid (the `library` event applied in place) | **34–58 ms** (one outlier of 1.9 s right after the stress scrolls) | – |
| → the pages asked again and drawn (membership and order) | 0.40–0.51 s | – |
| plaintext marker in the WebView2 profile afterwards | 0 (296 files) | 0 |

Reading: the glass surfaces cost nothing measurable (blur on and off are the
same at both speeds), so §6's fallback is not used; `html.no-blur` stays as
the switch. At a person's scrolling speed frames hold at the display's 18 ms.
At ten times that speed the web UI drops frames where the diagnostic page's
fixed-size grid did not: the masonry grid makes and drops about a screenful
of cards per frame there (with or without pictures, with or without blur —
measured by switching each off over CDP), which is the next thing to make
cheaper (re-using card nodes instead of making new ones).

**The card pool, and no preview requests while the
scroll is very fast.** Same library and window, release build, laptop shared
with another agent's browser tests. First the card pool alone
(`--pool`: re-used nodes, pool on/off alternated three times each after a
warm-up scroll): the stress frames did not change (p99 83–100 ms with and
without), and the grid's own work per frame (`renderVisible`, timed in the
page) was only 0.8–1.0 ms p50, 1.9–2.5 ms p99 either way. Hiding the pictures
or CSS containment (`--css`) changed nothing either. Turning off the preview
*requests* (`--fetch`) did: p99 16.9 ms, 0 long frames. So the cost at
40,000 px/s was the `gl://` requests and their cancellations (a screenful
per frame), not the DOM. The grid now asks for no previews while the scroll
runs faster than 6,000 px/s (a person's fast wheel is ~4,000 px/s) and asks
for those on screen 120 ms after it slows down; the pool stays (fewer nodes
made; 66 card nodes at this size).

| 40,000 px/s, blur on, 6 columns | before (above) | pool only | pool + no requests while fast |
|---|---|---|---|
| frame p50 / p95 / p99 | 18.0 / 54–88 / 72–107 ms | 16.7 / 50–83 / 83–100 ms | **16.7 / 16.8 / 16.9 ms** |
| frames over 33 ms | 313–452 of ~1,400–1,850 | 203–443 of ~1,300–2,000 | **0** in 5 of 7 runs (1, 13, 40 in the others, while another agent's browser tests ran) of ~2,600 |
| previews on screen after the scroll stops | – | – | 164 ms |
| a person's wheel, 4,000 px/s | p99 18.6 ms | – | p99 16.9 ms, 0 over 33 ms; pictures there during it (59 of 59 cards 300 ms after a 2,000 px jump) |
| memory after the scrolls | 1.08–1.54 GB | 2.1 GB | 0.91 GB |
| `renderVisible` per frame | – | p50 0.8–1.0, p99 1.9–2.5 ms | p50 0.3–0.4, p99 0.8–1.2 ms |

**The sidebar tween.** The sidebar
and the inspector are cards flush to the window edges that slide in and out over
240 ms (`transform` only). The grid's pane used to follow on the same curve, so
`layoutGrid` ran once per frame from the pane's ResizeObserver; that made every
picture jump to another column on most frames (the masonry assigns by column
heights, and the column count itself changes as the width does), which showed as
flicker. Now the pane takes its new padding at once, `layoutGrid` runs once per
toggle, and the cards on screen glide from their old places to the new ones with
a `left/top/width/height` transition (`glideGrid`, `.grid.glide .card.mv`). The
numbers below are from the per-frame version (50,000 items; the work per toggle is
now one such pass). Measured in headless Edge (`--disable-gpu`:
software compositing, the pessimistic case), 50,000 items as placeholder cards,
three toggles: frame p50 16.7, p99 16.8 ms, no frame over 33 ms in any of them;
`layoutGrid` alone p50 0.7, p95 1.1 ms (its position objects and its two edge
arrays are reused now; a fresh object per item was ~0.9 ms p50 but 2.7–3.1 ms
p95 and garbage every frame). The real check — the card's blur travelling with
it over real previews on WebView2 — is done by eye on renderpc
(`web/tests/desk_shots.mjs` pauses the transition at 60 ms for a picture).

The phone uses the same grid (window scroll): `web/tests/scale_bench.mjs`
in the sweep.

## Upgrading an existing installation

The app updates itself (docs/DESKTOP_UPDATE.md §4). It checks the update
address at start (after 1 to 3 minutes, at random) and then every 6 hours
while it runs, including from the tray. A new release is downloaded in the
background next to the running exe (`gleanash.exe.new`), and the update bar
shows "A new version is available" with [Update]. Nothing changes until
[Update] is pressed. Then the app closes the library cleanly, swaps the exe
(`gleanash.exe` → `gleanash.exe.old`, `gleanash.exe.new` → `gleanash.exe`),
starts the new one and opens the same library again. The window is closed for
about 1 to 3 seconds. A watcher (`gleanash.exe.old --update-watch`) waits for
the new exe to report "well" within 90 seconds. If it does not, or the new
exe ends first, the watcher restores the previous exe and starts it; the
release is then not downloaded again automatically, and the previous version
shows that the update was rolled back.

The check sends one GET request. It sends no device, library or install id;
the update host sees only the IP address and the time.

Quit the running app from the tray before replacing the exe by hand (only
needed for the first install of this version, or when auto-update is not
used). Gleanash reads the existing profile at `%APPDATA%\Gleanash`,
including the last library, device identity and remembered key. It keeps
the existing Tauri preferences in `desktop-beta.json`. At startup it
consolidates Windows startup registrations under the `Gleanash` Run value
and points it to the current executable. Use Settings or the tray to
change this preference.

### Testing the update on a development machine

- `desktop-tauri/tools/update-swap.mjs` runs the whole swap with real
  processes in a temporary folder with copies of the exe and its own profile
  (`GLEANASH_APPDATA`): a normal swap, a new exe that dies at once, one that
  never reports "well", a rename that fails, and a running import. Options:
  `GL_EXE` (the exe to copy), `--only=well,dies,timeout,locked,job`. Sweep
  suite: `desk:update_swap`. The `window` and `notice` scenarios (`--only=window,notice`)
  open real windows: the band in the old window, the new window with the
  "updated" notes, and the tray notice; sweep full runs them as `gui:update_window`.
- `web/tests/desk_update.mjs` tests the update band and the settings group
  in the browser with the update commands mocked; `--shots` writes screenshots
  of the states. Sweep fast runs it as `web:desk_update`.
- `GLEANASH_TEST_SEQ=<n>` (with `GLEANASH_TEST_CONTROL=1` and
  `GLEANASH_APPDATA`) stands in for the build's release number and turns the
  swap on without keys or an address; nothing is fetched.
- `GLEANASH_UPDATE_WATCH_SECS=<s>` (1 to 3600) shortens the watcher's
  90-second wait, so a failed start can be seen quickly.
- `GLEANASH_TEST_NO_HEALTHY=1` stops the new program from reporting "well",
  to see the wait run out.
- `gleanash.exe --check-update <manifest address>` checks a published release
  without opening a window (exit codes are in docs/DESKTOP_IPC.md).

## 한글 입력 확인 (통과 조건 1)

소유자의 허락으로 자동화해서 확인했다: 진짜 Microsoft 한국어 입력기(TSF)에
합성한 키(`tools/osinput.ps1`: 스캔 코드, VK_HANGUL, VK_HANJA)를 웹 UI(정보 패널)와 진단
페이지(`--page dev`)의 태그·메모 칸에 보내고 저장된 값을 명령 표면으로 읽었다.
결과: 두 페이지 8/8. WebView2가 조합 중인 글자에 표시를 그리지 않아 웹 UI가 직접
밑줄을 긋는다(`web/js/7-desktop.js` `imeMark`).

다시 하려면(이 컴퓨터의 키보드·마우스를 씀, 창이 앞으로 나옴):

```
node desktop-tauri/tools/ime-check.mjs --target app      (웹 UI)
node desktop-tauri/tools/ime-check.mjs --target dev      (진단 페이지)
```

`--exe`로 실행 파일을 바꿀 수 있습니다. 기본값은 `dist/windows/gleanash.exe`입니다. 결과와 스크린샷은 `results/ime/`에 있습니다.

## 진짜 마우스 확인

`node desktop-tauri/tools/mouse-check.mjs` (결과 `results/mouse/`; 화면 전체 스크린샷은
git에 넣지 않음).
