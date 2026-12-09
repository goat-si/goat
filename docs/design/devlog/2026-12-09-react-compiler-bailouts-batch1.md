# React Compiler bailouts, batch 1 (settings, providers, onboarding, artifacts, auth)

## Goal
Thirty more apps/web components and hooks compile under React Compiler (oxc-transform-react, as the app ships) with
no observable behavior change, and the `react-compiler-bailouts` ceiling drops to the new count.

## Baseline & Audit Evidence
- Baseline `origin/goat2` c9af820766 (2026-12-09). Observed: `scripts/react-compiler-bailouts.json` held 132 entries,
  30 of them in this lane's scope (`artifacts`, `providers`, `onboarding`, `requests`, `auth`, `settings/{routines,secrets,projects,general,bot}`
  and eight top-level `settings/*Page.tsx` files).
- Observed with `node scripts/react-compiler-bailouts.ts <files>`: 18 `try/finally` or `throw` inside `try`, 7 ref access
  during render, 3 `oxlint-disable react-hooks/exhaustive-deps` suppressions, 2 `[InferMutationAliasingEffects]`
  (computed-key rest destructuring in the bot drafts reducer).

## Decisions
- `try { A } catch { B } finally { C }` becomes `await (async () => { try { A } catch { B } })().finally(() => C)`, the
  pattern #4575 used: cleanup still runs on every path, rethrows and return values propagate (`return await` where the
  handler returns a value).
- A `throw` inside `try` moves into a module-level helper (AccountSignInSheet clipboard) or calls the catch's reporting
  directly (AddProjectCard clone and cancel), with the same messages, toasts and busy resets.
- Render-time "latest value" ref writes use `useLatestRef` (`apps/web/src/lib/useLatest.ts`); SourceControl's watch
  capability generation, read in render, is state.
- ProviderDetail keeps its `opened` ref as the once-only guard and mirrors opened flow ids into state for the labels;
  the "Open browser again" label now updates at once instead of on the next unrelated render.
- Artifact effects read `artifact`/`machine` through `useLatestRef`, so their dependency lists stay the same and the
  suppressions go.
- RemoteBotsScope's request sequencing lives in a module-level reader created once (first-render capture kept).
- `updateBotDraft` in `settings/bot/botSettingsModel.ts` serves BotSettings and BotsChannelsSettingsPage.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_perf_react_compiler_bailouts_batch1 | perf react-compiler lane | 30 bailouts above | 477213c55f (2026-12-09) |

## Verification Proofs
On 477213c55f:
- `node scripts/react-compiler-bailouts.ts` on the 29 touched files -> CLEAN.
- `pnpm check:ratchets` -> exit 0; react-compiler-bailouts 102 / 102, react-compiler-unlisted-bailouts 0 / 0;
  manual-memo-hooks 169, react-effect-hooks 194, casts-to-any 0, suppression-without-reason 0 (unchanged).
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `vitest run --project unit --maxWorkers=2` on the 61 test files that name a touched component -> 590 passed.
- `vitest run --project browser` on artifacts and providers browser tests -> 3 files, 11 tests passed.
- `python3 scripts/v1-lift.py --check` -> 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- NOT RUN: Playwright e2e and a manual pass in the packaged app (compiler-only refactor; no layout change).

## Open Gaps
- 102 bailouts remain in other lanes' directories (threads, agents, v1, host, sidebar, machines) and elsewhere.

