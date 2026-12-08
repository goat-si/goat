# Split apps/web/src/host/fakeHost.ts (TS-R8)

## Goal
`apps/web/src/host/fakeHost.ts` (3,862 lines, one `FakeHost` class whose private `run()` switch alone spanned
1,795 lines) becomes a thin public entry point over cohesive modules in `apps/web/src/host/fake-host/`, every file
under 1,000 lines, with identical exports and zero behavior change.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `c31eb00a89` (2026-12-08), `fakeHost.ts` 3,862 lines (observed, `wc -l`).
- 243 import sites use `FakeHost`, `FakeWorld`, `FakeThread`, `FakeOptions`, `FAKE_KEYBINDINGS_PATH`, `blankCard`,
  `item`, `line` and `defaultFakeHostSettings` (observed, `rg`); no test spies on `FakeHost.prototype`.
- `run()`: 219 case clauses, each ending in `return` (81 are stacked labels), no `default`, exhaustive over its frame
  type; duplicate labels `thread_pull_request`, `work_stall_wait`, `work_stall_stop` (first clause wins at runtime)
  (observed, TypeScript AST scan).
- Three module counters (`cardSeqCounter`, `projectCounter`, `nextFakeForgeScope`) are incremented across the class.

## Decisions
- Layered abstract classes (state, scenes, feeds, start/thread/forge command groups, dispatch), with
  `export class FakeHost extends FakeHostDispatch implements Transport {}` in `fakeHost.ts`. Every field and the
  constructor stay in `fake-host/state.ts` in their original declaration order, so field initialisation order is
  unchanged; the other layers only add methods. `private` members became `protected` (type-only).
- `run()` keeps its prelude in `dispatch.ts` and hands the frame to `runForgeCommands` -> `runThreadCommands` ->
  `runStartCommands`, each a verbatim contiguous run of the original clauses. Each lower group's frame type is
  `Extract<RunFrame, { type: <its labels> | <lower labels> }>`, so the last switch stays exhaustive: a new
  `ClientFrame` command still fails to compile until the fake host answers it. `opts.now()` is still read once.
- The counters moved into one mutable `fakeHostCounters` object in `fake-host/helpers.ts` (same process-wide sequences).
- `scripts/lib/ratchets.ts` treats `apps/web/src/host/fake-host/` like `fakeHost.ts` (demo fixture, not production),
  so the moved `engine.cwd` reads keep their classification; no ceiling in `scripts/ratchets.json` changed.
- The split was generated from the TypeScript AST (member and clause slices with their comments), and a normalized
  line-multiset diff against the original shows only imports, `export` keywords, the class/method wrappers, label
  unions and the counter object as differences.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ts_r8_split_web_fake_host` | TS-R8 lane | fakeHost.ts split | see lane report (2026-12-08) |

## Verification Proofs
- `pnpm --filter @goat2/web typecheck` (tsc + v1 tsc) -> pass.
- Unit tests of every non-browser test file that references `fakeHost` (`vitest run --project unit`, 190 files listed,
  187 in the unit project): baseline on `c31eb00a89` 187 files / 1,593 tests passed; after the split 187 / 1,593 passed.
- `pnpm run check:ratchets` -> pass; `node --test scripts/lib/ratchets.test.ts` -> 15/15;
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- NOT RUN: browser-project tests (`*.browser.test.tsx`) and Playwright e2e that use the fake host.

## Open Gaps
- None known. PR to `goat2` waits for the coordinator to lift the release freeze.

## 2026-12-08 merge of goat2 (PR #4563 conflict)
- `origin/goat2` gained fakeHost.ts changes (appearance push, phone relay, LAN bind error/hold, host-status hold,
  `settingsSnapshot`, typed appearance frames). Resolved by merging `origin/goat2` (no rebase or force push) and
  regenerating `fake-host/` from goat2's `fakeHost.ts` (3,899 lines) with name-based split points; the `fake-host/` diff
  against the previous tip is exactly the upstream change set. Largest file `commands-start.ts`, 712 lines.
- Proofs on the merge commit: web typecheck (tsc + v1) pass; unit tests of `src/host` plus every fakeHost-referencing
  test file 226 files / 1,849 tests pass; `check:ratchets` pass; `check-discipline origin/goat2 HEAD` 0 findings.
- NOT RUN: browser-project tests and Playwright e2e.
