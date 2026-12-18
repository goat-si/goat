# Performance, WAL & Memory-Leak Regression Guards

## Goal
Prevent permanent regressions in SQLite WAL hygiene, SQLite blob-length query cost, mobile atom retention, sort-comparator date parsing, high-frequency card-map scans, Swift/Kotlin UniFFI listener retain cycles, per-frame RPC reader fiber racing, unpaused mobile interval loops, and fleet-scale algorithmic complexity — enforced automatically via shrink-only static allowlist ratchets (`pnpm check:ratchets`) and a deterministic, wall-clock-free Vitest op-count harness at 20 machines / 8,432 cards / 1,344 children.

## Baseline & Audit Evidence
- Baseline commit: `a89b76534a` (`origin/goat2`, 2026-12-18).
- Observed baseline static-guard counts across the repository (`node scripts/check-perf-guards.ts`, ~0.93s warm):
  - `sqlite-wal-missing-pragmas`: 22 findings across 15 files (SQLite `PRAGMA journal_mode = WAL` / `pragma_update(..., "journal_mode", "WAL")` open sites missing `journal_size_limit` and/or `auto_vacuum`).
  - `sqlite-length-cast-blob`: 8 findings across 4 files (`apps/mobile/src/persistence/mobile-database.ts`, `crates/goat2-host-screen/src/screen/journal/steps.rs`, `crates/goat2-host-store/src/artifacts/kv.rs`, `crates/goat2-memory/src/external.rs`).
  - `mobile-unbounded-keepalive-atom`: 11 findings across 6 files under `apps/mobile/src/` (`Atom.keepAlive` inside `Atom.family`, which retains every key for the session on Hermes).
  - `sort-comparator-date-parse`: 27 findings across 18 files in `packages/client-runtime/src/`, `apps/mobile/src/`, and `apps/web/src/` (inline, named, and transitive `Date.parse(...)` inside `.sort()` / `.toSorted()`).
  - `sync-callback-cards-scan`: 14 findings across 13 files (`Object.values(cards)` reached from `subscribe`, `watchCards`, `useSyncExternalStore`, `useHostSelector`, `Atom.make`, or `*Delta` functions).
  - `uniffi-strong-self-listener`: 4 findings across 2 files (`apps/mobile/modules/goat-pen-rs/ios/GoatClientCoreBridge.swift` and `apps/mobile/modules/goat-pen-rs/android/src/main/java/expo/modules/goatpenrs/GoatClientCoreBridge.kt`).
  - `rpc-protocol-racefirst-pull`: 1 finding in `packages/client-runtime/src/rpc/protocol.ts`.
  - `mobile-unpaused-setinterval`: 10 findings across 9 files in `apps/mobile/src/` (unpaused `setInterval` loops without foreground/AppState background clearing).
- Observed pre-existing upstream baseline condition on `a89b76534a`: `pnpm check:ratchets` reports `rust-file-lines-over-1000: 135 / 134 (+1)` with zero Rust files modified by this work.

## Decisions
1. **Standalone shrink-only guard script wired into `scripts/check-ratchets.ts`**:
   - Follows the `scripts/audit-unwired-seams.ts` pattern so `scripts/ratchets.json` and `scripts/lib/ratchets.ts` remain untouched (minimizing merge friction with concurrent optimization branches) while `pnpm check:ratchets` automatically runs both `scripts/lib/perf-guards.test.ts` and `node scripts/check-perf-guards.ts`.
   - `scripts/perf-guards-allowlist.json` is strictly shrink-only: any new/unlisted violation OR any stale allowlist entry (once a site is fixed or removed) fails the check until shrunk with `node scripts/check-perf-guards.ts --shrink`, which refuses to raise counts.
2. **AST/masked source scanning instead of brittle line-number baselines**:
   - Uses TypeScript AST (`typescript`), Rust production masking (`rustProductionMask` in `scripts/lib/ratchet-source.ts`), and Swift/Kotlin comment/string masking (`maskSwiftOrKotlin`) so comments, test modules, and harmless line shifts never produce flakes.
   - Tracks per-file exact counts in `scripts/perf-guards-allowlist.json` so concurrent line edits never cause spurious churn while every fixed or added occurrence is caught immediately.
3. **Wall-clock-free deterministic fleet op-count Vitest harness**:
   - Placed at `packages/client-runtime/src/goat2/fleetOpCount.test.ts` exercising 20 machines, 8,432 cards, and 1,344 children (672 launched + 672 subagent) across `applyShellStreamEvents`, `createEnvironmentThreadShellAtoms`, `foldLaunchedThreads`, `publishCardRevision`/`changedCardKeys`/`makeLauncherOwnerIndex`, `pendingSubagentRequestsByThread`, and `deriveThreadRelationshipGraph`.
   - Uses `Proxy` array/record access counters, `vi.spyOn(Date, "parse")`, atom subscriber counters, and reference-identity assertions with zero `performance.now()` or `Date.now()` deltas, plus 1:1 mutation proofs verifying every budget trips on injected regressions.

## Active Branches/SHAs
| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `goat/17df786a` | Static performance/WAL/memory-leak regression guards, shrink-only allowlist, unit/mutation tests, fleet op-count Vitest harness, devlog | pending commit (2026-12-18) |

## Verification Proofs
- `node --test scripts/lib/perf-guards.test.ts` -> 11/11 passed (including live-repo verification and 8-for-8 injected regression mutation proofs).
- `node scripts/check-perf-guards.ts` -> PASS across all 8 guards in ~0.93s warm.
- `pnpm --filter @goat2/client-runtime exec vp test run src/goat2/fleetOpCount.test.ts` -> 10/10 passed in ~330ms (5 fleet op-count invariants + 5 mutation proofs).
- `pnpm --filter @goat2/client-runtime typecheck` -> exit 0.
- `pnpm lint:oxlint` -> 0 warnings, 0 errors.
- `git diff --check` -> clean (exit 0).
- `pnpm check:ratchets` -> running (to be updated after completion and final commit).
- `node scripts/check-discipline.ts` -> to be recorded after commit.
- `NOT RUN:` Rust `cargo` builds/tests (TypeScript/Node-only lane; zero Rust files modified).

## Open Gaps
- Independent code review (`gpt-6.3-astra`, high, default tier) and final PR opening against `goat2` (pending).
- As parallel optimization PRs fix allowlisted sites, each fixing PR shrinks `scripts/perf-guards-allowlist.json` via `node scripts/check-perf-guards.ts --shrink` until counts reach 0.
