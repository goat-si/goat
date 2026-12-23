# Android Beta .24, lane A2: thread list and Inbox

Branch `goat2_android_b24_p0_a2_threadlist_inbox`, based on `e88ae92503` (`pr/android-native-beta23`, which contains `5fb707c076`).
Findings are from audit 2524. Files: `features/threads/list/`, `features/inbox/`, `core/storage/ThreadsFilterStore.kt`.

## What changed

| Finding | Before | Now |
|---|---|---|
| TH-02 (P0) | "Working section" was saved and never read | `ThreadListSettingsStore` reads it where Settings saves it. Off: no Working shelf, and active threads can be moved where the host allows it |
| TH-03 (P0) | "Show GOAT Bot threads" was saved and never read | Bot threads are listed while it is on. Work in the bots fold stays only there, as in React Native |
| TH-04 (P1) | No Archive or Delete for a thread on another machine | Both are in its menu when the paired host reports `remoteDeleteArchive`. Regenerate title is there too, under `remoteThreadCommands` |
| TH-05 (P1) | A message match opened the thread at its normal place | The row keeps the message id and asks `ThreadPendingJumps` for it. A title match still opens at the normal place |
| TH-17 (P2) | The delete message sent the person to a computer | It names Settings › Archived threads on this phone |
| TH-18 (P2) | An Inbox question could only be answered or skipped | "Dismiss without answering", which sends `cancel` like the thread's own card |
| TH-19 (P2) | A running child thread had to be opened to stop it | Stop is in its row menu |

## Found on the way

- **A live search never listed a thread found only in a message.** The host names the thread by its own id. The list looked it up by an id
  that also carries the machine. `aLiveSearchListsThreadsFoundOnlyInAMessage` failed before the fix.
- **"Show GOAT Bot threads" is on two pages, and each saves its own id.** The list follows the switch that changed last and remembers it
  over a restart. Until lane A7 saves both ids, the two pages can show different values.
- `workingShelfEnabled` is gone from `ThreadsFilterStore`. Nothing ever set it.

## Decisions

- **The order of active threads is unchanged.** The footer of "Working section" says it orders them by when each last came back. React
  Native does that. `Beta10RealPhoneFixesTest.bug3` forbids it on Android, because activity then moves threads around. The switch is on by
  default, so changing it would reorder every list. The owner can pick one: keep the order and change the footer, or change the order.
- **What "Working section" changes on a GOAT 2 host today.** Running threads go to Priority first, so the shelf holds work that a thread on
  another machine delegated to this one. The host has no command to move active threads (`activeReorderSupported` is false), so Move up
  and Move down do not appear for them there.
- The swipe on a thread of another machine keeps Stop and Read. Archive and Delete are in the long-press menu.

## Verification

Linux, a private JDK 17 (Temurin 17.0.21.1), preview debug, without the generated Rust bindings.

- **Before the fix**, on the base commit: 12 of the 14 tests written first failed on the behaviour above. The other two are guards and
  pass on both. Four tests were added and one was rewritten after that. With the settings read taken out, the four tests of the two
  switches fail.
- **After the fix:** `Beta24ThreadListInboxTest` 18 of 18.
- Full suite on `833482f297`: 3,786 unit tests, 0 failures, 13 skipped. 641 Compose tests, 0 failures, 1 skipped.
- `check-native-mobile-ratchets.ts --android` 0 / 0 / 0. `check-discipline.ts` 0 findings.
- Nine tests in `InboxCardInteractionTest`, `Beta16BotsThreadsListTest` and `Beta21IntegratorWiringTest` fail in some filtered runs that
  share one JVM. The base commit does the same: 1 failure in one run, those 9 in the next. The full run gives these classes their own JVM.
- NOT RUN: an emulator or a device, a host with a second machine behind it, the dev and production variants.
- Independent review (Claude Sonnet 5.6, high) of `f61b709e71`: PASS, no P0 or P1, three P2 and four P3. It read the code and ran no tests.
  `0eba93dfa6` and `833482f297` came after it and were not reviewed independently. They fix two of the P2 (Stop on a held child thread, the
  jump when the preview text matches too), the restart test and a comment, drop a second check before a remote delete or archive, and show
  the Inbox dismiss action as text.

## Open

- P2: with two paired computers that both reach the same machine, the menu and the request can each pick a different one. Archive and
  Delete can then be offered and refused, or hidden although one of the two could do it.
- P3: a bot thread the bots fold still holds can be offered as a parent while the list hides its row.
