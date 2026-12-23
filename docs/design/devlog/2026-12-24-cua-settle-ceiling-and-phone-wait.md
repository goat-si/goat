# Computer use: settle ceiling, page-load gate and faster phone waits

## Goal

An agent that asks an app input to wait gets a fresh window soon after it goes quiet, also when the window never does: a
spinner or streaming text used to run into the deadline. Phone text waits notice a change sooner.

## Baseline & Audit Evidence

Base `3c7479401e` (2026-12-24). Read from code at that commit:

- The host had `waitForSettle`, but `crates/goat2-screen-cell/src/prelude.js` refused it on every app input, so no cell
  could use it.
- On macOS the host never called the helper's settle tool: the capability manifest does not list it. Every wait compared
  window-list entries.
- After a wait that ends with a read still running, the helper refuses other calls until that window is read in full in
  the same session. The host sent the wait without a session, so using the tool would have locked windows out.
- The Swift settle fixtures were run by no script.

## Decisions

- **Ceiling.** 600 ms after the first change (100 ms to the timeout) a final read settles the wait with reason
  `noisy_ceiling`. A caller that asks for a longer quiet period and names no ceiling gets all of it. A notification whose
  window or privacy is not resolved yet still holds the result back, and a refusal or a closed window wins.
- **Resize.** 120 ms without a change after the window's own resize, for the ceiling too. A text area that grows is an
  ordinary change.
- **Page load.** The final read waits while `AXLoaded` is false or the toolbar's reload button shows stop. The walk to
  find them stays outside the page (160 nodes, 12 levels, 150 ms) and its result is kept for the wait. The button's
  words are matched in English only. The default bound leaves time for the final read, and a result that arrives while
  the page still loads says `pageLoading`.
- **macOS route.** Only an explicit `waitForSettle` uses the helper, and only one that advertises `noisy_ceiling_ms`.
  `bringToFront` settles by default and keeps the window list, because a helper wait reads the tree twice.
- **After a wait.** The host sends its session, makes the recovery read itself, and starts a new driver session when that
  read fails or takes over 2 s. A degraded read now ends the helper's recovery state, since some windows never give a better one. Element
  references carry over to the wait's last read.
- **Window list.** It misses changes inside the window, so the cell's result says `watched: "window_list"`. No ceiling after the listeners refused a window or while the listing does not show it.
- **Fixed 60 ms wait before a read.** Skipped after a native settle with 80 ms of quiet. An input without
  `waitForSettle` has no event data, so what is left of the 60 ms stays.
- **Driver wait.** `waitForSettle` sends `post_action_wait: none`: the host does the waiting.
- **Phone.** Pauses of 50, 75, 125, then 250 ms. Curtain and security checks are unchanged.

## Active Branches/SHAs

| Branch | Scope | Base |
|---|---|---|
| `feat/cua-fast-1-settle-ceiling-and-phone-wait` | this entry | `3c7479401e` |

## Verification Proofs

On macOS arm64, observed 2026-12-24 on the tree of this branch's first commit. The Mac's default SDK does not match its
compiler, so every build used the installed macOS 26.5 SDK through `SDKROOT`.

- `scripts/test-computer-use-helper.sh` -> exit 0: 17 unit checks, 47 fixture scenarios (12 settle, 13 observer, 22 MCP),
  the full helper compile and both private symbol audits.
- `cargo test --locked -p goat2-host-cua -p goat2-phone` -> 1096 passed, 7 ignored; 265 passed.
- `cargo test --locked -p goat2-host-skills -p goat2-screen-cell -p goat2-host-mcp-catalog` -> 0 failed (skills 106).
- `cargo test --locked -p goat2-host-mcp -- --skip stdio_pool` -> 368 passed. Seven of the skipped `stdio_pool` tests fail
  the same way on the base commit on this Mac (their child process does not answer).
- `cargo test --locked -p goat2-host-screen --lib` -> 1008 passed, 1 failed: the `upload_guard` root test, which fails the
  same way on the base commit on this Mac.
- `cargo clippy --locked --all-targets -- -D warnings` on the six changed crates, `cargo fmt --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`, `python3 scripts/check-layers.py --manifests` and
  `pnpm check:parity` -> clean.
- `pnpm check:ratchets` -> exit 0 after the rebase onto `5c364f6c00`, where the Rust tests, Clippy and the checks above ran again.
- Red first, by taking the change out: without the ceiling the `noisy-ceiling`, `resize` and `page-load` fixtures fail; with
  250 ms pauses the phone ramp test fails; without the session the reference and lockout tests fail.
- Independent review (two rounds: plan, then code): four P1 in the plan, all fixed; no P0 or P1 in the code. Its P2s are
  fixed. It also ran 300,000 random event orders through the state machine: no stuck wait, no settle on an unresolved
  notification.

NOT RUN: a live app through the packaged helper, Windows and Linux builds, the full workspace suite, CI opt-in jobs.
`swift test` does not apply: the helper has no Swift package.

## Open Gaps

- After a failed recovery read the new driver session waits until no other thread has a call running. Until then the
  helper refuses other windows with `fresh_observation_required`.
- No CI job runs `scripts/test-computer-use-helper.sh`; it stays a manual macOS check.
- No measurement on a live app yet: compare a click with `waitForSettle` on a quiet, a noisy and a loading window.
- Reload-button words in other languages; those browsers rely on `AXLoaded`.
- Windows and Linux drivers have no ceiling of their own. A driver that advertises `noisy_ceiling_ms` gets it.
