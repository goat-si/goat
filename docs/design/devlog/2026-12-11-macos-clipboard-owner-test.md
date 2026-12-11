# macOS clipboard owner test after #5262

## Problem

Full CI run 48770598736 (`macOS lint & tests`) on `goat2` `b1f35bd14d` failed in
`cua::engine::tests::tab_copy_and_app_paste_share_cell_clipboard_provenance`
(`crates/goat2-host-cua/src/cua/engine/tests/clipboard_owner_tests.rs`): the cell did not own the
clipboard after a simulated `screen.tab()` copy. #5262 set `MAX_COPY_CHANGE_DELTA` to 1 on macOS,
and the test simulated the tab copy as a +2 counter move ("HTML + text/plain in Chromium"). #5262 was
verified on Linux only, where the bound is 4.

## Root cause

The test's +2 does not match the tab copy path on macOS, which moves the counter once; nothing measured
here moved it twice for one copy, so the bound of 1 stays. The measurement covers Chromium tab copies
and `pbcopy` only; a desktop app or Finder copy that writes the pasteboard more than once would be
refused ownership (fail closed). Measured on mac-studio with Chrome 157
and a scratch profile, sending CDP `Input.dispatchKeyEvent` with `commands: ["copy"]` (what
`tab.press("cmd+c")` sends to GOAT's Electron tab) and reading `NSPasteboard.changeCount` before and
after each copy:

| copy | trials | changeCount move | pasteboard types |
|---|---|---|---|
| rich HTML selection | 3 | +1 each | public.html, Apple HTML, plain text (2), Chromium source-rfh-token, source-url |
| textarea copy | 3 | +1 each | plain text (2), Chromium source types |
| textarea cut | 1 | +1 | same |
| page `execCommand('copy')` | 1 | +1 | same as rich |

Chromium declares the pasteboard once and then adds every representation, so one copy is one move.
`pbcopy` also moved it by exactly 1.

## Change

- The test's tab copy moves the fake counter by +1, and a new step pins the platform rule on the tab
  path: a +2 tab copy is owned only where `MAX_COPY_CHANGE_DELTA >= 2` (Windows, Linux).
- `ClipboardPlatform::MacOs` doc cites the measurement. No product behavior changes.

## Proof

RED on `b1f35bd14d` (mac-studio): `cargo test --locked -p goat2-host-cua --lib
tab_copy_and_app_paste_share_cell_clipboard_provenance` panicked at `clipboard_owner_tests.rs:322`.
GREEN after the change: see the PR for the full suite, clippy, fmt, ratchets and discipline runs.

NOT RUN: the same measurement inside GOAT's own Electron browser (`screen.openTab` returned
`unknown_outcome` from this remotely launched thread); Electron ships the same Chromium macOS
clipboard writer. Windows and Linux counters (unchanged here).
