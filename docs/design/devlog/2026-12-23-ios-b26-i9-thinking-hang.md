# iOS: a re-entered thread stays on Working / Thinking (Build 26, I9)

## Goal

Owner report from Build 25: send a message, leave the thread, open it again while the agent works. The screen stays on
"Working 1m 8s" and "Thinking" and nothing moves. The cause analysis is a source audit of `aac231cf0d` and I4 (R1 to R10, S1).
This lane fixes R1, R2, R3, R5, R6, R8, R9 and S1 on iOS.

Base: `aac231cf0d` with I4 (`14c02c4483`), I8 (`09adb85f25`) and I2 (`8ee8693571`) merged. The only conflicts were in
`Localizable.xcstrings`. Each side had added other keys, and all of them are kept.

## What changed

- **Every entry refreshes (R1).** A pushed screen gets a new focus state over the cached view model, and that path never
  refreshed. It does now when messages from the machine are on screen. The first load still belongs to the screen's task.
- **Every entry renews the live feed (R2).** `renewThreadSubscription` ends the old feed, forgets it and opens a new one with the
  machine and the last cursor, after the surface claim. The host sends the text so far and the running items only when a
  subscription starts. The app coming back from the background does the same, because the Rust client drops partial text then.
- **A slow page does not hold the stream back (R8).** Without a page after 2 s the thread subscribes anyway.
- **Live reasoning (R3).** `reasoning_text` and `reasoning_summary_text` have their own table in the runtime store. The feed shows
  one running reasoning row in place of the bare "Thinking". Only that row follows the text.
- **Feeds the host ended (R5).** Any final error frees the thread. `store_error` and `remote_unreachable` retry with the existing
  backoff. `remote_outdated` and a deleted thread do not, and the screen says why.
- **Relayed threads are focused by the names their frames carry (R6)**: the owner's node ID and the thread's own ID. The screen's
  request is kept and resolved again, because a machine can change between direct and relayed while the screen is open.
- **A network change probes open sockets (R9).**
- **A pull request that changed while covered is read again (S1).**

## Decisions

- **`owner_stream_lagged` does not end a feed.** It names the thread's subscription, but the host keeps the stream open
  (`thread_feed.rs`), as it does after `payload_too_large`.
- **The exact sent parameters are kept.** The Rust client names a feed by them. A cursor adds `allowReplayGap`, and an unsubscribe
  built without it would end nothing.
- **The bridge says which subscription a feed got.** A failed replay answers before any frame of the feed, so an error could not
  be matched to its thread.
- **The cursor follows live lines** after the feed caught up. A reset forgets it. A new connection still asks for the last turns
  and not for a cursor.
- **While a retry waits, a refresh does not subscribe.** Opening the thread again does, at once.
- **Text and log frames reach Swift on two queues.** Reasoning that arrives after its end is ignored, and a caught-up frame drops
  only reasoning of other runs.
- **The pull request comparison** leaves out what other answers decide: permissions, auto-merge and the derived check state.
- **A caught-up frame without a fold or a card does not say that no run is open.** The host leaves both out when the window holds a
  base line (`replay.rs`). The run known from the lines counts then. While a feed replays, new live reasoning has no run yet,
  because text can overtake the lines and the run that looks open may be an earlier one.
- **A deleted thread waits until it is opened again.** A bot chat subscribes before it reads, so without this it could ask in a loop.

## Verification Proofs

- Commits: `daece06ed0` (the fixes), `645cb315b9` (review round 1) and `ac80459bcb` (review round 2).
- Red first: the first 19 tests of `Build26ThinkingHangTests` ran on the sources before the fixes. 17 failed, at least one for each of
  R1, R2, R3, R5, R6, R8, R9 and S1. The other 2 are guards that must hold before and after: a first open reads one page, and errors
  that leave the stream open change nothing. Six further tests of `daece06ed0` cover details of the fixes and have no red run. The
  tests for both review rounds failed before their fixes, except that the lock around ended feeds has no test of its own.
- `swift build --build-tests` at `ac80459bcb`: 0 warnings.
- Full `swift test` at `ac80459bcb`: 5,533 XCTest, 86 skipped, 2 failures, and 871 Swift Testing passed. The base with the three
  leaves fails the same two: `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` and
  `Build24IntegrationTests.testTheThreadsTabShowsNoMadeUpFace`.
- One of five full runs also failed
  `Build20ComposerQueueOutboxTests.testS2_P0_2_NativeDispatchHonorsBackoffReconcilesStaleInFlightAndRequeuesAbortedBatch`. It passed 10 of
  10 runs alone and in both later full runs. Probable cause: the drain of the new connection still runs when the test asks for one.
- With the real Rust client (host bindings in a scratch package): all 30 fake-bridge and 5 Rust tests of this lane pass.
  `Build26ThinkingHangRustTests` is skipped by the compiler in a plain `swift test`, which has no Rust client.
- `GOAT2Native` Debug for the iOS Simulator at `ac80459bcb`: build succeeded.
- `check-discipline`: 0 findings. `ios-swift-file-lines-over-800`: 0 / 0.
- The live reasoning row, folded and opened, was looked at in headless renders (`Build26ThreadRenderTests.testLiveReasoning`).
- Independent review (Claude Opus 5.6, high): round 1 found 1 P1, 3 P2 and 3 P3. The P1 was live reasoning hidden after a feed caught
  up without a fold. Round 2 passed with no P0 or P1. Its P2 is fixed in `ac80459bcb`, which no reviewer has read.
- NOT RUN: a phone, a booted simulator or a live host. The build for the simulator was not opened.
- NOT RUN: a real change between Wi-Fi and 5G. The probe is tested with a fake socket.

## Open

- The Rust client holds the newest piece of live text until the next one arrives, because nothing calls `flush_coalesced`. In a pause
  the last words can be missing. This was so before and belongs to `crates/`.
- After a return the page can be read twice, once by the entry and once when the new feed caught up. It costs data and blocks nothing.
- A deleted thread that comes back under the same ID gets no live updates in a bot chat, or on a thread screen whose load had failed,
  until the next connection or a pull to refresh.
- Not in this lane: R4 in Rust for both apps, R7 and R10 on the host, and the Bot Chat causes B1 to B5.
- Which of the causes hit the owner's phone is not proven. No device log of that minute was available.
