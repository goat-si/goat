# iOS Build 24, lane L5: machine removal, hub terminals, push routing, refused approvals

## Goal

On the native iOS app:

- A removed machine leaves nothing behind that a later pairing could send or show (E2E-04, E2E-29).
- A terminal on a machine behind a hub attaches again when that machine returns (E2E-15).
- Old terminal queries in replayed history are never answered into the shell (E2E-23).
- A push opens on the paired machine, whichever id the host sends (E2E-17).
- A refused offline approval is shown to the person and lets the thread's later messages go (E2E-21).
- Offline errors name the machine, and untitled threads never show their raw id (UX-09, UX-16).

## Baseline & Audit Evidence

Baseline `40fefe7343` (2026-12-22). Findings from reading that commit, each with a test that failed on it before the fix:

- Removal cleared live state only. Outbox rows, drafts and saved threads stayed, keyed by the environment id, so pairing the same
  machine again sent the old rows.
- `remote_unreachable` reached `LiveTerminalOutputBroker.failSubscription` without its code and ended the terminal for good.
- A fresh attach replays history, and the Ghostty write callback was already installed, so old device queries were answered.
- The host puts its Pen node id into a push. The app keys machines by environment id.
- The Rust outbox hands out only the first row of a thread. A permanently failed approval stayed first, and nothing in the app could
  retry or discard it.

## Decisions

- **Removal** (`LiveGoatCoreClient+MachinesAndPairing.swift`) discards outbox rows, thread, new-task and bot drafts, saved
  conversations and thread cards of that machine. Rust refuses to cancel a row that is being sent, so the drain discards again when
  the send ends. Pairing a machine that was not paired before also discards rows left by Build 23. Both skip the parts that need the
  full list of saved machines while that list has not been read yet.
- **Frame order**: `terminal_resume`, `terminal_resized`, `terminal_status` and `terminal_exited` now share the queue of
  `terminal_output`. Before, the end of a replay could overtake the replay.
- **Replay gate** (`TerminalQueryReplies.swift`): the terminal answers only after `terminal_resized`. Older hosts do not send it. For
  them the gate opens after 2 s without output, 10 s at most.
- **Replay fence**: a write callback set after the replay still received the answers to it, because Ghostty queues them behind it.
  Found by a simulator test. The app now asks for a private mode that no terminal has (DECRQM 30023) and drops everything up to
  that answer.
- **Answers are not typing**: they never wait for a reconnect, and closing the surface drops those on their way.
- **Refused approvals** are recorded, removed from the outbox and shown in an alert that can open the thread. An approval whose
  delivery is unknown is described as possibly not arrived. A machine that is only away keeps its approvals.
- **A refused message still blocks its thread**, because the person can retry, edit or discard it.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_ios_b24_l5_e2e_hub_push_removal_terminal` | iOS-B24-L5 | this entry | see the branch, based on `40fefe7343` |

## Verification Proofs

Observed on 2026-12-23 on the source of this branch:

- Tests first: 11 tests written against the baseline, 9 failed there and 2 guards passed.
- `swift build --build-tests -Xswiftc -warnings-as-errors` in `apps/mobile-ios`: passed.
- `swift test` without the Rust core: 4,914 tests, 84 skipped, 0 failures. An earlier run had two failures in
  `LiveBuild7ForensicQAFixesTests` that did not come back. Three older tests that asserted raw ids in error text and titles were
  changed to the new text.
- `Build24HubPushRemovalTests` in it: 30 of 30.
- iOS Simulator (`xcodebuild test-without-building`): `Build24HubPushRemovalTests` 30 of 30 and `Build24TerminalSurfaceReplyTests`
  3 of 3, the latter against the real Ghostty surface. With the fence switched off, all three of the latter fail with the old
  answers.
- `xcodebuild build` of `GOAT2Native`, Debug, for the simulator: passed.
- `scripts/check-native-mobile-ratchets.ts --ios`: `ios-swift-file-lines-over-800` 0 / 0. `scripts/check-discipline.ts`: 0 findings.
- With the Rust core linked on macOS, before the replay fence was added: `Build24HubPushRemovalTests` 31 of 31. The wider run of
  867 tests had 9 failures in existing suites (notes, terminal JSON strictness, outbox wake, QR redaction, history cursor). They
  look unrelated from the code they cover. A comparison run on the baseline did not succeed, so this is inferred.

NOT RUN: the app paired to a live host (removal, hub outage, push taps and refused approvals were tested against fakes and the Rust
core only).
NOT RUN: a simulator or device build with the Rust core linked. The iOS Rust targets are not installed on the machine used.
NOT RUN: Light and Dark screenshots of the refused approval alert. The pull request that carries this branch needs them.

## Open Gaps

1. **Ghostty blocks on itself when one block of output holds more than about 64 queries.** Observed in the simulator with 2,000
   queries in one replay: the I/O thread and then the main thread waited forever. Cause, read in the vendored revision
   `cf8edc23f3`: `feed_data` is parsed on the I/O thread (`src/termio/Thread.zig`), which sends each answer to its own mailbox of 64
   entries (`src/termio/mailbox.zig`) and waits for room that only it can make. The baseline feeds the same library the same way, so
   this is not new, but it was not reproduced on the baseline. Next step: fix it in the fork and rebuild `GhosttyKit.xcframework`.
   The React Native app uses the same framework.
2. **Two changes in `Features/Bots/` belong to lane L1** and were handed to the integrator as a patch:
   `LiveGoatCoreClientFrames+TerminalAndStreams.swift` passes the error code to `failSubscription`, and
   `GoatBotFullViewModel+Home.swift` uses `GoatThreadTitle.display`. Until the first lands, a hub outage is recognized by the host's
   fixed sentence, for relayed terminals only. Until the second lands, Bot Home can still show a raw thread id.
