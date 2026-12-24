# Android Beta .23: prompt links, shares, relayed terminals, push taps and dock

## Goal

- A cold `goat2://new` link waits for the computers that may hold its project, and is used up only by an answer.
- A share survives the app being killed, and is visible while another draft is open.
- A queued message keeps its files. SVG, BMP, TIFF and AVIF can be sent.
- A terminal on a computer behind a Hub comes back by itself after an outage.
- A tapped push opens the thread on the paired computer.
- The dock is solid, the terminal menu says "Line wrap", the Terminals chip grows with the text size, and Hangul typed in
  the Threads search stays whole.

## Baseline & Audit Evidence

Base: `336e49edc6` (`pr/android-native-beta22`). Read from code at that commit, paths under
`apps/mobile-android/app/src/main/java/si/goat/mobile/`.

| Id | Cause |
|---|---|
| E2E-01 | The catalog knew only connected and offline (`core/auth/LiveNewTaskAndHistoryCalls.kt:102-106`), and the link was marked handled before it was resolved (`features/threads/newtask/NewTaskProjectScreen.kt:284-285`). |
| E2E-02 | The live catalog dropped `repositoryKey` (`core/auth/LiveNewTaskAndHistoryCalls.kt:115-117`). |
| E2E-06 | `IncomingShareIntentInbox` was memory only, and nothing showed a share that waited behind an open draft. |
| E2E-15 | The Hub ends a relayed terminal's subscription with an `error` frame, code `remote_unreachable` (`crates/goat2-host-ws/src/ws/remote_panel/stream/panel_stream.rs`). The phone handled that code only for threads. |
| E2E-17 | A push names its computer by the Pen node id that signed it. Routes use the id from pairing. |
| E2E-26 | `LiveAttachmentUpload` refused every image type but six. The host takes four types as images and everything else as a file. |
| E2E-27 | A message was marked queued while the copy of its files was still running. |
| UX-11 | The search field was bound to a query that returns through a flow. A late value replaced the text and ended the syllable being composed. |

## Decisions

- A computer is `CONNECTING` for its first dial, `RECONNECTING` after one failure and `OFFLINE` after two. A link waits
  only for the first two, so a computer that is switched off cannot hold it. With more than two paired computers only the
  selected one is dialed by itself, and the others stay `OFFLINE`.
- With no computer connected, a link says so and stays. It opens when one connects.
- Shared files are copied into the folder new-task copies already use, so the existing clean-up covers them.
- A file that cannot be read is named and the message is not queued. An offline message in an existing thread also waits for
  its copies; there an unreadable file still fails at upload, as before.
- A share that Android delivers again (restored activity, Recents) is skipped in `MainActivity`. Sharing the same thing twice
  on purpose gives two.
- Relayed terminals retry after 1 s, 2 s, 4 s and so on up to 30 s, and at once when the fleet reports the computer back.
  This is the rule relayed threads already follow (`core/transport/LiveRemoteThreadRecovery.kt`).
- Machine ids are mapped when a push arrives, when a link opens, and again for the opened page once the computer has
  connected, because a host's own id is only known from its hello.
- The dock is an opaque card, as in React Native. The strip beside and below it still shows the list, also as in React
  Native.
- A draft without a project is now listed in Threads, so a share that was opened but not given a project is not lost.

Wiring outside the lane's folders: `MainActivity`, `LiveAttachmentUpload`, `GoatFcmMessagingService`, five files in
`core/rpc`, `ThreadShareComposerIntake`, `GoatWorkspaceControls`, `ThreadsTabHeader`,
`features/library/projects/IncomingShare*` and the two backup rule files.

## Verification

Observed on Linux with JDK 17, preview debug variant.

- Before the fix, `Beta23NewTaskPushTerminalChromeTest`: 26 tests, 23 failed on the behaviour above. Tests that were
  corrected or added later were checked by removing the fix they cover: all six failed.
- After the fix: 30 of 30 passed.
- The related classes in one shared JVM: 100 failures with this change and the same 100 on the base commit. They come from
  Compose's shared frame clock (see `Beta22TestScreen`). The 14 classes they belong to pass with one JVM per class, 208 of 208.
- `node scripts/check-native-mobile-ratchets.ts --android`: 0 / 0 on all three. `node scripts/check-discipline.ts`: 0 findings.
- Changed test: `p108_onlyImagesTheHostTakesArePasted` used SVG as its refused type. It now uses an HTML file.
- The dock, chip and waiting-share card were rendered headless in Light and Dark and looked at.
- Independent review: PASS with no P0 or P1. Its three P2 findings on this change, one older P2 about offline messages in
  existing threads, and eight of its eleven P3 findings were fixed.
  A second look at those fixes: PASS, three new P3 findings, listed below.

## Open

- Text typed into a thread opened from a push, before its computer is known, stays under the old id when the page moves.
- A large shared file can be copied twice when it is opened as a task while the first copy still runs.
- A saved draft without a project is hidden while the Threads list is filtered by computer or project.
- Only thread, artifact and pull request links, and ids in a link's query, are mapped to the paired computer. Pushes use
  no others; a hand-made link such as `notes/<node id>/...` is not mapped (it was not before either).
- While a page opened from a link for an unknown computer stays open, the new-task catalog keeps being collected.
- Leaving a thread while an offline message still waits for its file copy cancels that send. The draft is kept.

NOT RUN: a real device or emulator, a real FCM push, a real Hub outage, the dev and production variants, a signed APK, and
the full Android suite.
