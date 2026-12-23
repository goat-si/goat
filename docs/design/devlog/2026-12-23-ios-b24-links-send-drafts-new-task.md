# iOS Build 24: links, send, drafts and New Task

Base: `pr/ios-native-tf23-build23` at `40fefe7343`. Paths are relative to `apps/mobile-ios/`.

| Report | Cause | Fix |
|---|---|---|
| E2E-14 | A deep link opens a thread by its plain ID. Send, Stop and the other actions passed only that ID, and the live client sent it to the machine on screen. | `ThreadDetailViewModel.actionThreadID` adds the thread's own machine. Every action uses it. |
| E2E-05 | Before the first dial every machine reads as offline, so a cold `goat2://new` found no project. | `NewTaskContextSnapshot.isAwaitingMachines`: no machine was dialed yet, or a connected one sent no project list. The link waits, at most 15 s once nothing is connecting. |
| E2E-07 | An edit replaced the text of a queued New Task and kept its title. | `editedStartThreadPayload` derives the title again. |
| UX-04 | New Task wrote `[App: Safari; ref=…]`, which no client reads. | It writes `[@Safari](app:com.apple.Safari)` like the web app. Older messages with the marker also show `@Safari`. |
| E2E-18 | The open thread took over files from the stored draft and ignored text. A plain and a scoped thread ID also had two drafts. | The thread merges review comments. `ComposerDraftStore.key` gives one key per thread, and older drafts move when the file is read. |
| E2E-19 | The composer was cleared before the upload and the outbox entry was written after it. | `UploadingSendJournal` writes the message and copies of its files first. The next launch moves what is left to the outbox under the same request ID. |
| E2E-28 | The share sheet skipped files over the count or size limit without a word, and the app never showed its import warnings. | The share sheet says what stays behind and asks before sending. The draft shows the same notice. |
| Start from remote (P0) | `startFromOrigin` was sent only when on, and the host reads a missing value as on (`crates/goat2-host-worktree/src/worktree/prepare.rs:45`). | It is always sent. The switch starts at the machine's own setting, on when the phone has not read it. |

## Decisions

- The outbox entry is not written before the upload. A drain during a long upload would send the message a second time.
- A recovered message goes out as a follow-up, like any message that waited. The turn it was meant to steer may be over.
- Copies of files are deleted after 7 days, only when no queued message names them and every outbox could be read.
- "New thread" from a branch in the thread list now starts from the local branch, as its switch shows. The host used to take the remote one because the field was missing.

## Proof

- `Tests/GoatMobileiOSTests/Build24E2EDraftsLinksTests.swift`: 13 of the first 14 tests failed on the unchanged sources. The three tests for Start from remote and moved drafts failed with their fixes taken out. All 25 pass now.
- `swift build --build-tests -Xswiftc -warnings-as-errors` and the full `swift test` pass.
- The `GOAT2Native` simulator build and a separate simulator build of `GOAT2NativeShareExtension` succeed.

## Open

- After a failed upload the message goes back to the composer. If the app is killed within about 200 ms of that, before the draft is saved, it is lost.
- The header menu and workspace media of a deep-linked thread still load with its plain ID (`ThreadChromeViewModel.swift:73`, `ThreadFeedScrollView.swift:286`).
- No app embeds the share extension yet (`project.yml:61-71`, waiting for App IDs, the App Group and profiles). Until it does, nobody sees the notice in the share sheet.
- NOT RUN: a real share sheet, a real kill during an upload and two real machines. The tests use a fake bridge, and the share extension's own code is checked by reading its source.
- `ThreadWorkspaceRecoveryBanner.swift` still sends a plain thread ID when it reads or restores a worktree.

## Review

Independent review of `1dae0cc848`: VERDICT: PASS, no P0 or P1, 5 P2 and 6 P3. The follow-up commit fixes three of the P2: a comment added while /compact runs, two old drafts of one thread, and a comment added while a queued message is edited. That commit passed the full test run and was not reviewed again.
