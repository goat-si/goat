# Android .33 lane L8: fast recovery on 5G for Threads, Bot Chat and images

## Goal

A phone on 5G with full signal no longer stays on "Slow connection · Showing saved messages" for a minute. When the connection
died without a word, Threads, Bot Chat and images find out within seconds and go on over a new one.

## Baseline & Audit Evidence

Base `goat2` at 039284051d. Reported by the owner on 2026-12-25: recovery on 5G is far too slow in Threads and Bot Chat, and images
keep spinning. Read in the code of that base:

| Where | What it waited for |
|---|---|
| `core/transport/LiveGoatCoreClientReconnect.kt` | 45 s of silence and 10 s for an answer before a dead connection was closed, 35 s for a dial, 60 s after five failed dials, up to 30 s between two dials |
| `core/rpc/LiveThreadOpenLoader.kt` | 30 s for the newest page, 60 s while anything arrived. A page that failed over a working connection waited for Retry |
| `core/transport/LiveRemoteThreadRecovery.kt` | up to 30 s between two tries for a thread behind another computer |
| `features/bots/chat/GoatBotFullViewModel.kt` | nothing: a chat that failed over a working connection was not loaded again |
| `features/bots/LiveGoatBotOutbox.kt` | up to 30 s between two tries to send |
| `core/ffi/LivePenHttp.kt` | 125 s for a download, also after its connection was gone. `UnifiedMediaCache.withSingleFlight` kept every retry of the same image behind it |
| Message, tool and Markdown images | nothing: the effect that loads an image did not know about the connection, so a new one changed nothing |

Pings: `UniFFIPenSocketProxy.handleFrame` answers a `ping` and drops it, so it never counted as a sign of life in the app. The
runtime itself did not check this. It does now.

## Decisions

All by the lane unless another source is named. Everything below holds only while the app is in front. Nothing runs in the background.

- **Only an answer counts.** A question is `subscribe_host_status` with its own `subId`, and only a frame with that id proves the
  connection. Frames that still arrive show that the answer is behind them and give it more time. Pings give none.
- **When it asks.** After 8 s of silence, when a thread or bot chat read waits longer than 4 s (at most once in 5 s), when the app
  comes back, when the network changes, and when somebody taps Retry or pulls to refresh.
- **A slow link is not a dead one** (review of the iOS lane). The time for an answer is 3 s, and 6, 12, 24 and 30 s after each
  connection that was replaced for its silence. It starts at 3 s again once a page or the last running download arrived. Dials get 8, 16 and 30 s.
- **An upload gets 30 s** (review, round 1). It fills the way up, so the answer is late, and an upload whose connection was replaced
  is thrown away. The price is that a dead connection is noticed up to 27 s later while something is sent over it.
- **The 60 s of the relay stay.** After close code 4430 no dial is made earlier.
- **Threads** that failed are read again after 1, 2, 4 and 8 s, 20 times at most (4 when the computer answered with an error), and at
  once over a new connection. The row "Slow connection" has a Retry button now, with the words that the "Couldn't update" row already used.
- **Bot chats** are loaded again after 0.5, 1, 2, 4 and 8 s, over a new connection at once. The older pages belong to lane L3 and are unchanged.
- **Images** load again over a new connection while they are not here. Only a failure over a connection that stayed counts, five at most.
  Downloads end with their connection, so that no retry waits behind one that hangs.
- No new words were needed, so there is no `strings_beta33_l8.xml`.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_android_b33_l8_fast_5g_recovery_threads_bots` | AND-B33-L8 | everything above | 605fa847e9, d76b18a8f6 and af5e51feb8 on 039284051d (2026-12-25), no pull request |

## Verification Proofs

- Tests of the lane over the old code: 32 tests, 17 failed (`Beta33FastRecoveryTest` and the tests around it on 039284051d). With the
  reaction to a new connection taken out of `ConnectionReloads` and `GoatBotLoadRetry`, all 7 tests of `Beta33ReconnectReloadTest` fail.
- Review findings: the four tests of round 1 fail on 605fa847e9, the four of round 2 fail on d76b18a8f6.
- `:app:testPreviewDebugUnitTest` on af5e51feb8: 5447 tests, 24 skipped, 1 failed. That one,
  `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc`, fails on 039284051d in the same way (date format of the JDK 21 used here).
- `node scripts/check-native-mobile-ratchets.ts`: pass.
- The row with its Retry button was drawn without a device in English and Korean, Light and Dark, and looked at.
- Independent reviews (Opus 5.6, high), reading only. Round 1 on 605fa847e9: one P1 (uploads), one P2, two P3. Round 2 on d76b18a8f6:
  one P1 (a small download took the patience of a waiting page), two P2, one P3. All were fixed, except that no test runs the native
  supervisor. The confirmation on af5e51feb8 found no P0 and no P1.
- NOT RUN: a phone on 5G or an emulator, a run against a real computer, the native Rust supervisor (its code was read),
  `node scripts/check-ratchets.ts` (this checkout has no node packages), CI.

## Open Gaps

1. Nobody has seen this on a real phone whose connection dies. Next step: Build 33 on 5G, open a thread and a bot chat after the
   phone was asleep, and look for "Replacing a silent connection" in the log.
2. The tests use the Kotlin supervisor. The native one differs in its own fixed 10 s for an answer, which every prompt clears.
3. Pull to refresh during an upload over a silent link: when the upload ends between 8 and 10 s after the pull, the connection is
   replaced at once. The message stays in the outbox. Next step: let a question that saw an upload keep its longer time.
