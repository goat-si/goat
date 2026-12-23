# Android: a thread opens at once on a slow connection (Beta .24, lane A1)

2026-12-22 · base `pr/android-native-beta23` `5fb707c076` · branch `goat2_android_b24_a1_slownet_instant_open` · blueprint SN-A1 and SN-A2

## Problem

- Opening a thread subscribed first and read the page second. The desktop-sized replay (up to 1 MiB) filled the link, the page
  waited behind it, and `read_page` gave up after 15 seconds.
- That timeout was shown as "Messages not cached" and "offline", over a connection that worked.
- A saved page counted as loaded, so after a failed refresh nothing asked for the newest messages again.
- Pull to refresh closed a connection that was still delivering.

## Opening a thread

`core/rpc/LiveThreadOpenLoader.kt` runs these steps in order:

1. Show the page saved on the phone, marked as not confirmed.
2. Read the newest 30 lines. The read waits 30 s, and up to 60 s while frames arrive.
3. Subscribe, also after a failed read, with `compactWindow` and `acceptBatches`.
4. Read the 70 lines before them in the background.

Context usage, the operational card and task steps wait for step 2.

## Decisions

- The saved page joins both reads, up to 100 lines. Saving only the first 30 would make an offline thread shorter than before.
  Pages join only when they share a line with the same type and time, so a log written anew replaces the old one.
- A failed load over a working connection is not repeated by itself. Retry, opening the thread again or a new connection does.
- Only the connection decides "offline". The label waits five seconds, and other labels stay at least 600 ms.
- Connection state lives beside the messages (`ThreadOpenState.kt`), so a failure cannot remove or move them.
- Saved approvals, questions and resend requests show, and take no answer until the fresh page confirms them. The composer does
  not offer "Decline with feedback" in that time.
- A replay leaves out the starts and ends of turns the phone already knows. An old turn in the first batch would otherwise end
  the one that runs now.
- The first subscription has no cursor, because the phone does not know the thread's epoch. The host then does not report what it left
  out, so the phone compares the first replayed lines with the newest line it received (`LiveThreadCoverage.kt`) and reads what is
  missing, up to 600 lines. After a longer absence the older rows go, and "Load earlier" continues from there.
- An open belongs to one connection. When that is replaced, the page is asked for again over the new one.
- Refresh keeps a connection on which any frame arrived since it asked.

## Verification

Code head `de59f043c7`, JDK 17. Only this file changed after it.

- Red first: 15 of the first 19 tests of `Beta24SlowNetThreadOpenTest` failed on `5fb707c076`. The other 4 guard what already worked.
  All 14 tests for review findings failed before their fix.
- `:app:testPreviewDebugUnitTest`, which includes the Compose tests: 4,469 tests, 0 failed, 14 skipped. The skipped ones need a render
  folder or the native library.
- One earlier full run failed in `Beta21BotsFullParityTest.p229`, a bot screen this change does not touch. It passed alone and in the
  other three full runs.
- Native Android ratchets 0/0. `check-discipline` against the base: 0 findings.
- Headless renders of states 1, 2, 4, 5, 6 and 7 in Light and Dark, English and Korean, and state 5 at the largest text size.
- Review (Sonnet 5.6, high, two rounds, both FAIL). Round 1 found six P1, round 2 one more. All are fixed with a test each. There was
  no third round, so nobody but the author checked the last fix, `de59f043c7`.

## Left as it was

- The log line says `zstd=offered`. The native client does not tell the app whether the host accepted compression, so that
  needs a change in the Rust client.
- The feed's "Worked for" is English in a Korean app (`ThreadWorkLogModels.kt`), as before. The composer's "Ask anything" is English only
  in the headless renders, which do not change the system locale.
- "The connection dropped before the computer confirmed the message" should name the computer (blueprint 4.4). The text is drawn in
  `ThreadFeedNotes.kt`, outside this lane.
- `scripts/disk-preflight.sh` refused this machine for its missing kache and OpenSSL files, with 210 GB free. Only Gradle ran here.
- NOT RUN: a real phone or emulator on a throttled network. The timings are proven with a virtual clock and a fake host.
- NOT RUN: TalkBack itself. The order of announcements, labels and target sizes is tested.
