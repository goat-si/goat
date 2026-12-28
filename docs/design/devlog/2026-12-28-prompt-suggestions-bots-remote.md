# Next-prompt suggestions in bot chats and on other machines (2026-12-28)

## Goal

Issue #7088: after a finished reply, a bot chat and a thread or bot chat opened from another machine offer the same Tab
suggestion as a local thread, with the same rules for Tab, Esc, typing, a newer turn and the setting.

## Baseline & Audit Evidence

Baseline `6fb06edf287` (`origin/goat2`, 2026-12-28). Observed by reading the code and by tests on that baseline.

- Local bot chats already work on web and desktop: #7320 (`bd2d82d892`) wired `apps/web/src/app/BotChat.tsx`. The host
  generator (`crates/goat2-host-core/src/prompt_suggestions.rs`) never looked at the thread kind. Only the host test for
  a bot thread was missing.
- Remote threads and remote bot chats got nothing: `crates/goat2-host-ws/src/ws/thread_feed.rs` sent the frame only to
  the host's own client sockets. That was on purpose (see 2026-12-12-prompt-suggestions.md, P0): a viewer's relay
  (`ws/remote_thread.rs`) ends its stream on a frame type it does not know.
- The web store and both composers already take the frame with its `machine`. The web tests added here passed before the
  host change.
- A defect found on the way, for local views too: after a resume the host sent a suggestion only when there was one. A
  withdrawal lost with a dropped stream, a lagged feed or a reconnect left the old suggestion in the composer.

## Decisions

- Opt-in in both directions, as peer zstd (Perf-R6d). The owner lists `ui_thread_prompt_suggestions/1` in the thread
  stream's hello, and only a viewer that finds it sends `{"type":"peer_prompt_suggestions"}` before it subscribes. Any
  pair with an older machine behaves as before.
- Two settings count. The owner's `promptSuggestions` decides whether a suggestion is made. The viewer's decides whether
  it shows, on the web, the desktop and a phone connected to that machine. Switched off, the shown one goes at once.
- The viewer checks the text against the contract's bounds (one line, 160 UTF-16 units) and drops anything else.
- A subscription resumed after a cursor gets `null` when there is no suggestion. A fresh one gets no frame.
- A machine that stays away cannot withdraw its suggestion, so the viewer's host does, just before it reports the
  machine offline. Retry brings back the current one (review round 1, P2).
- Switching the viewer's setting on again shows nothing until the next finished turn, as for a local thread (review
  round 1 asked for a replay; kept equal to the local rule).
- Nothing new is generated and the critical-pressure skip is unchanged: only the owner makes suggestions, whether or not
  anyone watches. A relayed one costs one frame of a few hundred bytes.
- The code is one module, `crates/goat2-host-ws/src/ws/prompt_suggestion.rs`. It replaces `send_suggestion` in
  `thread_feed.rs`, which is deleted.

## Verification Proofs

The commands and results for the final head are in the pull request body.

- Failed before, pass after: the four two-host tests in
  `crates/goat2-host/tests/remote_thread_view/prompt_suggestions.rs`.

NOT RUN: iOS and Android builds and tests (no file of theirs changed). Two real machines over Pen. CI.

## Open Gaps

- iOS and Android bot chats have no suggestion chip yet (the mobile half of P1-15). Their thread composers already read
  the frame with its `machine`, so a remote thread needs no change there (inferred from reading the code).
