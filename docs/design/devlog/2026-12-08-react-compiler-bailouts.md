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
| goat2_audit_react_compiler_bailouts | lane audit_react_compiler_bailouts | web fixes, audit CLI, ratchets | see PR |

## Verification Proofs
Recorded in the PR body for the exact head.

## Open Gaps
- P2: 17 functions from the fix list still bail (named in scripts/react-compiler-bailouts.json with "P2 follow-up").
- P2: the other 108 native/seam bailouts are mostly async try/finally and throw-in-try lowering gaps in the compiler.
- Mobile: 24 bailouts, no P0/P1; a local-Mac lane can take the 4 render-time ref writes with simulator proof.
