# Android B1 A04 Inbox

Base `8d51a9b6988ffcc5652aa15616575d3f6f851988`; React Native reference `262794c8b540`.

- The shared Inbox request body renders decision selection, handoff actions and transient secret/login/card inputs in Grouped and Focus. The queue client has explicit response methods with throwing unsupported defaults; preview validates and resolves the new requests. Private reply values are kept out of view-model state and exception text is suppressed for secret submissions.
- Filter visibility follows `InboxTabScreen.tsx:898-900`. The history clock opens `SettingsDecisionInbox` (`InboxTabScreen.tsx:383-388`); Android registers `Decisions` once in `ui/features/inbox/DecisionsRouteScreen.kt` and the history entry belongs to Settings. Queue approval dispatch uses `InboxQueueViewModel.approve`, without the older QR biometric path.
- Live queue support remains absent: RN `useDecisionInbox.ts:211-219,325-351,405-435` uses thread approval/question responses and `serverEnvironment.answerDecision`; `HumanHandoffCard.tsx:148-165,220-235` uses open/respond handoff and target permissions; `SecretRequestCard.tsx:88-110,133-143` uses open/answer secret and suppresses failure reporting. RN queue feeds and projections are in `packages/client-runtime/src/state/decisionInbox.ts:462-475,511-529`. Only the preview client implements `InboxQueueClient`; no live client feed or response adapter is included.
- At worker checkpoint `e22572df89`, scope-specific handoffs, provider references and open-on-focus were pending. The live client must provide exact identifiers, permissions and action availability; durable decisions and handoffs must not be guessed from thread request IDs. Private fields must never enter logs or persistence.
- Red first: focused Gradle gate failed at test compilation with missing decision/handoff/secret methods. Final focused verification: `with-gradle-lock.sh b1-a04 :app:testPreviewDebugUnitTest --tests '*InboxQueue*Test' --tests '*PreviewInboxActionsTest' --tests '*InboxQueueCardsTest'` passed: 33 tests, zero failures, errors or skips.
- NOT RUN: emulator, UI captures, full Gradle, CI, PR and landing (outside the assigned QA scope).

## Integrated B1 behavior

- N18-302 and N18-305 use the shared request body in Grouped and Focus. The filter row
  requires multiple items or multiple machines. Fully empty queues show the tray alone.
  The split thread list links directly to the registered Decisions screen for a nonempty queue.
  The Inbox clock still requires the separate SettingsDecisionInbox registration from 12G.
  RN anchors at `262794c8b540` are `features/home/HomeScreen.tsx:885,942,1010`,
  `features/decisions/DecisionInboxRow.tsx:8-31` and
  `features/workspace/InboxTabScreen.tsx:719-721,899,1115-1142,1458-1477,1550-1562`.
- The old adapter allowed opening a reviewed handoff twice and passed unnormalized inputs.
  Both new cases failed before the fixes. Responses now check the current request, target
  permission and explicit computer-use scope. Private inputs use composition state only,
  clear on acceptance or provider change, and mark pending handoffs opened on first focus.
  Provider references require an allowed provider. See `features/threads/SecretRequestCard.tsx:88-145`,
  `packages/goat2-client/runtime/secretRequest.ts:80-141` and `packages/contracts/src/secretRequest.ts:16-29`.
- N18-304 shares the shell fleet store. Focus navigation stays within the selected machine and kind.
  The card labels use all nine resource sets. Where RN has no translated entry the native app
  supplies a localized label.
- Focused `:app:testPreviewDebugUnitTest` ran 57 cases with zero failures, errors or skips.
  The tests include registration uniqueness, shared fleet selection, permission changes,
  filter visibility, normalization, and a Compose interaction test for selection, submission,
  opening and completing a handoff, declining a private request and navigating to Decisions.
- Central integration must retain one Decisions registration. The pinned base lacks 12G's
  history registration and summary row. The live adapter still needs the queue and response
  bindings, provider setup/status and SSH progress, and permission-scoped private review details.
  QA should check stale requests, revoked permissions, retries, group undo, input clearing,
  scope-specific consent and routing with multiple machines.
- NOT RUN: live host, device, contact sheets, full Gradle, CI or landing.
