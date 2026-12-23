# Web Build 27: cross-device Inbox answers and closed browser/device items

## Goal
- A person answers another machine's approval, decision, secret request or handoff from the Web/Desktop Inbox.
- A browser tab or device that is gone leaves the Web panel and cards, and a device can leave a thread without being powered off.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `79e44965b7` (2026-12-23). Source: two read-only audits of `9aa82b7676` (cross-device answers,
closed-tab UX), re-read against the baseline. All findings below are observed in code.

- W0: `packages/goat2-client/src/commandDispatch.ts:170` returns a body that names `machine` unchanged, so the Inbox's
  machine-scoped thread key reaches the owner (`apps/web/src/inbox/InboxRequestCards.tsx:311,464`).
- W1: `apps/web/src/inbox/inboxModel.ts:187` matches `user_input` items only.
- W2: `ApprovalCardBody` looks its request up by the feed's id, and both cards are keyed by the item id.
- W3: `apps/web/src/inbox/InboxBridge.tsx:196` sends every attempt with a new command key.
- Closed tabs: `apps/web/src/browser/Goat2BrowserHost.tsx:372` acts on closed events only.
- Missing device: `apps/web/src/preview-sessions/DevicePreviewCard.tsx:180` defaults to `working`.

## Plan
Class C4 for the answers (they resolve approvals), C2 for the panels. Phases run by hand: the `cxc` CLI is not installed on
this machine, so there is no phase ledger.

| Item | Change | Red test |
|---|---|---|
| W0 | `scopeRemoteThreadBody` resolves a thread key also when `machine` is given and both name one node | `commandDispatch.test.ts`, `InboxBridge.test.tsx` (take over, secret) |
| W1 | `liveRequestForItem` matches approvals and decisions by the rule questions use | `InboxBridge.test.tsx` |
| W2 | Matched id passed to the approval card, both cards keyed by it, owner-only text for `escalation_*` | `InboxBridge.test.tsx` |
| W3 | One command key per uncertain remote answer, a different answer refused until it settles | `InboxBridge.test.tsx` |
| Tabs | Collect the tabs a list names, prune the rest at a `tabsComplete` marker | `hostTabList.test.ts` |
| Devices | Missing record is `stopped`, ended cards fade, "Remove from thread" | `PreviewSessionStack.test.tsx`, `devicePanel.test.ts` |
