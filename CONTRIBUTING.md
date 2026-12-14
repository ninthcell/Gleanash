# Contributing to Gleanash

Thank you for looking. Gleanash keeps people's pictures, encrypted, on their own devices, and a bug can lose or expose them. So this page is mostly about what a change must not break and how to check it.

## Before you start

- For anything bigger than a small fix, open an issue first and say what you want to change and why. Some parts are settled by design (no server that can read data, no password recovery, merge instead of refusing an edit), and it is better to find that out before you write the code.
- Security problems go through `SECURITY.md`, not a public issue.
- `AGENTS.md` is the short orientation: what each folder is, the invariants, how to build and test. It is written for coding agents but meant for people too. Many design documents in `docs/` are in Korean; code comments and the other documents are in English.

## What a change must keep

The invariants in `AGENTS.md` ("Invariants: never break these"), in short:

1. A dot names one content forever (device ids rotate when a store may have been copied or rolled back).
2. Nothing leaves a device before it is durable.
3. Merge, never refuse; no automatic re-seal except the one self-limiting case.
4. Every user commit is logged in the own-edit log, in the same transaction.
5. A replica accepts a version only through the membership epoch guard.
6. An original is evicted only when another device holds an intact copy under the record's file key.
7. Equal vectors mean equal checksums.
8. Desktop and web formats are byte-identical.

Each one points to where it is argued or proved (`docs/ARCHITECTURE.md`, the Lean models in `verify/`). If your change touches one, say so in the pull request.

- Do not change the Lean models in `verify/SyncModel/` unless the change is about the proof. Refinement tests in `core/`, `store/` and `sync/` tie the code to them: if one fails, fix the code, do not weaken the test.
- Wire and file formats are shared between the Rust code and the web app and pinned by test vectors (`net/tests/`, `ident/tests/`, `pqc/tests/`, `web/tests/parity.mjs`). A format change needs both sides and new vectors.
- New UI strings go into `i18n/strings.json` in all four languages (ko, en, ja, zh). On screen the user's collection is a *scrapbook*, never a *library*.
- The apps ship only dependencies under the licenses `tools/licenses.mjs` allows (MIT, Apache-2.0, BSD and the like; no copyleft licenses, so that the project can keep its licensing options open): `node tools/licenses.mjs --check` fails otherwise. After changing dependencies, run `node tools/licenses.mjs` to update `web/third-party-licenses.json`.

## Build and test

You need Rust and Node (the versions in `AGENTS.md`, "Build and test") and, for the proofs, Lean through elan (`verify/lean-toolchain`).

- `node web/build.mjs` once in a fresh checkout (the desktop build embeds `web/dist`).
- `cargo test --workspace` (the desktop's live sync tests need `npm install` in `relay/` once).
- The web and Node tests: `web/README.md`. The relay's: `relay/README.md`. The proofs: `verify/README.md`.
- `tools/sweep` (all suites, run through `tools/rx`) is set up for the maintainers' build machine; you do not need it. The maintainers run it on your pull request before it is merged.

## Pull requests

- Small, focused commits with messages that say why.
- Commit messages and pull requests (title and description) are in English.
- Say in the pull request what you ran and what passed.
- Before your first pull request can be merged, accept the [Contributor License Agreement](CLA.md): the CLA Assistant bot asks you in the pull request, and you accept once with your GitHub account. You keep the copyright of your work. The agreement lets Ninthcell Studio also ship it in the official builds, for example through app stores, whose terms do not fit the GPL; your contribution stays available as free software in this repository.
