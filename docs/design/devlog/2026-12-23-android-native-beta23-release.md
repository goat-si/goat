# Android native Beta .23: eight slices, SN-R1, Wave 23-R R1 and the release

Branch `pr/android-native-beta23`, based on `pr/android-native-beta22` (#7048). It joins eight leaf branches, the Rust fix that
protects saved thread pages, and Wave 23-R R1.

## Branches

| Slice | Commit | Content |
|---|---|---|
| SN-R1 | 60ba9b49d1 | Streamed text no longer replaces a saved thread page |
| Wave 23-R R1 | 7d8f835b9b | Link-time optimization of the phone library, Codex directives and Insight blocks in Rust |
| a1 | 32f9f79ad5 | Nested lists, tasks, alerts, inline math, Mermaid |
| a2 | 13a8929ae0 | Bot chat previews, folded replies, camera permission, Live Voice audio focus |
| a3 | 69f4b05aee | Pull request actions, Decisions, Settings loading and translations |
| a4 | bc838ec8a6 | Less work for the hidden thread list, saved messages of a removed computer |
| a5 | 5c1726b61a | Prompt links, durable shares, relayed terminals, push taps |
| a6 | 281b7d8bad | Message bubbles as Markdown, translated notices |
| a7 | 267dd68366 | Edit, Fork and switching versions of a user message |
| a8 | e79b988425 | Top of the Threads tab, folds for child threads and bots |

## Resolved between the branches

- **a1 and a6, lists in a user message.** List items hold blocks now. The bubble draws them with the marker column of the shared
  renderer (`RichListLayout`), so nested items, tasks and numbers stay. A code block inside a list counts as code of the message: a
  chart or page somebody pasted is not run, as outside a list.
- **a4 and a6, the notice for a saved message.** Both added a sentence and a way to clear it. The thread shows the client's sentence,
  which both ways recognise.
- **a2 and Beta .22, a covered bot chat.** `LiveGoatBotRelay.follow` uses `subscribeForScreen` for a bot on a paired computer, so the
  chat is also remembered while that computer is offline. A bot behind a Hub keeps the recovery of a2.
- **a6 and a7, the footer of a user message.** Edit, Fork and the version switch show once the message is no longer pending.
- **a8 and iOS L8, the bots fold.** Coding work a bot launched is already in the Android fold, because it reads every thread.
  `codingWorkABotLaunchedIsInTheFoldAndNowhereElse` keeps it that way.

## Found on the way

- **A waiting message showed twice** (known issue of Beta .22). The `input.accepted` line makes a feed item, and the computer's queue
  makes a row with the same input id. `suppressEchoedOutboxItems` compares neither, because it skips queued entries on purpose.
  `ThreadFeedSourceResolver` now leaves the feed item out while the message waits, which is the rule of web `projectThread.ts:8`. A
  steer keeps its place between the replies. `aMessageThatWaitsForTheRunningTurnShowsOnce` failed before the fix.
- **Seven new Compose test classes shared one JVM.** They depend on Compose's shared frame clock, and the bot tests failed after other
  classes. They are now in the list of classes that get a JVM of their own.
- **Tests with a JVM of their own did not get the JVM arguments of the normal ones.** Robolectric could not close a file from a content
  provider there, so three tests about copied files failed. `app/build.gradle.kts` now passes the arguments on.

- **A copied file could outlive its draft.** `p180_newTaskFilesAreCopiedIntoTheApp` failed once in CI, in the dev variant. a4 removes the
  waiting drafts of a removed computer on another thread. When that falls between the copy of a file and the watcher's next look, the
  watcher never sees the draft with the file. The copy then stayed until a start at least a day later. `NewTaskAttachmentCopies` now
  remembers its copies. `aDraftRemovedBeforeItsCopyWasNoticedLeavesNoFile` failed before the fix. The fix came after the release, so the
  published APKs do not have it.
- **A shared file could be deleted while a task or a waiting share still used it.** `aShareWaitsOnDiskWithItsFilesUntilItIsUsed` failed
  once in CI, in the production variant. After `IncomingShareIntentInbox` gave a share its copied file, it looked again whether the share
  still waited, and deleted the file if not. A task that took the share in between lost its file. The inbox now deletes a copy only when no
  share received it, and `discard` reads the files and drops the share in one step.
  `aTaskThatTakesAShareAsItsCopyLandsKeepsTheFile` failed before the fix. The published APKs do not have this fix either.

## Proofs (observed 2026-12-23)

- JDK 17 with the generated Rust bindings, on 2d93ef9893: preview 3,775 unit and 633 Compose tests, production 3,775 unit and 631 Compose
  tests. 0 failed. 13 unit tests and 1 Compose test skipped in each variant. The commit after it changes only the
  list of classes with a JVM of their own.
- The tasks CI runs, without the bindings, on 3b7edde318: 3,768 unit tests in each of preview, dev and production, and 641, 639 and 639
  Compose tests. 0 failed, 13 unit tests and 1 Compose test skipped in each.
- The same tasks with the shared file fix: 3,768 unit tests in each variant, and 642, 640 and 640 Compose tests. 0 failed, the same
  tests skipped. Preview needed one forced full compile first, because its incremental state was left from the build with bindings.
- Independent review of cd2918d587: passed in round 1 with no P0, P1 or P2. It read the code and ran nothing. The commits after it were
  not part of it: the JVM argument fix, the two copied file fixes, a test change from #7048, this file and the merges of `goat2`.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- `goat2` holds #7048 as one squashed commit now. Its tree equals the merge of the #7048 head and the parent of that commit, so it was
  merged with this branch's content kept. No file under `apps/mobile-android` changed in these merges.

## Release

`goat2-native-android-v0.1.0-beta.20261223.23`, published on 2026-12-22 19:02 UTC, before the pull request was opened, as the coordinator
asked. Built from 5fb707c076, version code 29966095, the same signing key as Beta .22.

| APK | Beta .22 | Beta .23 | Rust library before | Rust library now |
|---|---|---|---|---|
| arm64-v8a | 57.3 MB | 53.3 MB (-6.9%) | 39.8 MB | 34.6 MB (-13.2%) |
| armeabi-v7a | 42.2 MB | 42.6 MB (+0.9%) | 24.8 MB | 23.8 MB (-3.8%) |
| x86_64 | 61.3 MB | 59.2 MB (-3.5%) | 43.8 MB | 40.3 MB (-7.9%) |
| x86 | 64.5 MB | 62.6 MB (-2.9%) | 47.1 MB | 43.9 MB (-6.8%) |

- The APKs and their libraries are aligned for 16 KB pages, and all 12 functions of the terminal library are in each APK.
- The files were downloaded again after publishing and match the local builds.
- On the emulator (Android 15) the x86_64 APK updated Beta .22 and started cold and warm without a crash.
- The four libraries took 36 minutes to build with link-time optimization.
- There is no Firebase configuration in the APKs, so push notifications do not work in this build.

NOT RUN: a paired check of the new screens on the emulator. Phone Use paused it (`control_paused`, `sidecar_transition`, then
`device_paused`), and only a person can resume it. The screenshots in the pull request are rendered headless.
NOT RUN: pairing the signed APKs, a real voice call, real channel accounts, a physical phone.

## Open

From the review, all P3:

- A quote with several paragraphs inside a list of a user message shows them as one (`RichMarkdownBlockText.kt`, blocks are joined with one
  line break).
- A queued message sent with `interrupt` counts as a steer and can still show twice until its turn starts.
- When a Hub is removed and its waiting message moves to another way, the "saved" notice goes away early. The message's row stays.
- File copies of a removed computer stay on disk until the 30-day sweep, and that sweep can delete a copy a message still waits with.
- Codex directives and Insight blocks are parsed in Rust, but Android does not draw them yet. React Native does.

For Beta .24: editing messages in threads on another computer needs `remoteConversationBranching` from #7061.
