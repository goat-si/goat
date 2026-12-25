# Android keeps the first hello of a computer

## Goal

After the app starts, the threads are there at once and the Inbox can answer. While a list is still on its way, the Threads
page shows loading and does not say that there are no threads.

## Baseline & Audit Evidence

- Baseline `eb799c6966c` (`goat2`, 2026-12-25) plus the unmerged `fix/android-choose-then-send`, with one log line for each
  frame that came in.
- Observed: the hello was refused in 8 of 20 app starts on the emulator.
- Observed, without a saved list: the Threads page said "No threads yet" for 10 seconds although the computer had threads.
  Then the list came, when the wait of `LiveCardsFirstRequest` was over (`HELLO_WAIT_MS`).
- Observed: the options, Submit and Dismiss of an Inbox question stayed disabled about a minute after the start. They worked
  after a new connection.
- Read in the code of `eb799c6966c`, `LiveGoatCoreClientRuntimeSocketLifecycle.kt`: `attachCurrent` took the socket out of
  `pendingSockets` (line 177) before it put it into `attachedSockets` (line 185). In between, `isCurrentOrPendingSocket`
  refused its frames, and the hello is the first one.
- Read in the code: the gap is older than #7376. That change made the thread list wait for the hello, so the delay is new.

## Decisions

- A socket is attached first and leaves `pendingSockets` after that. `isCurrentOrPendingSocket` looks in the same order,
  pending and then attached. With the other order it still missed a socket that moved between the two looks.
- The bot list hears of the connection before it is attached. A hello between attaching and the end of the setup was let
  in before, but the bot list did not know the socket and lost the permission.
- Three callers close a connection without the dial lock. A socket that was closed while it was attached is taken out again,
  and the connection it was to replace is closed too.
- `WorkspaceSnapshot.awaitsThreads` is true until every connected computer has sent its list, or 45 seconds after the
  request. The Threads page then uses the loading state it already had.
- Unknown permission still disables an Inbox question. With the hello kept, it is known from the start.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/android-first-hello` | Lane ANDROID | `apps/mobile-android` | landed as `86b51e5a6d8`, #7385 (2026-12-26) |

## Verification Proofs

- `FirstHelloTest` delivers the hello at fixed points, without sleeps. Failed first: between the two maps, between the two
  looks, after attaching and before the setup, a connection closed on the way, and the replaced connection left open. A
  hello on a socket that is still pending and a late hello of the old socket were handled right before too.
- `ThreadsAwaitedTest`: five tests, one of them on the real page. That one fails without the change of the page.
- On `94128c1feb7`: `:app:testPreviewDebugUnitTest` 5778 tests, 0 failed. `check:parity` and `check:ratchets` passed.
- Emulator, app from `2acae2c9de0` plus the log line: 20 starts, 0 hellos refused, no 10 second wait. The host library was
  newer than in the first series and the Mac was under more load.
- Emulator, app from `94128c1feb7`: 16 starts without a saved list had the threads at the first look. An Inbox question was
  answered. One new pairing had its list 1.2 seconds after the hello.
- Pictures of the loading state are in #7385. The scratch host was paused for some seconds to catch it.
- NOT RUN: the version before #7376 on a device. A real phone.

## Open Items

- An error as the answer to the thread request ends the loading state only after the 45 seconds.
- The emulator's system UI hung once under load, and Phone Use then refused every read with `surface_metadata_invalid`.
