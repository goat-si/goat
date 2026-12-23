# Android native Beta .25: eleven lanes, their joins, and the release

Branch `pr/android-native-beta25`, based on `goat2` at e4b263fa05, later merged with `goat2` up to 5c57685323 (#7112, #7118 and #7123 included).

## Branches

| Merged tip | Lanes |
|---|---|
| 7f8b977603 | A4 terminal, live view and artifacts, A2 thread detail, A9 HTML artifacts up to 1 MiB |
| 02ec9f565e | A2, A7 running threads that hung on Thinking, A10 scrolling up to the first message |
| c9fbe7c0ee | X1 GPT Live over WebRTC |
| db3cf4af1f | A1 New Task |
| a140e7c6b5 | A3 files, Git, pull requests, Media Studio |
| e75e95e3bf | A5 settings, memory, routines |
| e4f8e7b1db | A6 bots, connectors, Inbox, and A8 bot chats that hung on Thinking |

Each lane has its own entry, `2026-12-23-android-b25-*.md`.

**How the history was joined.** `goat2` holds Beta .24 (#7087) as one squashed commit. A clean merge of a609bec603 with the parent of #7087 gives
exactly the tree of #7087, so a609bec603 was recorded as merged with the content of `goat2`. The seven tips then merged with one conflict, two
imports in `InboxHandoffBody.kt`.

## Joined between the lanes

- **Bot chats through the client of the app.** `CutoverGatedGoatCoreClientDelegates.goatBotFull` did not pass seven calls on, so pull to refresh,
  renaming, typed answers, read marks, the saved copy and files ended in the defaults of the interface.
- **One hold per bot chat page** on the live updates of its thread (R2 of lane A7).
- **A reply shows once.** A7 keeps an empty row for the answer being written, and Bot Chat draws a `streaming-<thread>` row. Three faults came up:
  - The real end of a run kept the mark of a guessed one, so late text woke a finished bot chat.
  - After a reconnect a page could bring the finished reply while the old partial text still showed.
  - With two answers in one turn, a page that had neither hid the first.
- **Pull request links** carry their host. `openPullRequestRoute` asks for the place in the address once, and a link into the pull request that is
  already open only moves there. Review drafts leave the host out of their key, because a link names it and a list may not.
- **One router for links in what bots write.** `RoutedMarkdown` uses `RichContentScope.onOpenWebLink`. The context wrapper and the second parser are gone.
- **Pairing and Git confirmation** no longer open from MCP app cards, a person's own bot messages, pull requests, notes and terminals.
- **Save as artifact** on charts and live visuals in replies (`a4-rp02-fence-hook.patch`).
- `Beta25LiveVoiceWebRTCTest` and `Beta25IntegrationWiringTest` run in a JVM of their own. No WebRTC library was added.

## Review

Independent review (claude-opus-5-6, high), two rounds. Round 1 of 7e13328edc: PASS, three P2 and three P3. Two P2 and two P3 were fixed. Round 2 of
ff06a2bb5b: PASS, one new P2, fixed in fb54d30aea. No reviewer has read fb54d30aea or the merges of `goat2` after it. The reviewer read code and ran
nothing. It did not read the diffs of c3c461b651, 4221b285a6, bbaa27e658, bd88b6fedd and 9f206d1672, which their own lanes had reviewed. The saved
scripts in f6199f8624 have had no review.

## Proofs (observed 2026-12-23)

- JDK 17, the tasks CI runs, with stub bindings, on 3070647e36: preview 4,453 unit and 677 Compose tests, dev and production 4,453 and 675.
  0 failed, 13 unit tests and 1 Compose test skipped in each.
- Red first: 11 tests failed on the merged tree before the joins, 4 more before the fixes from the review, and 1 before the last fix. Without the
  `isEndGuessed` change `r7_lateTextDoesNotWakeARunWhoseEndIsOnThePage` fails.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- The release and the Dev cutover app compile with the real bindings (`uniffiDirect`).
- A first run with two variants compiling in one Gradle process ran out of heap at 6 GB. The variants run one after the other with 8 GB.

## Release

`goat2-native-android-v0.1.0-beta.20261223.25`, published on 2026-12-23 09:47 UTC, before the pull request was opened, as the coordinator asked.
Built from 3070647e36, version code 29966964, the same signing key as Beta .24.

| APK | Beta .24 | Beta .25 | Rust library before | Rust library now |
|---|---|---|---|---|
| arm64-v8a | 53.6 MB | 54.6 MB (+1.9%) | 34.58 MB | 34.86 MB |
| armeabi-v7a | 42.8 MB | 43.8 MB (+2.2%) | 23.86 MB | 24.07 MB |
| x86_64 | 59.4 MB | 60.5 MB (+1.8%) | 40.35 MB | 40.68 MB |
| x86 | 62.9 MB | 64.0 MB (+1.8%) | 43.94 MB | 44.31 MB |

- The Rust libraries were built from the crates at 10a8809b48. 3070647e36 has the same crates. #7129 came to `goat2` later and is not in them.
- Each APK has all 14 functions of the terminal library (12 before). APKs and libraries are aligned for 16 KB pages.
- The files were downloaded again before publishing and match the local builds.
- On `goat-dev` (Android 15) the x86_64 APK updated Beta .24 and kept the color scheme and theme. A cold start took 0.58 s. All four tabs, Pull requests,
  Usage and Settings opened through Phone Use. No crash.
- A Dev cutover debug build of the same code was paired with a scratch host. A thread left during a turn showed the finished answer once on return, and
  a bot chat marked the message read and showed its reply once.
- AS-01 stays open. No `google-services.json` was found on the build machine, so this build has no push. The release notes say so.

NOT RUN: pairing the signed APKs with a computer, the secret flows of #7095 on a device, a change of network, a real ChatGPT or OpenAI call, real connector accounts, a physical phone, and the unit suites with the
real bindings.

## After the release

`goat2` was merged once more before the pull request, with #7095 (secret requests and pasted keys). The published APKs do not have it. Three files
conflicted, and both sides are kept:

- A message shows its review cards and the names of its secrets.
- The editor of a waiting message looks for keys in the words the field shows, then adds the references again.
  `aWaitingMessageKeepsItsMentionAndItsKeysWhenItIsEdited` covers it.
- **Changed behavior.** Lane A6 let a person type a secret in the bot chat. #7095 allows that only in the thread, where the route and the address are
  checked. A secret request in a bot chat now opens the thread.

No independent reviewer has read this merge.

Proofs on 2e7d9c295b:

- The same test tasks: preview 4,551 unit and 678 Compose tests, dev and production 4,551 and 676. 0 failed, 14 skipped in each.
- On `goat-dev`, a Dev cutover debug build paired with a scratch host. A thread was left and opened again through its link while its turn ran. It
  showed the thinking, the tool call and the answer being written, and the finished answer once.

**A test that failed once in CI.** `bo06_aChatGptCallRunsInTheHiddenWebView` counted a microphone recorder in a WebRTC call, in the production variant
only. The recorder belonged to the test before it. That test asked dictation to stop and cancelled its scope before the stop had a thread to run on, so
the recorder went on reading. With the thread pool filled for 300 ms the old test failed at the same line and the new one passed (one run each). The new one
also passed 10 of 10 runs in the production variant with all 16 cores busy. The tests of
this class now end only when their recorders are released. The app never cancels that scope, so no app code changed.

## Open

- A minimized call on a computer that offers only local speech stops hearing its replies, because leaving the thread ends its subscription.
- `openInboxHandoff` still uses the default of its interface, which works but loses the computer's error code.
- The guard in notes and terminals and the kept mark in `LiveThreadOlderPages` have no test of their own.
- The limits each lane lists in its own entry.
