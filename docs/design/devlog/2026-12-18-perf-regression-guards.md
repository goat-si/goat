# Performance, WAL & Memory-Leak Regression Guards

## Goal
Prevent permanent regressions in SQLite WAL hygiene, SQLite blob-length query cost, mobile atom retention, sort-comparator date parsing, high-frequency card-map scans, Swift/Kotlin UniFFI listener retain cycles, per-frame RPC reader fiber racing, unpaused mobile interval loops, and fleet-scale algorithmic complexity — enforced automatically via shrink-only static allowlist ratchets (`pnpm check:ratchets`) and a deterministic, wall-clock-free Vitest op-count harness at 20 machines / 8,432 cards / 1,344 children.

## Baseline & Audit Evidence
- Initial baseline commit: `a89b76534a`; merged `origin/goat2` at `0beb932af2` (2026-12-18).
- Observed baseline static-guard counts across the repository (`node scripts/check-perf-guards.ts`, ~2.0s):
  - `sqlite-wal-missing-pragmas`: 23 sites (per-opening-function check across Rust/TS/SQL for `PRAGMA journal_mode = WAL` / `pragma_update(..., "journal_mode", "WAL")` missing `journal_size_limit` and/or `auto_vacuum`, traversing local and cross-module helper calls).
  - `sqlite-length-cast-blob`: 8 sites (`LENGTH(CAST(... AS BLOB))` including nested expressions, with SQL comments masked).
  - `mobile-unbounded-keepalive-atom`: 11 sites (`Atom.keepAlive` inside `Atom.family` in `apps/mobile/src/`, including inline, direct, aliased, and named factories).
  - `sort-comparator-date-parse`: 27 sites (lexically scoped inline, named, and transitive `Date.parse(...)` inside `.sort()` / `.toSorted()` in `packages/client-runtime/src/`, `apps/mobile/src/`, and `apps/web/src/`).
  - `sync-callback-cards-scan`: 14 sites (`Object.values(cards)` reached from `subscribe` 1st/2nd arg, `watchCards`, `useSyncExternalStore` / `React.useSyncExternalStore`, `useHostSelector`, `Atom.make`, or function/arrow `*Delta`).
  - `uniffi-strong-self-listener`: 4 sites (`apps/mobile/modules/goat-pen-rs/ios/GoatClientCoreBridge.swift` and `apps/mobile/modules/goat-pen-rs/android/src/main/java/expo/modules/goatpenrs/GoatClientCoreBridge.kt`, allowing `self.weakProxy` / `this.weakProxy`).
  - `rpc-protocol-racefirst-pull`: 1 site (`packages/client-runtime/src/rpc/protocol.ts`, covering direct and aliased `reader.pull` while ignoring unrelated `Effect.raceFirst`).
  - `mobile-unpaused-setinterval`: 10 sites in `apps/mobile/src/` (requiring real AST foreground gating or `AppState.addEventListener` / `subscribeAppState` clearing the exact timer variable; rejects deps-only `[appActive]`, commented-out guards, and clearing an unrelated timer).

## Decisions
1. **Standalone shrink-only site-keyed guard wired into `scripts/check-ratchets.ts`**:
   - Follows `scripts/audit-unwired-seams.ts` so `scripts/ratchets.json` and `scripts/lib/ratchets.ts` remain untouched (zero merge conflict surface with parallel optimization PRs) while `pnpm check:ratchets` runs both `scripts/lib/perf-guards.test.ts` and `node scripts/check-perf-guards.ts`.
   - `scripts/perf-guards-allowlist.json` keys entries by stable, line-number-independent site keys (e.g., `<file>#wal:<fn>:auto_vacuum`), preventing same-file site swaps (1 -> 1) from hiding behind a count, rejecting duplicate sites, failing on stale entries once fixed, and refusing `--init` whenever the allowlist file already exists.
   - Split analyzer implementation across `scripts/lib/perf-guards.ts` (441 lines), `scripts/lib/perf-guards-sqlite.ts` (791 lines), `scripts/lib/perf-guards-analyzers.ts` (561 lines), and `scripts/lib/perf-guards-intervals.ts` (647 lines) so every TS file stays well under the 1,000-line `file-lines-over-1000` budget.
2. **Wall-clock-free deterministic fleet op-count Vitest harness (`packages/client-runtime/src/goat2/fleetOpCount.test.ts`)**:
   - Exercises 20 machines, 8,432 cards, and 1,344 children (672 launched grouped 8-9 per parent across 80 parents with shuffled timestamps so `launchFold.ts` runs real multi-sibling sorts + 672 subagent children).
   - Counts row `.id` accesses through array copies via row-level `Proxy` instrumentation, `Proxy` array/record counters, `vi.spyOn(Date, "parse")`, and atom subscriber counts with zero `performance.now()` / `Date.now()` deltas.
   - Shares the exact budget assertion helpers between green fleet tests and red mutation proofs (`events.reduce(applyShellStreamEvent, snapshot)`, broken streaming quiet-shell reuse, raw `Date.parse` sorting of the shuffled sibling groups, `Object.values(cards)` scan per delta, and unindexed `threads.find` per pending subagent).
3. **Review Rounds 1–4 remediation (`gpt-6.3-astra`, high, default tier)**:
   - Round 1 requested changes on `e5799bb6a3` (5 P1, 6 P2, 1 P3); addressed in `94db11bb38`.
   - Round 2 requested changes on `2a7d7f0652` (3 P1, 4 P2); addressed in `1fd7a20b50` and `cc9d2b17b8`:
     - SQLite WAL guard now checks actual pragma write statements (`PRAGMA ... =` / `pragma_update*`), never reads or diagnostics, and resolves sibling Rust helper bodies only when imported or module-qualified in the caller; also matches quoted `PRAGMA journal_mode = 'wal'` and masks embedded SQL comments.
     - Mobile `setInterval` guard now enforces active guard polarity (`if (!appActive) return` / `if (appActive) { ... }`), effect dependency reactivity (`appActive` in deps), and `clearInterval(timer)` cleanup on teardown (or matching `AppState` listener clearing the exact timer).
     - Site keys use full enclosing owner chains (`enclosingTsOwnerChain`) so replacing an interval in one hook and adding one in another hook with the same local `timer` variable fails with both 1 stale entry and 1 new violation.
     - RPC `raceFirst` guard catches standalone `Effect.raceFirst(reader.pull, ...)` and aliased imports while ignoring unrelated handshake races in the same `Effect.gen`; UniFFI guard tracks local strong `self`/`this` aliases; fleet card-delta test accumulates updates cumulatively across all 25 steps.
   - Round 3 requested changes on `cc9d2b17b8` (3 P1, 1 P2); addressed in the next commit:
     - Extracted Guard 8 into `scripts/lib/perf-guards-intervals.ts` to keep all analyzer modules well under 1,000 lines.
     - `depsArrayContainsAny` now rejects empty foreground identifier sets (`identifiers.length === 0`), so a one-time `AppState.currentState === "active"` snapshot inside `useEffect(..., [])` never satisfies effect reactivity without an `AppState` `"change"` listener.
     - `scopeHasAppStateClearOfTimer` now walks `AppState.addEventListener("change", ...)` / `subscribeAppState(...)` along background/inactive-reachable paths only, skipping active-only branches (`nextState === "active"`, `else` of `background`/`inactive`, `switch` `case "active":`, and statements after `if (state !== "active") return;`).
     - Interval site keys include a stable, line-number-independent per-call discriminator (`<owner>[<cb>@<delay>]#<ord>`) so replacing one `useEffect` interval while adding a different `useEffect` interval in the same hook fails with 1 stale entry + 1 new violation.
     - Sibling Rust helper linking in `scripts/lib/perf-guards.ts` now binds `use` imports to the sibling module qualifier (`<mod>::...` or `super::...` for `mod.rs`), preventing `use first::configure;` from matching an unrelated `second.rs::configure`.
     - Replaced live-allowlist-coupled swap tests in `scripts/lib/perf-guards.test.ts` with self-contained synthetic fixtures + fixture allowlists (covering both cross-function and same-component sibling-`useEffect` swaps) so future allowlist shrinks never break unit tests.
   - Round 4 caught one newly introduced P1 on `585088f3e0` (`scripts/lib/perf-guards-intervals.ts`: mixed `&&` with a single negative conjunct such as `if (!visible && !appActive) return;` falsely classified as negative); fixed to require both conjuncts to hold when inactive (`l.polarity === "negative" && r.polarity === "negative"`) and added the one-operator regression fixture on `useOfflineSnapshotAge.ts`.

## Active Branches/SHAs
| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `goat/17df786a` | Static performance/WAL/memory-leak guards, site-keyed allowlist, unit/mutation tests, fleet op-count Vitest harness, devlog | R3-hardened commit (2026-12-18) |

## Verification Proofs
- `pnpm exec tsc --noEmit --target es2023 --module nodenext --moduleResolution nodenext --strict --allowImportingTsExtensions scripts/check-perf-guards.ts scripts/lib/perf-guards.ts scripts/lib/perf-guards-sqlite.ts scripts/lib/perf-guards-analyzers.ts scripts/lib/perf-guards-intervals.ts scripts/lib/perf-guards.test.ts` -> exit 0.
- `node --test scripts/lib/perf-guards.test.ts` -> 11/11 passed (including in-memory mutations on real `external_mailbox/mod.rs`, `useOfflineSnapshotAge.ts`, `use-terminal-session.ts`, and `useSubscriptionUsage.ts`, self-contained cross-function and sibling-`useEffect` swap fixtures, three-file Rust cross-module isolation, and 8-for-8 live-allowlist mutation proofs).
- `node scripts/check-perf-guards.ts` -> PASS across all 8 guards (23 / 8 / 11 / 27 / 14 / 4 / 1 / 10).
- `pnpm --filter @goat2/client-runtime exec vp test run src/goat2/fleetOpCount.test.ts` -> 10/10 passed (5 fleet op-count invariants + 5 shared-helper mutation proofs).
- `pnpm --filter @goat2/client-runtime typecheck` -> exit 0.
- `pnpm check:ratchets` -> exit 0 (re-verified on final head).
- `pnpm lint:oxlint` -> 0 warnings, 0 errors across 13,256 files.
- `node scripts/check-discipline.ts` -> `discipline: 0 finding(s)`.
- `git diff --check origin/goat2...HEAD` -> clean (exit 0).
- `NOT RUN:` Rust `cargo` builds/tests (TypeScript/Node-only scope; zero Rust files modified).

## Open Gaps
- Final verification review (`gpt-6.3-astra`, high, default tier) on the R3-hardened head, followed by opening the non-draft PR against `goat2`.
- As optimization PRs fix allowlisted sites, each fixing PR runs `node scripts/check-perf-guards.ts --shrink` to remove resolved sites from `scripts/perf-guards-allowlist.json` until counts reach 0.
