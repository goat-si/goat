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
(filled per PR head)

## Open Gaps
(filled per PR)
