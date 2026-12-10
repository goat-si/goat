# 2026-12-11 Direct CDP backend on Windows 11 (DirectCDP-2)

Base `origin/goat2` `bba00f340e`. Branch `goat2_directcdp2-win11`. Scope: `crates/goat2-host-screen/src/direct_cdp/`.
Machine: a Windows 11 16-core lane machine, system Chrome, TCP dynamic port range 1024-15000, dark app theme.

## Found on the base

- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings` failed: `unused_mut` at `direct_cdp/process.rs:140`
  (the only mutation of the profile `DirBuilder` is Unix-only).
- `cargo test -p goat2-host-screen --lib direct_cdp::`: 88 passed, 2 failed in each of 11 runs (4 under 12-core load):
  - `ops_emulate::tests::emulate_applies_and_resets_on_a_real_page`: direct tabs followed the host theme
    (`prefers-color-scheme: dark` on a dark desktop). The Node helper and Playwright start every page light
    (`apps/browser-helper/src/tabExtraActions.ts:11` `DEFAULT_MEDIA`). A real parity bug, not a test bug.
  - `socks::tests::drop_stops_listener_and_connections`: Windows refuses a connect to a closed loopback port only
    after about 2 s (SYN retries; measured 2083 ms), the whole 2 s budget of the test.
- One suite run left 9 `goat2-cdp-*` profile folders in `%TEMP%`: `BrowserProcess::kill_now` called only
  `start_kill` (the top `chrome.exe`); the kill-on-close job ended the rest of the tree only when the struct's fields
  dropped, after `shutdown`/`Drop` had already tried to remove the still-locked profile.
- The intermittent `expected ok, got Unknown { reason: LostChannel }` on `open` (first seen in
  `port::tests::incognito_tabs_do_not_share_cookies_and_popups_are_closed`, here also in `review_r1`/`review_r9` tests):
  instrumenting `ops_nav::navigate_to` showed `Page.navigate` answering `errorText: net::ERR_UNSAFE_PORT`. Test servers
  bound `127.0.0.1:0`; with a dynamic range starting at 1024 the OS sometimes hands out a port on Chromium's restricted
  list (`kRestrictedPorts` in `net/base/port_util.cc`, highest 10080), and `navigate_to` maps that failure to
  `Nav::Lost` as the helper does (`apps/browser-helper/src/tabManager.ts` open catch). Default ranges (Windows 49152+,
  Linux 32768+) never hit it, so it looked unreproducible. Not specific to incognito.

## Changes

- `process.rs`: `kill_now` closes the job through `ProcessTree::kill` (whole tree; Unix process-group kill unchanged);
  profile removal runs off the async workers and retries for up to 10 s (`spawn_blocking` in `shutdown`, a thread from
  `Drop`), warning without the path when it gives up; `--disable-breakpad` as Playwright does. The clippy error was
  fixed on `goat2` meanwhile (#5114, `cfg_attr(not(unix), allow(unused_mut))`); the merge keeps that fix.
- `browser.rs` `setup_tab` applies `ops_emulate::media_params(None)` before the page runs; `restore_media` (after the PDF
  print-media check) restores the same defaults instead of clearing to the host theme.
- Tests: Windows real-browser zero-orphan and profile-removal test (`process_tests.rs`, counts live processes whose
  command line names the unique profile folder, via CIM, printing counts only); `test_support::page_listener` keeps test
  pages above port 10080; SOCKS drop test budget 10 s; emulate test checks media after a PDF.

## Verification (`67b9170b09`/`7ded99dea1`; then the merge of `origin/goat2` `6494eece51`)

- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: exit 0. `cargo fmt --check`: exit 0.
  `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `GOAT2_HEADLESS_CDP_DIRECT=1 cargo test -p goat2-host-screen --lib direct_cdp::`: 5 consecutive runs, 91 passed, 0 failed
  each; after each run 0 live processes naming a `goat2-cdp-` profile and 0 profile folders left.
- `cargo test -p goat2-host-screen --lib`: 512 passed, 0 failed, 1 ignored (pre-existing).
- After merging `origin/goat2` (`6494eece51`, adds `--block-new-web-contents`): clippy and fmt exit 0; the `direct_cdp::`
  suite 2 runs, 91 passed each, 0 live processes and 0 profile folders left.
- The new Windows orphan test fails on the base `process.rs` (`profile left, graceful=false`) and passed 10 of 10 isolated runs.
- Independent review: gpt-6.1-terra (high), 1 round, 0 P0/P1; its two P2s (blocking removal on the runtime, silent
  give-up) are fixed in `67b9170b09`; P3 (the orphan test finds processes by profile marker, not job membership) stays:
  every Chromium child type seen (browser, crashpad, gpu, utility, renderer) carries the marker.

NOT RUN: macOS and Linux builds of this branch (the Linux zero-orphan tests are unchanged); a live host driving a screen
cell with `GOAT2_HEADLESS_CDP_DIRECT=1`; `scripts/disk-preflight.sh` (Windows fixes in progress in another lane; 812 GB free).

Follow-up: `navigate_to` answers `unknown lost_channel` for any `Page.navigate` `errorText`, including definitive refusals such
as `ERR_UNSAFE_PORT`; that matches the helper today, and changing it is a contract decision for both backends.
