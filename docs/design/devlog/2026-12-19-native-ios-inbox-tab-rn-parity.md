# 2026-12-19 · Native iOS Inbox tab matches RN (TICKET-04, pass-2 U2 Inbox rows, U1-31)

Lane S4 (branch `goat2_nt_ios_s4_inbox_tab`, base `goat2_native_ios_trunk`). RN truth: `apps/mobile/src/features/workspace/InboxTabScreen.tsx` and the cards it renders.

## What changed

- Model: `InboxPriorityBucket` and the Running / Unread Done / Snoozed buckets are gone. `InboxDecisionKind` is RN's five kinds (approval, user input, decision, handoff, secret) with their payloads in `Protocols/GoatCoreInboxModels.swift`. `WorkspaceSnapshot.needsYouCount` counts requests routed to the person. `InboxDecisionAction.approveForSession` added (RN acceptForSession).
- Client contract: `snoozeInboxItem`, `unsnoozeInboxItem`, `markInboxItemRead`, `markAllInboxRead` removed from `GoatCoreClientProtocol` and every conformer (no RN counterpart).
- Tab: kind pills All / Approvals / Questions / Decisions / Handoffs / Secrets with counts, shown when there is more than one request or machine (`:740-771,898-957`); per-machine group cards; single-open accordion (`:584-591`); Allow once / Allow session / Decline staged 3.5 s with Approved · Undo / Declined · Undo, next-row auto-expand and flush when the tab is hidden (`:475-582`); Focus view counting the whole queue; count line and Grouped / Focus only when non-empty; empty "Nothing needs you" (`:813-827`).
- Expanded bodies for each kind: approval detail and options, questions with per-request drafts and Submit answers, durable decision (`DecisionDurableCard.tsx`), secret request form with secure fields and Save securely validation (`SecretRequestCard.tsx`), pending handoff with Review request / Decline / Cancel request (`HumanHandoffCard.tsx`).
- Deleted: Snooze, Unsnooze, Mark read, Mark all read, Approve / Deny labels, Reviews / Updates kinds, bucket pills, the Face ID step on inbox approvals (U2-26), the local Decision History sheet, pull to refresh.
- Navigation (#6525): the clock pushes `SettingsDecisionInbox` once that screen is registered (U1-31). Hook: `WorkspaceViewModel.resolveDecision` gates every approving action behind the biometric check.

## Missing client data and calls (for the FFI owners)

answerUserInput per question (`InboxTabScreen.tsx:1192,1541`), answerSecretRequest (`SecretRequestCard.tsx:106`), respondHandoff (`HumanHandoffCard.tsx:337,432,440`), per-ref inbox read errors for the unreachable banner (`InboxTabScreen.tsx:611,1003-1058`), unlisted approvals (`inboxBadge.ts:32`), canOperateThread / paused, fleet machine selection with All (TICKET-06). The decision list call for `SettingsDecisionInbox` (see Pass 4).

## Verification

`swift build -Xswiftc -warnings-as-errors` exit 0; `swift test` 650 tests, 0 failures on the trunk merge efdd856e02; red-first `InboxTabParityTests` (14 tests / 61 failures on the stub); `InboxTabWiringTests`, `InboxTabNavigationTests`, `InboxReviewRoundOneTests` (the Allow session biometric test failed before the hook); `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` 0 findings. Plan audit two rounds; code review two rounds on gpt-6.1-terra xhigh (FAIL, FAIL; masking rebuttal accepted); remaining P1/P2 fixed after round 2 with InboxReviewRoundTwoTests, not re-reviewed under the two-round cap. Lane S7 also adds approveForSession and answerDecision(decisionID:answers:); the coordinator settles which pull request carries approveForSession.

NOT RUN: simulator capture through Phone Use (evidence is headless renders in the iOS Simulator test runner; gesture states are set through view-model state); host round trips for the missing calls above.

## Pass 4 (parity audit of #6544 at 4b7e4bbb7b)

- U1-31 / U2-27: the app registers `SettingsDecisionInbox` → `DecisionHistoryScreenView` (lane 12E, #6528) in `GoatAppDestinations.swift`; the clock shows only when the route can open. The shipping `ClientDecisionHistoryService` takes its machines from the loaded workspace (RN uses saved connections, `SettingsDecisionInboxRouteScreen.tsx:62-71`) and forwards the list call to a client that conforms to `DecisionHistoryClientCalls`, failing closed otherwise. While the workspace loads the route waits, and a failed load shows the error with Retry, so a host outage never reads as "no paired machines". Pair machine shows only when Add Environment is registered.
- P4S3-06/07/08: Submit answers, Save securely and the handoff actions show only when their client calls exist; none exists yet, so those bodies show the request read-only.
- P4S3-09: `InboxDecisionItem` carries can-operate and paused; controls and the "this connection cannot answer" copy follow RN.
- U2-23: the empty-machine pill is hidden until Add Environment is registered (no pairing-sheet stand-in).
- Missing client calls (FFI owners): `decisionHistoryItems` (RN `serverEnvironment.decisionItems`), `answerDecision(decisionID:answers:)` from lane S7, answerSecretRequest, respondHandoff.
- Verification: `swift build -Xswiftc -warnings-as-errors` exit 0; `swift test -j 4` 645 tests, 14 skipped, 0 failures after the trunk merge; discipline 0 findings. Review round 1 (gpt-6.1-terra xhigh) FAIL; the error-masking and Pair machine findings are fixed with `DecisionInboxRouteRegistrationTests`; round 2 result in the pull request.
