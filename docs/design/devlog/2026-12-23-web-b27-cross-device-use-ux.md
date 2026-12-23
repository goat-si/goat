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

## Decisions
- (lane) A thread key is turned into the raw id only when it names the same machine as the command. On a mismatch it goes out
  unchanged and the owner refuses it, so a same-id thread of another machine is never answered.
- (lane) A matched approval or decision shows the live request's own words. Until its thread is read the controls stay off and the
  card says the details have not loaded, where it used to say the provider process was gone.
- (lane) A list may prune only tabs the panel already showed when the list began, so a tab opened meanwhile is safe.
- (lane) A missing device fades only when its host finished listing that platform. Otherwise its card stays, stopped.
- (lane) An auto-faded card comes back when its surface is live again. A card the person closed does not.
- (origin, 2026-12-23) `tabsComplete` is kept through `frameRouter.ts` and the late-listener replay in `threadCommands.ts`.
- (lane) Files outside the listed paths, needed by the items above: the device panel's render files
  (`apps/web/src/components/device/{DevicePanel,DeviceWorkspace,DeviceControlsRail}.tsx`), the nine `inbox` and `deviceUi` catalogs,
  and `packages/goat2-client/src/hostClient/{frames,threads,state}.ts`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_web_b27_cross_device_use_ux` | Web-B27 lane | Code and tests | `4347a1feda`, then this entry (2026-12-23) |

## Verification Proofs
On `4347a1feda` unless noted.

- Red first: 16 new tests failed before the first commit, the late-listener test and four review follow-up tests failed before theirs.
- `pnpm --filter @goat2/client test` (same command, `vitest run`): 286 files, 2804 tests passed.
- `@goat2/web`, unit and unit-compiled projects, 3 workers: 10032 passed, 9 failed, 3 skipped, in five files this branch does not
  touch. Run alone, three of the nine pass (5 s limits under load) and the other six fail the same way on `79e44965b7`
  (`developerSettings` 4, `ProofTimelineCard` 1, `liveVoiceV2` 1).
- Browser project in installed Chrome: Inbox, `HostBrowserTabClose` and `PreviewSessionStackSurface` pass. Two `BrowserPreviewCard`
  tests hit their time limit beside the other files. Alone, with a 90 s limit, all 17 pass on the branch and on the base.
- Looked at in Chrome: remote approval loading and ready, the owner-only notice (Light and Dark), and the device menu (Dark).
- Typecheck of `@goat2/client` and `@goat2/web`, `check-discipline`, `check:i18n`, `check:frontend`, `lint:oxlint`: passed.
- `pnpm check:ratchets`: exits 1 on the branch and on the base, for ten unwired exports under
  `packages/goat2-client/runtime/state` (221 against 211). It stops there, so the later steps ran one by one: perf guards, regex and
  every ratchet ceiling pass.
- Independent review (claude-opus-5-6, high): round 1 PASS at `ae3757b1e4` (3 P2, 4 P3), round 2 PASS at `4347a1feda` (1 new P3).
- NOT RUN: two live machines, a real host that sends `tabsComplete` (none exists yet), real devices, a packaged desktop app,
  the complete browser project, and `pnpm -r typecheck` over untouched packages.

## Open Gaps
1. The host does not send `tabsComplete` yet, so nothing is pruned until it does. Contract Web reads: `tabsComplete: true` on
   `browser_tab_owners_caught_up`, only when desktop and headless tabs are both in the list.
2. P2: a finished browser card also fades when its desktop app is detached for more than 1.5 s. It returns when the agent uses the
   tab again or the cards toggle is pressed. App cards already behave this way.
3. P3: leaving and reopening an Inbox card while its first answer is still in flight can hold back a different answer. Reopening
   the card once more clears it (`apps/web/src/inbox/uncertainAnswers.ts`).
4. P3: when the shown approval is closed elsewhere, the next one takes its place with no delay before its buttons work.
