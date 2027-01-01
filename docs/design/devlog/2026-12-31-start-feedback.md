# Web remote start feedback and toast sizing

## Scope and audit

Base `fdf5020d277546f37dc11bd88f3a2c9fbf56e843` on `goat2_start-feedback`.
At that revision, `apps/web/src/threads/thread-mode/ThreadColumn.tsx:564-620` announced success before card discovery and `apps/web/src/threads/newThreadRemote.ts:32-50` silently returned null on expiry. The draft generation alone survived edits and project or branch changes. The same file is touched by #8127, #8118 and #7869. Their workspace recovery, confirmation and queue/IME handlers keep priority.

GOAT 1 `916b5ccc1b2`, `apps/web/src/components/chat/useComposerSend.ts:1414-1438`, checks route ownership and offers an explicit action for background starts. Its `apps/web/src/components/ui/toast.tsx:127-132,612-614` positions the close control outside a full-width card. This change uses the existing GOAT 2 composer lane for remote starts and the existing placement bounds for compact cards. No new lift.

## Decisions and verification

- Join sections on acceptance independently of card delivery. Send releases its input while Cmd+J awaits the scoped key. Only an uninterrupted wait can announce expiry. Manual target changes invalidate a wait independently of automatic defaults.
- Keep the existing portal, motion, swipe, copy and dismissal paths. A shared grid track aligns collapsed cards. Expanded cards and individual notices size to content. Anchored notices keep their available-width limit.
- Observed 22 baseline tests passing. Extended tests failed on missing status and timeout, then exposed the same-machine selection race. The affected seven web suites passed 44 tests after the fixes. All nine catalogs passed `pnpm check:i18n`.
- The staged tree passed `node scripts/check-discipline.ts` against the base. Full-file `cxc lint --files` returned 1 on both revisions. Comparing the same paths showed no new findings and smaller oversized files.
- Observed the real composer and toast providers in an isolated web fixture with scripted command replies, including the original popup, timeout, stacked notices and a narrow error with actions. Final SHA, review and CI evidence belong to the Stage 1 PR.

NOT RUN: packaged app, live host, mobile, release and deployment. The change is confined to the web client.

## Independent review follow-up

At `fadfb901d807ab4cbab89907a93edbdb4e13094a`, the reviewer found an accepted attachment could survive a manual workspace change and that picking a different machine then returning could reopen an older start. Both failures reproduced in the existing web suites. Sent attachment and paste IDs now retire independently of permission to navigate. A null text argument preserves intervening edits. Explicit machine choices advance the same selection revision as workspace choices. The expanded local run passed 109 tests across 13 files. The first browser test launch lacked the default Chromium revision. The repository supports an existing local Chromium via its test configuration.
