# Cloud sessions as threads, and the cloud model picker

## Goal

A cloud session stands among the threads and opens in the main pane with the thread's own layout. The model control of a cloud start opens its own picker.

Work class C3. Branch `feat/cloud-thread-ux-and-model-picker`, base `5fdcd8358238318adedbfcb2dc0a842d2cde4b8c`. Follows [the web surface](./2026-12-24-cloud-pr4-web-desktop-ux.md) and
[model and effort](./2026-12-28-cloud-model-effort.md). The mobile screens follow in a change of their own.

## Why the model control did not open

Reproduced in Chromium on the demo host before any change. The owner's recording was not at hand, so which of these it shows is not confirmed.

- `CloudPhrase` had no popup. A press only toggled the account panel, which another component owned.
- After Escape, the tooltip of the account control stayed above it, over the model control, and took the next press.
- The composer's second row went away when it had nothing local to show, and the account control with it.
- A list without entries was a disabled control with a chevron.

## Decisions

1. **The cloud model control is the thread's `ModelChip`**, fed with cloud accounts, models and efforts. Its first row is the provider's default.
2. **A session is a card in the sidebar's projection only.** The native row draws it, and the list's own ranking, search, keyboard order and Projects view place it. No host command takes its key. `rowPlace.ts` is the one place that says what a row opens.
3. **What a person does with a row stays on the device**: read, pinned, done, snoozed, renamed, archived. A session that works or needs the person shows again after it was archived, and search finds an archived one.
4. **The pane is the thread's canvas, timeline, details card and composer.** `cloudLines.ts` writes a conversation as log lines, so nothing of the timeline is copied. There is no attach button, permission mode, live voice, terminal or Git control, because none applies. Dictation stays, because it only writes text into the draft.
5. **Opening wakes nothing.** The view reads this machine's record. Only a press on Wake, "Wake and send" or "Raise limit and resume" can start a machine.
6. **The host keeps the conversation**: `cloud/timelines/<id>.json`, mode 0600, redacted, at most 300 entries and 256 KiB. Only the answer about one session carries it, so the list stays small.
7. **A Codex turn is written down as it goes.** Before, its answer was in memory until a window asked, and a restart lost it.
8. **A lost message is `unknown`, and `not_reported` is quiet.** Codex and Antigravity called both `not_reported`. A session in that state still takes a message, which counts as one that may wake the machine. It offers no Stop, as the parity audit asked.
9. **A pull request of a session has no state.** The provider only says that there is one, so the row links it and claims nothing.
10. **A sentence of GOAT is not shown as the agent's.** The host marks its own notes (`messageIsNote`), and the pane draws them as a quiet notice. A host without the field shows them as before.
11. **New chat offers only what a cloud start takes.** Attach, live voice, the file and skill menus, folders, the environment mode, the terminal and the details card step aside. `/model` stays, because it opens this same picker.
12. **A cloud account has an id of its own in the picker**, so its favorites do not mix with those of a local program on the same account. A default effort is silent beside the model.
13. **A lost message always leaves a way on.** A provider with a page offers the page. Antigravity has none and cannot be asked again, so it offers a new session.

## Replaced and deleted

`CloudPhrase`, `CloudSessionsSection`, `CloudSessionDialog`, `CloudDialogs` and `cloudDialogs.ts`. The handoff dialog has its own small store, `cloudHandoffState.ts`.

## Open for the mobile change

- The core exports `cloud_threads_json` with the row rules. The badge key of `not_reported` stays `unrecognized` there, because the shipped apps map that key.
- The core still offers Stop for a session in an unknown state. The web does not for `not_reported`.

## Verification

### Reviews

- **Correctness (Opus 5.6, two rounds):** free of P0 and P1. Round one found one of each in the host:
  - A running Codex session could not be stopped from GOAT, because the task that follows its turn held the session's lock. That task now gets a writer without the lock. `a_session_that_works_can_be_stopped_through_the_host` covers it, and fails with "Another step of this session is still running" when the lock is put back.
  - A Codex session with a lost message had no step left after a host restart. It now reads as `not_reported` and keeps its warning.
- **Parity with a native thread (Neon xhigh, three rounds):** PASS. It judged screenshots of all five providers in light and dark, on the demo host. The fix for its last P2 (`canCheck`) came after that verdict.

### Runs on the final tree (Linux)

- `cargo test`: `goat2-host-cloud` 290 passed, `goat2-contracts` (library, `generated`, `cloud_agent` and `golden_fixtures`) 314, `goat2-client-core` 1090, `goat2-client-ffi` 666. `cargo fmt --check` and Clippy with `-D warnings` on the four crates are clean.
- `pnpm -r typecheck` passed. `@goat2/client` 5061 tests passed.
- Web unit tests of the touched folders: 3611 passed, 1 skipped, 1 failed. The failure is `timeline/ProofTimelineCard.test.tsx`. It also fails alone, and shares nothing with this change but the translation files. It was not run on the base commit.
- Browser specs `cloud-threads`, `cloud-model-picker` and `cloud-agents`: 41 tests. In the last full run 40 passed. `lifecycle light` failed, because the test pressed the button of the details card before the card was there. The test now waits, and passed 16 of 16 repeats in light and dark.
- `check-ratchets`, `check-discipline` and `check:parity`: no findings. `crates/goat2-host-core` is unchanged.

### NOT RUN

- NOT RUN: a session with a real provider. The browser runs use the demo host, and the driver tests use fake programs and servers.
- NOT RUN: Rust tests on macOS and Windows, among them `cli_windows_tests.rs`, which this change edits.
- NOT RUN: the packaged desktop app, `cargo test --workspace` and the full web and desktop suites.

