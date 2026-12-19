# Native Android thread screen (lane A3)

## Goal
The native Android thread screen (`apps/mobile-android`) matches the React Native app at `origin/goat2`
`apps/mobile/src/**` (Android variant) with zero UX difference: header, feed and composer. The owner rejected the
native thread screen for two things Android shared with iOS: an invented second bar of Diff / Files / Terminal / PRs
pills, and tool calls drawn as bordered cards instead of RN's folded work log. Look: the native iOS app's shapes through
lane A4's shared components (owner rule 2026-12-19), Android platform behaviour kept.

Three pull requests against `goat2_native_android_trunk`:
1. Feed, work-log folding, reply chrome, pending approval and question cards: `goat2_nt_android_a3_thread_feed`.
2. Header and Thread actions: `goat2_nt_android_a3_thread_header`.
3. Composer: `goat2_nt_android_a3_thread_composer`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2_native_android_trunk` 627b50bee6 (2026-12-19), later merged up to 866c382c38.
- Observed (read): `ui/features/thread/ThreadInteractiveCards.kt:213-313` drew each tool call as a bordered card;
  `ThreadDetailScreen.kt:213-221,393-438` drew the pill strip; `ThreadViewModel.kt:277-344` gated approvals behind a
  biometric prompt keyed on risk words.
- RN rules (read by the lane and cross-checked against the iOS lane's devlog
  `2026-12-19-ios-thread-feed-work-log.md`): `lib/threadActivityGroups.ts:57-161`, `lib/threadActivity.ts:638-1023,1553-1773`,
  `packages/client-runtime/src/work-log/presentation.ts:634-930`, `features/threads/PendingApprovalCard.tsx`,
  `PendingUserInputCard.tsx`, `PendingUserInputBody.tsx`, `ThreadDetailScreen.tsx:944-947,1785-1860`,
  `thread-feed/renderMessageEntry.tsx:527-683`, `thread-feed/assistantReader.ts:6-18`, `AssistantReader.tsx:25-93`,
  `threadContentPresentation.ts:17-67`, `ThreadFeed.tsx:714-754`.

## Decisions
- The brief said a question option tap submits at once (pass-2 U3-17). RN does the opposite: a tap edits the draft
  (`state/use-selected-thread-requests.ts:300-314`, `PendingUserInputBody.tsx:148-161`) and "Submit answers" sends
  (`PendingUserInputCard.tsx:230-236`). Built as RN.
- Biometric approval gate deleted: RN has no biometric step on thread approvals (only the QR approval flow,
  `features/qr-approval/biometricGate.ts`); a decision is sent only for a request still in the pending list, and a host
  refusal with reason `request_not_found` closes the card (`packages/client-runtime/src/state/threadRequests.ts:43-60`).
- "Read" is RN's full-screen reader, gated by `canReadResponse` (at least 800 characters, completed, run not failed).
- No live Android client exists on the trunk. Missing calls are interface methods implemented by the Preview client
  and returning `Unavailable` in the Unbound client.
- The scroll-to-end circle stays until lane 12G's floating working control lands (RN puts Scroll to end on that control).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_nt_android_a3_thread_feed | A3 | PR 1 feed | see PR head (2026-12-19) |
| goat2_nt_android_a3_thread_header | A3 | PR 2 header | in progress |
| goat2_nt_android_a3_thread_composer | A3 | PR 3 composer | in progress |

## Verification Proofs
- PR 1 at 4b8248f77a (trunk 3c84d376a0 merged), observed on the lane machine, serial Gradle runs (a parallel four-variant
  run ran the Kotlin compiler out of memory under load): testPreviewDebugUnitTest 1520 tests 0 failures 6 skipped,
  testPreviewReleaseUnitTest 1518/0/6, testDevDebugUnitTest 1520/0/6, testProductionDebugUnitTest 1520/0/6;
  check-discipline 0 findings. Independent review round 1 (codex gpt-6.1-terra xhigh): REQUEST-CHANGES, four P1 and one
  P2 (promoted queued steers, live label and failure tint, command-action counting, pending edit, joined copy text),
  all fixed red-first.
- NOT RUN: emulator or device checks; evidence is headless Robolectric.

## Open Gaps
1. Feed model fields for lane A12's artifact chips and rich renderers (N9-304, N6-201 A3 half) and GenUI rows R14-A10..12
   once A12 lands its renderer.
2. Question attachments (U3-18, N8-308) with lane A8's picker; answered-question summary row with history (N13-312).
3. Header (PR 2) and composer (PR 3) branches; composer context items for lane A6.
4. Floating working control and its sheets are lane 12G's; the scroll-to-end circle stays until then.

## 2026-12-20 B1 A06 feed recovery

The current base is stage 13 `c2a7bce15f`, including `e04c94bd3f`. RN references below use `262794c8b540`.
This update supersedes the earlier unbound-client description. The plan was to reconcile the #6558 live and
cutover contracts first, then use #6708's single overlay host and the shared renderer, and stack the header on this feed.

- N16-101 through N16-104. `ThreadPendingQuestionCard.kt` includes the chevron inside the collapse action.
  `ThreadFeedController.kt` permits dismissal with operate permission even after resumability is lost.
  `ThreadPendingRequestSlot.kt` uses A8's `QuestionAttachments` for each custom answer. Submission groups files by
  question and retains them after errors. See `apps/mobile/src/state/use-selected-thread-requests.ts:415-525`.
  Legacy request types remain for #6558. Live requests retain option values, descriptions and previews.
- N17-101. The same visible chip list drives the overlay and the 54 dp inset. Find uses projected message positions.
  See `apps/mobile/src/features/threads/floating-working-control.tsx:39-43,71-72`.
- N19-408 and N6-201. A single `RichMarkdownDocument` receives each complete reply with streaming state.
  The user bubble uses the same parser. Dynamic tool artifacts are deduplicated by run and version before folding.
  MCP app rows check the server and tool against the caller before requesting the renderer.
- Observed red on pending attachment identity (2), dismissal (1), history (1), fence syntax (2) and overlay
  coverage (1). The first rich result test lacked model fields and failed at compilation.
- Observed on `1d829c27e5` with `:app:testPreviewDebugUnitTest` filtered to thread, Wave11F, rich markdown,
  live request, cutover, Inbox and question attachment tests. 198 passed across 37 classes, zero failures or skips.
  This includes a touch at the chevron in the Wave11F Robolectric test. The initial compiler error using the
  numeric RPC error code as a string was corrected. Static checks use `git diff --check`.
- The host contract in `crates/goat2-contracts/src/subscribe/client_frame_thread_lifecycle.rs` has no
  attachment field on ResolveRequest. The real client has no upload capability for question files, and rejects
  attempted file delivery explicitly. A8 preview, keyed draft preservation and rejection paths are tested.
  The live bridge exposes numeric errors only. Closed-request reason mapping, live history paging, fork,
  and rich asset/session host reads still need transport support.
- NOT RUN: Full suites, contact sheets, emulator, device and host QA. Shared QA owns those checks.

## 2026-12-20 B1 A06 header recovery

- Stacked #6763 on #6749 at `9143bceb80` with a normal merge. The prior duplicate board experiment was put
  aside. Replaced the preview-only chrome lookup with a projection of the selected route, summary, thread
  detail and the #6708 board binding. Project and machine replace the model label. The split pane retains the
  environment selected with the thread. Header buttons require the corresponding route and workspace data.
- N17-102. `ThreadRouteHeader.kt` dispatches to the same #6708 Find and Board used by the overlays,
  history search and board host. The compact and split shell call sites supply the route identity.
- N17-103. Removed the second action bar. The split PR test opens the registered scoped sheet through the
  shell link entry. The list's PR control is A03's delivery at `c4e58e8c6d`.
- N18. The duplicate slug test failed when selecting another provider account. The picker now carries
  providerInstanceId from the actual option through selection, marking, keys and commit. Matches the client
  fields at `11c0366488`. The sample selection is limited to Preview.
- Observed at `0d0a3c008a` with filtered `:app:testPreviewDebugUnitTest` under the shared lock.
  91 tests across 14 classes, no failures or skips. Includes the Wave11F mount, model identity, thread header,
  pending requests, scoped pull requests, live projection and provider glyph tests. A read-only merge-tree
  calculation with `11c0366488` found no textual conflicts.
- NOT RUN: full gate, contact sheets including SplitThreadPullRequestsTest, emulator, live host, hosted CI.
  Shared QA should open a linked PR from the thread list in split view, dismiss the sheet, and verify one
  Thread actions menu, one populated Board and a Find jump after toggling a fold.

## 2026-12-20 B1 A06 and A10 integration

`goat2_b1_android_a06_genui` combines header `1e9d56bfcc` and the immutable A10
`goat2_nt_android_b1_genui_cards` at `f16e99b008`. The four-file integration is `9e776b02f5`.
The whole-message RichMarkdownDocument parses the source once with the streaming flag and A10's
nested-fold budget. The feed supplies RichContentScope and reuses A10's file path validation.

RN `262794c8b540` at `apps/mobile/src/features/threads/AssistantMarkdownContent.tsx:54-65` passes
link handlers into AssistantMarkdownBlocks. At `AssistantMarkdownBlocks.tsx:252-261` the file action
uses that link handler. Neither follow-up nor prefill is supplied for coding thread replies. Those
bindings belong to `features/goat-bot/GoatBotTimelineRow.tsx:160-161`. The thread callback for a file
checks route registration, machine, thread, relative path and drawability. Offline, read-only and streaming
replies disable host actions, including closed fences inside an unfinished reply.

Observed two ThreadRichScopeTest failures before wiring. With the final sources,
`:app:compilePreviewDebugKotlin :app:testPreviewDebugUnitTest` filtered to ThreadRichScope, ThreadFence,
ThreadLiveProjection, ThreadHeaderModel, Wave11FMount, GenUiCardInteractions, RichMarkdownGenUiBudget,
RichFeedFenceClosure, FenceOpenerVectors, InlineMathSetting and GenUiCardLogicAndBudget passed
54 tests across 11 classes with zero failures and skips. Gradle toolchain download was disabled.
A merge-tree calculation with `11c0366488` found no textual conflict. This does not exercise live transport.

NOT RUN: contact sheets, emulator, live host, full suites or CI. For shared QA exercise the 700 × 800 dp
question slot with both cards and the IME, dismiss a non-resumable request, check a rejected attached answer
retains the draft, follow a file and line on a second host, then place the ninth GenUI card after a nested fold.
