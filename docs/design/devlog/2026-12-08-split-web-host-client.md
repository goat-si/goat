# Split apps/web/src/host/client.ts

## Goal
Split `apps/web/src/host/client.ts` (5,364 lines, the longest production TypeScript file) into cohesive modules
under `apps/web/src/host/client/`, each under 1,000 lines, with zero behavior change and the same public exports from
`apps/web/src/host/client.ts`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` ce998517d2 (2026-12-08).
- Observed: one `HostClient` class spanned lines 434-5297; 241 `private` members, no `#` fields, one constructor.
- Observed: `readonly outbox`/`cache` are assigned in the constructor, and `noImplicitOverride` and
  `useDefineForClassFields` are on (`tsconfig.base.json`).
- Observed: only type-only imports point back at `client.ts` from modules it imports (`remoteSettingsFeeds.ts`,
  `remoteThreadContextCapability.ts`), so no runtime cycle exists to preserve.
- Observed: `src/v1/seam/goat2/sidebar/ThreadSidebarVirtualList.test.tsx` spies on `HostClient.prototype`.

## Decisions
- `HostClient` is a linear chain of abstract classes, each in its own file: `state` (every data field in original
  source order, statics, the transport/cache/outbox assignment) -> `snapshot` -> `commands` -> `threads` ->
  `workspace` -> `feeds` -> `watches` -> `settings` -> `forge` -> `connection` -> `frames` -> `hostClient`
  (the rest of the original constructor body after `super()`). Construction order is unchanged: all data fields
  still initialize before the constructor body; arrow-function fields (side-effect free) initialize in their layer.
- Layer order was chosen from a `this.x` call graph so no layer calls a higher one, except five methods that field
  initializer closures call lazily; `state` declares those five as `abstract` and the implementations carry `override`.
- Members used by another layer become `protected`; the rest stay `private`. `snapshot` gets `!:` because the
  subclass constructor assigns it.
- Former module-level types, constants and helpers live in `client/shared.ts`, `client/cache.ts` and
  `client/usageLedger.ts`; `client.ts` is explicit re-exports only.
- The `raw-engine-cwd-reads` allowlist entry in `scripts/lib/ratchets.ts` follows the legacy-worktree guard into
  `client/workspace.ts`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_ts_r1_split_web_host_client | ts_r1 split lane | this split | see the lane's origin report (2026-12-08); PR held for the release freeze |

## Verification Proofs
On 405f62ce28 (code identical to the branch tip, which only adds this entry):
- `pnpm --filter @goat2/web typecheck` (tsc + tsc-v1) -> exit 0.
- TS checker dump of every `client.ts` export plus every public `HostClient` instance/static member and constructor
  signature -> identical to baseline (298 entries), apart from union-member print order and `TerminalGrid` printing
  with its module path.
- Line-multiset comparison of old vs new source -> only the edits listed under Decisions differ.
- `tsc --noUnusedLocals` -> no findings in `src/host/client/`.
- `pnpm --filter @goat2/web test` (unit) -> 809/810 files, 5,545 passed, 1 failed, 1 skipped; baseline ce998517d2
  gives exactly the same counts and the same failure (`src/threads/threadContextDropWire.test.tsx`, pre-existing).
- `npx vitest run --project unit src/host` (in apps/web) -> 82 files, 521 tests passed.
- `pnpm run check:ratchets` -> pass (`file-lines-over-1000` 14/15); `check-discipline.ts` on the diff -> 0 findings.
- Independent review, Codex gpt-6.1-terra xhigh -> PASS, no P0/P1. P3: inherited methods and statics are no longer own
  properties of `HostClient`/`HostClient.prototype`; the existing prototype spy still works.
- NOT RUN: browser/perf vitest projects, Playwright, packaged app.

## Open Gaps
- `file-lines-over-1000` can be lowered from 15 to 14 once this lands.
- The pre-existing `threadContextDropWire.test.tsx` failure on `goat2` is outside this lane.
