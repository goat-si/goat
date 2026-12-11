# New chat footer: branch picker back beside Local

## Goal
In the New chat composer footer the branch picker sits on the left beside [This machine] and [Local] (or
[New worktree]), and only the Open terminal ghost sits at the right end, at every width. Owner report 2026-12-11:
"이 중간 브랜치 ui는 도대체 무엇인가??? 빨리 브랜치는 왼쪽으로 원래로 돌리도록".

## Baseline & Audit Evidence
Baseline `origin/goat2` @ `953c069e5b`.

- Observed (Playwright, fake host `?fake=machine-picker`, 1280px): branch picker 232px right of Local, in the
  middle of the strip; local New worktree 153px. 640px (below `@3xl/composer-surface`) was already packed left.
- Inferred from code @ `953c069e5b`: `NewThreadToolbar` flattens `BranchToolbar`'s composer strip into its own
  (`display: contents`, apps/web/src/NewThreadToolbar.tsx:72). At `@3xl` the Local group grows (`flex-1`,
  apps/web/src/components/BranchToolbar.tsx:817) and the branch takes `@3xl:ml-auto` (:872). MUX-2 (#5059,
  `355f33b511`) added the trailing Open terminal ghost whose host also grows (`flex: 1; margin-left: auto`,
  apps/web/src/mux/mux.css:235). The two growers split the free space and the branch landed between them.
- Only `NewThreadToolbar` renders `BranchToolbar` in composer layout; thread views use `layout="panel"`.

## Decisions
- Opt-in `packStart` prop on `BranchToolbar` (group `flex-initial`, branch without `justify-end`/`ml-auto`),
  passed only by `NewThreadToolbar`; GOAT 1's grow + `ml-auto` stays the default for any other composer caller.
- Layout regression is a Playwright spec: the vitest browser project empties CSS, so it cannot measure Tailwind layout.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-new-thread-branch-picker-left` | new-thread branch picker fix | red spec, fix, stale e2e label | `4e2199e33d` reviewed (2026-12-11) |

## Verification Proofs
- `pnpm exec playwright test e2e/new-thread-branch-picker-left.spec.ts` (apps/web): 2 failed on the fix reverted
  (1280px Local, local New worktree), 4 passed with the fix.
- `pnpm exec playwright test e2e/remote-worktree-base.spec.ts`: 2 passed after the sidebar label update ("New chat").
- vitest unit + unit-compiled: NewThreadToolbar, NewThreadMachinePicker, BranchToolbarBranchSelector,
  remoteNewThreadUx: 15 passed. vitest browser: NewThreadToolbar, NewThreadMachinePicker: 7 passed.
- `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts <merge-base> HEAD` 0 findings.
- NOT RUN: full web Playwright suite; Electron desktop app build; cross-platform full CI.

## Open Gaps
- `e2e/composer-machine-picker.spec.ts` fails on the base too at its model pick ("Choose a model" stays), unrelated
  to the footer layout; next step: owner of the model picker updates that spec.
