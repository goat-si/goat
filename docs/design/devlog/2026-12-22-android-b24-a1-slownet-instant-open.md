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
- Refresh keeps a connection on which any frame arrived since it asked.

## Verification

VERIFICATION_PLACEHOLDER

## Left as it was

- The log line says `zstd=offered`. The native client does not tell the app whether the host accepted compression, so that
  needs a change in the Rust client.
- The composer's "Ask anything" and the feed's "Worked for" are English in a Korean app. Both are older than this change.
- NOT RUN: a real phone or emulator on a throttled network. The timings are proven with a virtual clock and a fake host.
- NOT RUN: TalkBack itself. The order of announcements, labels and target sizes is tested.
