# Rail settings through host restarts, and whole pinned tiles in a narrow sidebar

## Goal
The left rail's customization (destination order and visibility, rail bots), pinned bots and pane layout stay after a
desktop app update or a host restart, and still never cross a sign-out or an account change. In a narrow bot sidebar
a pinned bot tile shows its whole 44 px face and its name (`GOAT`, not `GO...`).

## Baseline & Audit Evidence
Baseline `origin/goat2` e75a058c83 (2026-12-17). Both symptoms reported by the owner with screenshots.

- Inferred from code: since #6023 (efdd47e7e0) `apps/web/src/main.tsx` kept `UiStore` under
  `goat2.ui.v2.<hostStorageScope>`, and `hostStorageScope` (`apps/web/src/host/hostIdentity.ts`) hashes the host URL
  and credential. The desktop host makes a new UI token per server start (`apps/desktop/src/main.ts`, comment beside
  `GOAT2_HOST_OWNER`), so every host start wrote a new key. `confirmHostAccount` also rotated the origin-wide
  generation when the same account was confirmed on a new endpoint. The pre-#6023 `goat2.ui.v1` key was never read again.
- Observed: `apps/web/src/bot-home/botHome.css` gave pinned tiles `flex: 0 0 calc((100% - 12px) / 4)` with
  `min-width: 0`; the new browser test measured 38-48 px tiles at 168-220 px sidebars before the fix.

## Decisions
- UI state gets its own owner scope, `hostUiScope`: same verification as `hostStorageScope`, but without the
  credential, and without the host URL on desktop (the app origin names its one host). Cards, outbox, prompt history
  and drafts keep their credential scopes. The generation rotates only when a verified owner changes account or goes
  to none.
- A signed-out answer to a renderer with no owner yet moves a per-host fence (review round 1 P1, then round 2 P1: an
  origin-wide rotation would sign out other tabs on other `?host=` hosts). The fence feeds both the UI scope and the
  credential storage scope, a same-host fence written by another window ends this window's owner, and a fence that
  cannot be written refuses storage (round 3 P1/P2). A host never fenced keeps its storage scope unchanged. Only the
  host's own signed-out account answer read with a credential fences; a refused or missing credential (401/403, a
  reloaded `?host=` page whose token was scrubbed) fences nothing (round 4 P1).
- Migration (`apps/web/src/ui-state/sessionUiStore.ts`): the owner's current per-run v2 key is adopted and removed.
  The shared v1 key hands over only account-free layout (rail destinations, open panes) once, then is removed (review
  round 1 P1: pins and provider choices named no owner).
- Pinned tiles: a quarter row, at least 52 px; the collapsed grid shows two rows of the columns that fit
  (`pinnedColumns`), and search results scroll like the expanded grid.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/031e9ad3` | rail settings + pinned tile lead | apps/web | see PR (2026-12-17) |

## Verification Proofs
- `pnpm exec vitest run --project unit src/ui-state/sessionUiStore.test.ts`: the restart and update tests failed
  before the fix (prefs came back empty) and pass after; the cold sign-out and cross-tab tests each failed against the
  previous round's code and pass now; so do the kept-credential, other-window fence and refused-fence tests.
- `pnpm exec vitest run --project browser src/bot-home/BotSidebarPinnedWidth.browser.test.tsx`: 8 narrow-width cases
  failed before the CSS change, all pass after, including eight pins at 168/200/256 px.
- `pnpm test` (apps/web), `tsc -p apps/web`, `pnpm lint:oxlint apps/web/src`, `node scripts/check-ratchets.ts`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`, `git diff --check`: green on the PR head.
- Independent review (Codex gpt-6.3-astra, high): round 1 2 P1, round 2 1 P1, all fixed; confirmation round on the
  final commit recorded in the PR.
- NOT RUN: a packaged desktop app update on a real machine; the proof is the unit test with a fresh module graph
  standing in for a cold renderer.

## Open Gaps
- Card snapshots and outboxes are still keyed per host credential, so each host start leaves the previous ones
  unreachable in localStorage. They are encrypted with that credential, so they cannot move to a stable key without a
  separate decision.
