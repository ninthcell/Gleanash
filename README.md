# Gleanash

**Website: [gleanash.ninthcellstudio.com](https://gleanash.ninthcellstudio.com/)**

[![Gleanash: your personal reference scrapbook across PC, phone and tablet](docs/images/gleanash.webp)](https://gleanash.ninthcellstudio.com/)

Your personal reference scrapbook across PC, phone and tablet: **end-to-end encrypted** and synced peer to peer. Your pictures, videos and links live on your own devices, encrypted with your scrapbook password, and sync directly between them. There is no cloud storage: a small relay only helps your devices find each other and passes along data it cannot read.

Gleanash is free software under the [GNU General Public License v3.0](LICENSE): the desktop app, the web app, the relay and the Lean/ProVerif models of the sync protocol are all in this repository. You do not have to trust a server you cannot see, and you can check, build and host every part yourself.

## Use cases

<table>
<tr>
<td width="50%" valign="top">

**Collect on your phone, draw on your tablet**

<img src="docs/images/collect-on-phone.webp" alt="A picture shared from a phone appears on the PC and on the tablet" width="100%">

On the phone, share an image to Gleanash Go (Android) or paste it, straight into a folder. Your PC receives it and keeps the full original; Gleanash Go floating beside your drawing app on the tablet shows it right away.

</td>
<td width="50%" valign="top">

**Send sketches back and forth with no cloud**

<img src="docs/images/sketch-without-cloud.webp" alt="Sketching on a tablet with the references open beside it" width="100%">

Sketch on the tablet with references open on your phone, save a work-in-progress into Gleanash Go and check it on the small screen right away. It is stored in your PC's scrapbook, not on a web drive, and everything crossing the internet is end-to-end encrypted.

</td>
</tr>
<tr>
<td colspan="2" valign="top">

**On a work laptop, a Mac, or even inside VR**

<img src="docs/images/any-browser.webp" alt="Gleanash Go in a VR headset's browser" width="100%">

Open Gleanash Go in any up-to-date browser, with nothing to install: a VR headset beside your 3D or painting space, a Mac, a Chromebook, a school or studio machine. On a shared computer, tick "Public computer · don't remember this device" when you connect, and closing the tab leaves no scrapbook behind.

</td>
</tr>
</table>

> **There is no password recovery.** If you forget the scrapbook password, nobody can open the scrapbook. Write it down somewhere safe.

## Apps

| App | For |
|---|---|
| **Gleanash** (`gleanash.exe`) | Windows (Tauri + WebView2); macOS, Android and iOS apps are planned. Always keeps the whole scrapbook, every original, in a folder on this computer. This is where you create a scrapbook. |
| **Gleanash Go** (web app) | Phone, tablet, Mac, any browser. Install it from the browser (**Add to Home screen** / **Install app**). Connects to an existing scrapbook. Keeps the scrapbook records, the previews and the pictures you have opened on the device; it gets other originals from a Gleanash device when you open them. It cannot create a scrapbook. |

Each app has a fixed role, and you are never asked to choose one. Gleanash is always an *Archive* ("keeps every original"). Gleanash Go is always *On demand* ("fetch when needed").

Every device holds its own copy of the scrapbook and works on its own, also offline.

## Start

- **Create a scrapbook**: in Gleanash choose an empty folder, a scrapbook name and a password (8+ characters). Gleanash Go cannot create one; its first screen tells you to create the scrapbook in Gleanash on a computer. You can try the **demo scrapbook** first, in Gleanash and in Gleanash Go (open the web app with `/?demo`). A demo never connects to another device: in Gleanash it is a temporary folder deleted on close, in Gleanash Go it lives in the tab's memory and is gone when the tab closes.
- **Add a device**: on a device that has the scrapbook, choose **Add device**. It shows a 12-character code (e.g. `K7QM-2XPA-9RTD`, valid 10 minutes, once) and a QR code / link. On the new device choose **Join from another device**, enter the code, then the scrapbook password. You need both: the code (you are near the device) and the password. When Gleanash joins, it copies the whole scrapbook to that computer; it shows the free space and an "originals downloading" band.
- **Open a scrapbook folder** (desktop): open an existing scrapbook folder, e.g. one you copied from a backup.

## How syncing works

- Two devices sync **while both are running and online at the same time**. The desktop app therefore stays in the tray and starts with Windows (both can be turned off). The web app syncs while it is open.
- A picture added on a phone is **"only on this device"** until a Gleanash device (an Archive, which keeps every original) has received it; the app marks such pictures and keeps them until then. If you add a picture on your phone and close the app before another device was online, the picture is only on the phone.
- Edits made on several devices at the same time are merged field by field (a new name on one device and a rating on another both stay).
- Devices find each other through the relay over the internet; without internet they do not sync, even on the same Wi-Fi.

## Desktop app (Windows)

- `Ctrl+C` / `Ctrl+V` copy and paste pictures, files and links
- Drag files onto the window to add them; drag pictures onto a folder to file them
- `Space` large view, `←/→` next, `Delete` trash, `Ctrl+A` select all, `Esc` close
- Right-click a folder → set a **folder password** (pictures stay locked even with the scrapbook password)

## Web app (Gleanash Go)

- On Android, **Share → Gleanash Go** from any app saves the picture or link.
- Paste (`Ctrl/⌘+V` or the paste button), or drag and drop files to add them.
- Safari may delete a website's data after 7 days without a visit. Installing the web app to the Home screen lowers this risk but does not remove it: let a Gleanash computer receive what you add soon.

## Language

Korean, English, Japanese, Simplified Chinese. Change it from the ☰ menu.

## Backup

Copy the desktop app's **scrapbook folder** (ideally with the app closed). A backup can only be opened with the scrapbook password. Opening a copy continues it as a new device, so the copy and the original never get in each other's way.

## Hosting and building

The relay and the web app are deployed by whoever hosts them (for yourself: a free Cloudflare account is enough). Both apps are built with the relay's address, and the desktop app with the web app's address (for its pairing QR code):

```
.\packaging\build-release.ps1 -Relay wss://<relay host> -WebOrigin https://<web app host>
```

builds `dist/windows/gleanash.exe` and `web/dist` (without arguments: a local, offline build). The relay is a Cloudflare Worker in `relay/`: deploying it and its settings are in `relay/README.md`. The web app is static files built by `node web/build.mjs` into `web/dist` (the official one is served from Cloudflare Pages): see `web/README.md`.

If you build and run your own copy, host your own relay and web app too: the official relay accepts browsers only from the official web app's address (`relay/wrangler.toml`), and the desktop app's updates are checked against the public keys in `packaging/update-keys.json` (to run your own update channel, see `docs/DESKTOP_UPDATE.md`).

## Repository

| Path | What |
|---|---|
| `core/`, `store/`, `sync/`, `net/`, `pqc/`, `ident/`, `fileseal/`, `update/` | the Rust libraries: causal store and merge, the desktop's on-disk store, the sync state machine, transport and pairing, post-quantum primitives (ML-KEM-1024, ML-DSA-87, HPKE), device identities, the sealed file format, signed updates |
| `src/`, `desktop-tauri/` | the desktop backend and the Tauri desktop app |
| `wasm/`, `web/` | the same core compiled to WebAssembly, and Gleanash Go (the web app) |
| `relay/` | the relay (a Cloudflare Worker) |
| `verify/` | Lean 4 and ProVerif models and proofs of the sync layers and the handshake |
| `i18n/strings.json` | every UI string (ko, en, ja, zh) |
| `docs/` | how it works, the formats and the proofs, in plain words (some in Korean; list below) |

`AGENTS.md` is the short orientation (map, invariants, build and test) written for coding agents; it is just as useful for people.

## Documents

| | |
|---|---|
| `docs/ARCHITECTURE.md` | how it works: encryption, the causal store, merge rules, local stores, sync, threads, durability, measurements, limits |
| `docs/PROTOCOL.md` | relay, handshake, sessions, pairing and sync messages on the wire |
| `docs/FILE_FORMAT.md`, `docs/PQC_DESIGN.md` | the sealed file format, and the post-quantum design of format v4 (Korean) |
| `docs/PQC_IMPLEMENTATION.md`, `docs/PQC_SOURCES.md` | where each part of format v4 lives in the code, and the standards and exact revisions it follows (the latter in Korean) |
| `docs/PROVEN_PROPERTIES.md`, `verify/README.md` | what the Lean and ProVerif models prove, and what they do not (Korean) |
| `docs/VERIFY_FINDINGS.md` | the code and design fixes the formal models turned up (Korean) |
| `docs/DESKTOP_IPC.md` | the desktop app's command surface between the page and the Rust backend |
| `docs/DESKTOP_UPDATE.md` | the signed desktop updates (Korean) |
| `relay/README.md`, `web/README.md`, `desktop-tauri/README.md` | the relay, the web app and the desktop app: build, tests, settings |

## Tests

`cargo test --workspace` (the desktop's live sync tests need `npm install` in `relay/` once), the browser and Node tests in `web/README.md`, the relay's in `relay/README.md`. `node web/tests/desktop_e2e.mjs` runs the real desktop program against the real built web app in headless Edge through a local relay (pairing both ways, pictures, edits, folder password, address items, password change, restart).

## Contributing

Issues and pull requests are welcome. Read `CONTRIBUTING.md` first: it lists the invariants a change must keep (the encrypted formats, the merge rules, the proofs) and the checks to run. Contributors accept a short [Contributor License Agreement](CLA.md) once, on their first pull request.

## Security

Please do not report a vulnerability in a public issue. How to report it privately: `SECURITY.md`.

## License

Copyright 2026 Ninthcell Studio.

This program is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, version 3; see [LICENSE](LICENSE). It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.

The relay (`relay/`) and the Lean/ProVerif models (`verify/`) are also published on their own under the Apache License 2.0, as [Gleanash-relay](https://github.com/ninthcell/Gleanash-relay) and [Gleanash-sync-model](https://github.com/ninthcell/Gleanash-sync-model).

The third-party code the apps ship is listed with their licenses in `web/third-party-licenses.json` (shown in the apps under Settings → Open-source licenses); the demo pictures in `web/demo/` are CC0 (`web/demo/CREDITS.md`).

The license covers the code, not the name: "Gleanash" and its logo identify the official apps. If you publish a modified build, give it another name and icon.
