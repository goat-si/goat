# iOS Build 26: central integration

Date: 2026-12-23
Branch `pr/ios-native-tf26-build26`, from `goat2` at `2bbf04d3eb` (with #7057 sealed push and #7101 slow network rules and safe links). `goat2` at `0fa9f176f8` was merged later for #7112, the core's side of the I11 artifact page. #7118 is not in it. No PR and no TestFlight upload from here: the shipping lane builds the Rust core, runs the release checks, uploads and opens the PR.

## Merged

Seven tips carry all 13 lanes. Each is one merge commit.

| Tip | Lanes | Commit |
|---|---|---|
| `goat2_ios_b26_x1_gpt_live_webrtc` | X1 | `9bac963bbe` |
| `goat2_ios_b26_i1_files_review` | I1 | `6757000768` |
| `goat2_ios_b26_i5_newtask_list_inbox` | I5 | `4157e15ea2` |
| `goat2_ios_b26_i6_projects_routines_memory` | I6 | `c9f97a4c0d` |
| `goat2_ios_b26_i10_bot_thinking_hang` | I7, I10 | `63563fd8c4` |
| `goat2_ios_b26_i11_artifact_html_1mib` | I3, I11 | `9017bb9dce` |
| `goat2_ios_b26_i12_scroll_up_pagination` | I2, I4, I8, I9, I12 | `59f6fc1705` |

- `Localizable.xcstrings` was the only text conflict. It was merged key by key with three versions: 1,115 keys of `goat2` and 624 new ones make 1,739, all in nine languages. One more came with the review fixes. No key was lost and no value differs from the tip it came from.
- Every line that `goat2` added to an iOS file since the oldest lane started is still there, and none that it removed came back. That includes #7057.
- `Package.swift` is unchanged. GPT Live uses the system web view, with no WebRTC package.

## Wired here

- **Issues open as a page.** `GoatRoute.issueDetail` had no caller. Conversations, file and page previews, the terminal, bot chats, artifacts, full-screen MCP apps, and pull request and issue text now use it. A sheet remains where the phone has no project for the issue, such as a computer behind another one. The route also carries the thread, because a computer behind another one reads an issue through it.
- **One opener for the rest.** A link that a screen has no answer for goes to `goatOpenWebLink` and from there to the browser. Mail and system links stay with the system. "Open pull request links in app" now also counts in bot chats, file previews, and pull request and issue text.
- **Links into the app.** `resolveOpenURL` accepts the `goat2://`, `goat://` and `thread:` links that the shared classifier allows (#7101). They open inside this app, because a development build registers another scheme and the system would pass them to another GOAT app. Links that pair, sign in, approve, delete the account or prepare a push stay blocked and never reach the system. A link without a page here shows an alert. Builds without the core use the same rules in `MarkdownAppLinkFallback.swift`, tested with the cases of the Rust tests.
- **Mentions of a thread on another computer** open there directly when this phone is paired with it and knows the thread.
- **Save as artifact** on charts, live visuals and diagrams of a conversation (`i3-rp02-fence-hook.patch`, placed by hand because I4 had changed the same lines).
- **Date operators.** The source test reads all of `Sources` and `Extensions`. It found no `Date` comparison with `<=` or `>=`. Seven lines compare numbers that have a date's name and are listed in the test. The 1,724 built objects contain no reference to either operator.
- Build number 26.

## Found while testing

The full suite ran many times while other work kept this Mac busy. That brought up three faults in the app and one weak test.

- **Leaving a bot chat could freeze the app.** Swift ends a stream under the reader's task lock. `LiveBotChatFeed` then waited for its own lock, while a page being delivered held that lock and waited for the task lock. One side was the main thread. It came with I10. `testARefreshDuringAReadDoesNotKeepAnOldPage` stopped in 3 of 70 runs of its class with five parallel copies, and passed 150 of 150 after the fix. The work of a bot (`LiveBotWorkBroker`) and the live output of a tool (`LiveToolOutputRouter`) had the same trap from earlier builds. The end of these streams is now handled on a queue of its own (`StreamEnd`). `Build26StreamCancelTests` races leaving against writing for all three, and each case failed on the old code. The other streams that take a lock when they end do not hold it while they write.
- **A feed that ends could be asked for again at once.** `ensureThreadSubscribed` read whether a retry waits before it took the subscription lock. A page load could read it between the feed being forgotten and its retry being noted, and then skipped the wait that I9 added. It now reads it under the lock. `testARefreshDoesNotSubscribeWhileARetryWaits` failed in 29 of 160 runs in four parallel copies before the change, and in 0 of 400 after it.
- **A saved draft could be missed when its thread opens.** The composer read the drafts first and listened for them second. This is older than Build 26. With the file made to load between the two, `testP16ComposerDraftStore...` failed 5 of 5 times in the old order and passed 5 of 5 in the new one.
- `testS1P0_2_RemoteHubSecondaryTab...` read a growing request log twice. It now reads it once and looks only at the two calls it is about.

## Review

C-Gate by Claude Opus 5.6 at high effort, two rounds, both PASS with no P0 or P1.

Round 1 on `733538f488` covered the merges, the hooks, the 13 leaf commits made after their lane reviews, and the calls behind `canImport(GoatClientCore)` against the exports of the FFI crate. It also ran 196,170 generated links through the Rust classifier, the Swift copy and the deep link parser. None reached pairing, sign-in, account deletion or a prepared push. Four P3, all fixed:

- A link to the open thread opened a second page of it, or did nothing under a sheet. It now opens the way a mention does.
- Artifact, decision and handoff links were drawn as links and did nothing. An artifact opens its viewer, the other two open the Inbox, and any other link without a page shows an alert.
- The date scan missed a comparison written directly inside a call, such as `precondition(startedAt <= limit)`.
- Without the core, a thread id of ten or more digits was read as a line number.

Round 2 on `ff1079e45e` covered these fixes, the subscription lock with its seven callers, and the core's artifact page against the app's side. One P3, fixed: a link that names a computer by a name two computers share opened the first one. It now asks. This fix, the draft fix and the fix of the freeze were made after round 2 and were not reviewed. Neither round found the freeze.

## Verification

On the final code, on the integration Mac (Xcode 27.0, Swift 6.4):

- `swift build --build-tests`: 0 errors, 0 warnings.
- `swift test`, twice in a row: 5,905 XCTest, 87 skipped, 0 failures, and 871 Swift Testing tests, 0 failures. The merge alone, before the hooks, ran 5,891 and 871 with 0 failures.
- `GOAT2Native` and `GOAT2NativeWidgets` Debug Simulator builds: succeeded, 0 warnings.
- `ios-swift-file-lines-over-800` 0 / 0, `check-discipline` 0 findings.
- All 153 names the app takes from the Rust core existed in the client crates at `2bbf04d3eb`.

NOT RUN: a build with the Rust core linked. This Mac has no iOS Rust targets, so code behind `canImport(GoatClientCore)` was compared by reading only.
NOT RUN: the app on a booted Simulator or a phone, a live host, a relay, and screenshots. The link hooks were tested through the real view modifiers with a scripted computer.
NOT RUN: the full `check:ratchets`, which needs `node_modules`. Only the iOS ratchet ran.
NOT RUN: Release build, archive, signing and TestFlight, which belong to the shipping lane.
