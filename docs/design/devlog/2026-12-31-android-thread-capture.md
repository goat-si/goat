# Android thread capture and report attachments

## Scope and plan

Base `bb7743ebc17a5aca5dfbb3517fb565afcf903f06`. The owner reported a crash when taking a screenshot
in an active chat and a file tile below a folded report. The image establishes the tile. No exception
trace came with the report.

| Boundary | Observation at the base | Verification |
|---|---|---|
| Host | `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/deliver_report.rs:196` delivers the report to the receiving agent. | Preserve files, history and agent access. |
| Core | `crates/goat2-client-core/src/internal_delivery.rs:450` classifies the frame. The parser returns reports and outside text. | Run the Rust client suite and exercise its Android bindings. |
| Clients | `apps/mobile-ios/Sources/Features/Threads/Detail/ThreadMessageComponents.swift:288` and `apps/web/src/components/chat/TimelineUserMessageRow.tsx:132` render the report alone. Android adds a separate strip in `ThreadInternalDeliveryViews.kt:141`. | Render an upload, a report and a delivered file in one Android test thread. |
| Platform | `apps/mobile-android/gradle/libs.versions.toml:4` selects Compose UI 1.7.6. The thread uses a reversed list and nested scrolling. | Exercise Android capture search and image requests separately during changes to the feed. Check normal rendering in both themes. |

GOAT 1 `bd37d35b333b06b79ef3de8c69716730300e1510` frames reports as text in
`apps/server/src/remoteReports/reportFrame.ts:80–87`. Ordinary attachments in
`apps/mobile/src/features/threads/ThreadFeed.tsx:1105` remain visible. That client's list at
lines 3089–3096 uses React Native, with no Compose capture implementation to lift.

## Audit and reproduction

- Local and remote reports enter the log as child inputs. The receiving agent still needs the files.
  User uploads and files attached to a final answer (`crates/goat2-host-kit/src/reply_files.rs:71–103`)
  use separate rows. Tool previews read image blocks in `Beta18TurnItemParsers.kt:119–156` and
  `ThreadToolImages.swift:139–154`. The only extra standalone strip found for reports was on Android.
- The Android app registers no screenshot callback or screenshot media observer. Camera launches,
  incoming shares and file viewers require their own actions. The pairing and secret windows set
  secure flags independently. The ordinary thread does not need a new permission.
- With the tests in `4b0ec0f1ca9` on the original app, Android 14 Robolectric exposed the report file
  and returned no second tile after a command folded. A diagnostic run caught the main-thread
  exception `LayoutNode should be attached to an owner` in Compose UI 1.7.6
  `ComposeScrollCaptureCallback.android.kt:169`. The retained callback drew a detached coordinator.
  Searching for capture targets before and after streaming updates passed in the same run.

## Implementation

- The first pass at `44c7c07d74f` removed the report strip. Review of `d8813b31d23` found that a
  person pasting the same report text could lose their own visible upload. The additional test failed
  on that build. At `89455760e02`, Android passes the files of a user row to the report card and
  leaves out those of the internal row. The Rust parser still recognizes both messages. The agent
  keeps the original files and no file types are blocked.
- Review of `5d72b0187ed` found a separate loss of blank-caption uploads in the flat input path.
  The photo assertion failed when the page only had an accepted input. In `1459487a68c`
  `LiveGoatCoreClientItemParser.kt:517` reads the files before dropping empty messages.
- The Compose 1.8.3 experiment in `d8813b31d23` passed the original tile test. The broader Compose
  suite then failed `Beta21BotsWiringTest.a19_pasteCommandAddsACopiedImageToTheDraft` (1 of 547).
  `d53a5223069` restores the original BOM, sheet API and license catalog.
- `ThreadFeedStabilityHelper.kt:69` at `d53a5223069` retains the last displayed rows for that list
  while Compose reports an active scroll capture. This keeps the nested scroll target attached
  across a command fold. The latest rows take effect at capture end. Searching for a target
  leaves the feed live. Navigation to a different thread gets its own list state.
- Review of `a01f5c43772` identified two additional cases. Both failed on that revision with the
  tests in `58b2aa4f58d`. Folding between search and start lost the very first tile. A provider
  echo replacing a person's accepted report hid their file.
- At `9c07249444d`, provider echoes of reports with attachments use the matching accepted input
  to distinguish a person's upload from a child report. At `0a0b3f95bf0`,
  `app/ScrollCaptureComposeView.kt:23–61` refreshes the Compose target at capture start on API 31+.
  If the region is gone, it completes the request with an empty rectangle. Embedded native views
  keep their callbacks. Earlier Android versions keep the original activity content setup.

## Checks

- `cargo test --locked -p goat2-client-core` passed 1,119 tests and
  `cargo test --locked -p goat2-host-kit --lib reply_files::tests` passed 3.
- Android `:app:testPreviewDebugUnitTest` with the host Rust library passed 27 focused cases on
  the code in `0a0b3f95bf0`. `Beta29ScrollComposerStabilityTest.kt` covers the missing target at
  start, two in-viewport tiles and one above the viewport during a pending fold, streaming searches,
  report visibility in both themes, user and child echoes and a photo without a caption.
- `node scripts/check-discipline.ts`, `pnpm check:parity`, `pnpm check:ratchets`,
  `node scripts/check-native-mobile-ratchets.ts --android` and
  `python3 scripts/check-layers.py --manifests` passed on the lane.
- NOT RUN: iOS and web runtime tests. Neither client changed.
- NOT RUN: physical Galaxy capture. Robolectric reproduces a scroll capture failure. The original
  device exception and whether a regular screenshot triggers it remain unconfirmed.

## 2027-01-01 follow-up

Review of `fe9548700b9` confirmed the command fold and echo fixes and identified another scroll
target outside the list. In the new approval scenario, resolving the request after the first tile
left the second callback without a result. The Compose suite also failed the hardware keyboard
focus assertion in `Beta18DevicePreviewTest.kt:626`. The same assertion failed in isolation.

At `d77f14cfbbd`, `ScrollCaptureComposeView.kt:56–72` checks the selected region before forwarding
each tile. When the region disappears, Compose gets its end callback and Android receives an empty
rectangle. `MainActivity.kt:281` reuses the content view when the screen changes. The keyboard
focus test and the native approval case passed. With the host Rust library the focused suite passed
26 tests after combining capture search with all 50 updates in the composing-text test.

Review of `58237dcd97a` found two boundaries that both failed with the tests in `e5ad58ea8ca`.
An approval with the same bounds as its predecessor lost the next tile. A user upload and a
child attachment both appeared internal when their provider echoes were on a separate page.

- `233dd0817d8` reconciles accepted user uploads in `ThreadPageMerge.kt:14–26` when the older page
  loads and on refresh. The original attachment ids remain available to the app for both sources.
  This regression uses the real Rust parser, so it runs with the other Rust list tests.
- `4cb788e8b53` ends the capture when the selected request leaves composition. The host is now
  in `designsystem/components/ScrollCaptureComposeView.kt`. The image callback can cancel a draw
  waiting for the next frame. The pending card remains free to reflect the latest decision.
- Observed 38 focused Android tests passing with Rust bindings, including both new cases.
  The existing capture harness has a file-scoped test line allowance for real Android surface
  setup, multi-tile checks and theme captures shared by the activity and thread components.

The review on `9b4a14fdaf6` found that the removal of a short approval also ended a capture of
the feed above it. The test in `3f9e7484e50` got an empty second rectangle while the original feed
bounds remained unchanged. The scoped modifier in `db97d720fd4` uses the removed view's window
bounds to distinguish a sibling from the captured region. All five tile scenarios passed in the
targeted `:app:testPreviewDebugUnitTest` run with the region check.

Review of `6b9827dd205` identified a sixth scenario. As the feed scrolls, an expanded command
can enter the viewport and become the preferred candidate for a new search. The existing capture
then returned an empty rectangle for a visible tile in `b6427abb1c5`. At `2322ac8bd2c`, a session
keeps the mounted region selected at start. Command output registers its scroll region alongside
the feed, approvals and questions. All six cases passed in the native graphics test
`Beta29ScrollComposerStabilityTest.longScreenshotHandlesFoldingCommandsAndResolvedApprovals`.

### Pending child questions and integration

The mobile audit on `a6f78368bdc` identified the outer list of child questions as a separate capture
target. The regression at `8e1d6886e28` verified the 534 px list height on a 411 × 891 dp screen at
2× density, then resolved eight requests after dispatch and before draw. The original callback
returned no result and threw `LayoutNode should be attached to an owner` at
`ComposeScrollCaptureCallback.android.kt:169`.

At `a961ae8ee82`, `ThreadPendingRequestSlot.kt:77–83` registers the list's own scroll state. Both
native capture tests passed with the host library. Removing the whole slot completes the pending
request once with an empty rectangle. The next capture returns a real tile with no exception.
The independent sibling feed case still receives its tiles. The two checks share the existing
activity harness, including the Android image surface, frame dispatch and exception handling.

Merge `6470b3121d4` incorporates `0bcbb62fd15c977de4e136cfb889cf93d3c2127c`. The only conflict
was the Android Rust test list. The 339 selectors equal the union of the two parents without
omissions or duplicates.
