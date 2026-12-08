# React Compiler bailouts: audit, fixes and ratchet (apps/web, read-only apps/mobile)

## Goal
No component or hook in apps/web/src that React Compiler leaves uncompiled may feed a fresh value into an effect that
sets state (the 2026-12-08 white screen). Every remaining bailout is listed with a reason, and `pnpm check:ratchets`
fails on a new one with its `file:line (function: reason)`.

## Baseline & Audit Evidence
- Baseline `origin/goat2` c0e0eac938 (includes 57a983fadaa, #4541, #4559, #4563).
- Compiler (observed): apps/web/vite.config.ts `react({ compiler: true })` -> @vitejs/plugin-react 6.3.0 ->
  oxc-transform-react 0.152.0 (`transformSync` with `reactCompiler.reportDiagnostics`). A reported diagnostic means the
  function has no memo cache in the output (checked on useDirectoryEntries: zero `_c(` calls).
- Audit tool: `node scripts/react-compiler-bailouts.ts [files] [--app mobile] [--json]`
  (scripts/lib/react-compiler-bailouts.ts maps each diagnostic to its top-level component or hook).
- apps/web/src before (observed): 184 bailing functions in 2184 production files (72 native, 105 v1/seam, 7 pinned v1);
  64 write `ref.current` during render.
- Dependency-flow triage (inferred by an AST pass over fresh locals, hook returns and one JSX prop hop, then read by
  hand): one P0. useDirectoryEntries still bailed after 57a983fadaa (two `eslint-disable react-hooks/exhaustive-deps`
  comments, then render-time ref writes), so its `entries` array was new every render; FileBrowserPanel's
  expanded-folder effect is keyed on it and loads folders; a failing folder looped. Red proof on the baseline hook:
  3647 reads of the failing folder and "Maximum update depth exceeded" in the new browser test.
- One P1 found while re-triaging: TurnForkMenu's focus effect was keyed on an inline `onClose` from the uncompiled
  V1ThreadTimelineBody, so every timeline render pulled keyboard focus back to the first menu item.
- Everything else flagged was P2 (listener re-subscription, a useMemo recomputing, a deduplicated store write).
- apps/mobile/src (read-only, no files changed): oxc pass 23 bailing functions in 1673 files; mobile's own compiler
  (babel-plugin-react-compiler 1.0.0 through babel-preset-expo) 24 (one extra internal `optional` terminal error in
  SettingsMemoryRouteScreen). 4 write refs during render (SettingsMemoryRouteScreen Goat2MemoryEnvironment,
  ThreadArrangementSheet DragHandle and ThreadArrangementSheet, useVoiceInputController). No P0/P1: the only
  effect fed by a fresh callback (ConnectionsNewRouteScreen auto-connect) returns early once
  `attemptedAutoConnectRef` matches the route.

## Decisions
- Compiling a component can freeze render-time reads of mutable state behind a stable object (React Compiler caches
  `port.supportsX()` / `client.getSnapshot()` by identity). Such reads in newly compiled functions go through
  `usePortSupport` (forgePort.ts) and `useOptionalHostSelector` (HostProvider.tsx), both useSyncExternalStore.
- Latest-value refs move to `useLatestRef` / `useStableCallback` (apps/web/src/lib/useLatest.ts): written in
  `useInsertionEffect`, after commit and before layout effects, passive effects and handlers; no new useMemo/useCallback
  (manual-memo-hooks back to 169), one justified effect in the helper.
- Pinned v1 lifts are not edited (scripts/v1-lift.py --check); their 7 bailouts are allowlisted.
- Functions whose fix needs timing or perf proof we could not get (sidebar render caches, composer search epochs,
  request dock, timeline follow guards, async try/finally guards) stay allowlisted with the reason, as P2 follow-ups.
- Two ratchets: `react-compiler-bailouts` (ceiling 132) and `react-compiler-unlisted-bailouts` (ceiling 0; a bailout
  missing from scripts/react-compiler-bailouts.json or an entry that compiles now).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat2_audit_react_compiler_bailouts | lane audit_react_compiler_bailouts | web fixes, audit CLI, ratchets | code at 976f4022343 (2026-12-08); PR linked from the branch |

## Verification Proofs
Observed on code commit 976f4022343 (Linux lane VM):
- apps/web/src after: 132 bailouts (50 native, 75 v1/seam, 7 pinned v1), was 184; render-time ref writes in 13 functions
  (12 seam, 1 pinned v1), was 64; none left in native GOAT 2 files. Dependency-flow triage on the final tree: no P0/P1.
- Red first: useDirectoryEntries.browser.test.tsx fails on the baseline hook (3647 reads, "Maximum update depth
  exceeded"), passes after; TurnForkMenu.test.tsx fails before (focus back on the first item), passes after;
  PullsScreen.browser.test.tsx failed on this branch before the store-read fix (frozen port capability), passes after;
  guard: a render-time `renders.current = …` added to TurnForkMenu made `pnpm check:ratchets` fail with
  `TurnForkMenu.tsx:37 (TurnForkMenu: Cannot access refs during render; …)`, reverted.
- `node --test scripts/lib/react-compiler-bailouts.test.ts`: 9/9. Full audit run: ~5.5 s for 2185 files.
- `pnpm --filter @goat2/web typecheck` (tsc + tsc-v1): exit 0.
- `pnpm check:ratchets`: exit 0 (react-compiler-bailouts 132/132, unlisted 0/0, manual-memo-hooks 169/169,
  react-effect-hooks 194/194, non-null-assertions 320/320).
- `vitest run --project unit` (apps/web): 815 files, 5608 passed, 1 skipped.
- `vitest run --project browser` (apps/web, Chromium): 141 files, 769 passed.
- `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Independent review (codex gpt-6.1-terra, xhigh), two rounds: no P0/P1; round-1 P2s (UTF-8 offsets, per-reason
  allowlist) fixed.
NOT RUN: browser-perf project, desktop/mobile suites, Rust, full CI lane; mobile changes none (read-only audit).

## Open Gaps
- P2: 17 functions from the fix list still bail (named in scripts/react-compiler-bailouts.json with "P2 follow-up").
- P2: the other 108 native/seam bailouts are mostly async try/finally and throw-in-try lowering gaps in the compiler.
- Mobile: 24 bailouts, no P0/P1; a local-Mac lane can take the 4 render-time ref writes with simulator proof.
