# Gleanash for iPhone and iPad

The native app for iOS 17 and later, on Tauri 2: the `gleanash` library (session, sync, the command dispatcher) behind a
WKWebView that runs the web UI's phone layout, and a share extension in Swift. The page talks to the dispatcher as in the
desktop app (docs/DESKTOP_IPC.md). Xcode builds the app and asks cargo for the Rust part; there is no Tauri CLI and no generated
project.

| Path | What |
|---|---|
| `src/lib.rs` | `Shell`: the dispatcher on a device with one scrapbook: which commands and settings the page may use, going to the background and coming back. Builds and is tested on any computer |
| `src/stage.rs` | files on their way from the page or the photo picker into the scrapbook |
| `src/inbox.rs` | what the share extension left for the app (the formats are in its head comment), and the names it gives the extension |
| `src/app.rs` | iOS only: the Tauri commands and events, the window, the app's life cycle, the share sheet, the photo picker, the way in for tests |
| `ios/Gleanash.xcodeproj` | written by hand: a file put into one of the folders below joins its target. Settings: `ios/Gleanash.xcconfig` |
| `ios/App/` | the app's Swift: `Glue.swift` (background time, the webview, sheets), `Picker.swift` (the photo picker), `Bridge.h` (the C functions Rust and Swift call on each other) |
| `ios/Share/` | the share extension |
| `ios/Common/` | both: taking a file from another app as it is |
| `ios/UITests/`, `tools/e2e-ios.mjs` | the tests that need a finger |
| `ios/build-rust.sh` | Xcode's build phase that runs cargo |
| `../web/js/1f-appsource.js`, `../web/js/5k-app.js` | the page's side: the phone app's data source, and the screens only it has |
| `../packaging/build-ios.sh` | the build from the command line |

## How it works

**What the device keeps.** The person chooses when the device joins a scrapbook, and can change it in the device list: *every
original* (the role `archive`) or *those it opened* (`cache`: the records, the previews it has shown, and the originals that were
opened or added here). A scrapbook made on the phone starts as an archive: somebody has to keep the originals. A cache lets go of an
original only when another device has said that it holds it (docs/ARCHITECTURE.md §8.4), and shows what is only on it.

**Where it is.** In the app's own folder, left out of the phone's backup: a scrapbook that came back from a backup would be a copy of
a device. The key is in the Keychain, for this device only.

**In the background.** iOS stops an app a moment after it left the screen. The app asks for time, goes on syncing for up to 20 seconds
while there is something to pass on, and then puts the scrapbook down so that it may be ended without a word. Nothing is
fetched while the app is closed.

**Sharing to it.** The extension copies what is shared into a folder that it and the app have in common (an App Group), with
the folder, tags and note the person picked, and ends. It never opens the scrapbook and has no key. The app adds what is there when
it comes to the front, and at once when it is running. The list of folders and tags the extension shows is written by the app, without
those of locked folders.

**On the screen.** A swipe from the left edge opens the sidebar: the app has no "back" as a browser has. An iPhone on its side keeps the
same room free at both ends; the app leaves only the camera's end free (`Ends` in `ios/App/Glue.swift`). On an iPad it runs in every
window iPadOS makes, beside another app, over it, or floating, down to the phone's width. The strip along the edge of such a window
is the system's (it resizes the window or moves the divider), so there the swipe starts a little further in, or ≡ opens the sidebar.
Closing the window ends the app; what was added stays, and what still waited is added the next time. iOS may also take away only the
window of an app in the background: the app makes a new one when it is wanted again (`SceneRequested` in `src/app.rs`).

**Photos and videos come as they are.** Photos offers other apps a JPEG it makes from a HEIC, and a small H.264 copy of a HEVC video.
The extension and the app's own "choose photos and videos" take the photo and the video themselves (`ios/Common/Given.swift`).

## Build

A Mac with Xcode (with its iOS platform), rustup and node; the versions are in AGENTS.md. rustup's cargo has to come first in the
`PATH`: Homebrew's has no iOS targets.

For the simulator, with a relay on this Mac (`node relay/test/dev.mjs 8811`):

```
packaging/build-ios.sh --simulator --debug --relay ws://127.0.0.1:8811
```

For a device, in Terminal (over ssh codesign does not get at the key):

```
packaging/build-ios.sh --team TEAMID --relay wss://HOST --install UDID --launch
```

- `TEAMID` is a team of an Apple account that is signed in under Xcode's Settings > Accounts; the free Personal Team does.
- `UDID` is from `xcrun devicectl list devices`. The device is paired with the Mac and has Developer Mode on.
- The app's id is `app.gleanash.dev.TEAMID` unless `--id` gives another. An App ID belongs to the team that registers it first, for
  good, so never build with the store's `app.gleanash` for a team that does not publish the app.

With a free team there is more:

1. **The App Group** cannot be registered from the command line. Once per id: open `ios/Gleanash.xcodeproj`, give the
   id and the team in `ios/Local.xcconfig` (`GLEANASH_APP_ID = …`, `DEVELOPMENT_TEAM = …`; git ignores it), and under
   *Signing & Capabilities* of both targets press the round arrow below *App Groups* until the group is not red. Without it the build
   stops at the signing; `--no-app-group` makes an app that works, but that nothing can be shared to.
2. **Trust**: the first start is refused until the developer is trusted on the device, in Settings > General > VPN & Device Management.
3. The app stops after 7 days. Installing it again keeps its data.

Building from Xcode itself also needs `node web/build.mjs` first (the page is embedded), and has no relay unless
`GLEANASH_RELAY` and `GLEANASH_WEB_ORIGIN` are in `Local.xcconfig`.

## Tests

- `cargo test -p gleanash-mobile`: the shell, the stage and the inbox, on any computer. An import cut short at every step is
  finished by the next one, and adds nothing twice.
- `node mobile-tauri/tools/e2e-ios.mjs`: XCUITest in a simulator it makes and deletes (6 to 8 minutes): sharing from Photos, Safari and the app
  itself, the photo picker, a link that opens in the browser, the swipe from the edge, the phone on its side, and a window
  that iOS took away while the app lived on. No input of the Mac is used.
- `node web/tests/phone_turn.mjs`: every screen of the page on a phone upright and on both sides, with its display zoomed, on one that folds, and in an iPad's small window, in Edge.
- `node tools/sweep.mjs affected` runs both on a Mac.

A debug build, and one with the feature `test-hooks`, listens on 127.0.0.1 at the port in `GLEANASH_TEST_PORT` (one JSON line in, one out:
`{"js": …}` runs in the page, `{"call": {…}}` is an envelope of the dispatcher, `{"window": "away"}` and `"back"` do what iOS does when it
takes the window away). A release has neither the code nor the name.

## Limits

- Of a Live Photo only the photo is taken.
- "Add files…" is the webview's own menu. Its files come as they are; its "Photo Library" gives JPEGs and small videos.
- The files of an imported folder are dated by the import, not by their own dates (Gleanash Go takes those).
- Previews are not let go of: a cache keeps every one it has shown.
- Originals are fetched while the app is open. For the first time as an archive, leave it open on Wi-Fi.
- A device that was an archive keeps the originals it had when it becomes a cache.