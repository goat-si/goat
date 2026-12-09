# Part 3 client core extraction wave

## Goal
Shrink the web host client (`host-client-lines`, 156 after #4954 and #4968) by moving the next pure pieces into `@goat2/client` and trimming the facade, with zero behavior change, `goat2-client-impure-imports` at 0/0 and `react-compiler-bailouts` at 0/0.

## Baseline & Audit Evidence
- Baseline `origin/goat2` 9a7c49acb2 (2026-12-10): `apps/web/src/host/client.ts` 81 lines, `client/cache.ts` 26, `client/hostClient.ts` 12, `client/platform.ts` 37.
- Observed: `client/cache.ts`, `client/hostClient.ts` and `client/platform.ts` only bind browser globals (localStorage, window, document, animation frames, performance) to the shared core; they stay in Web.
- Observed: most of the facade's 81 lines re-exported `@goat2/client` names, and most of those had no importer through `host/client.ts`; 14 more were imported only outside `apps/web/src/v1/`.
- Observed: `apps/web/src/host/sendTrace.ts` held a pure ring buffer and payload sanitizer next to the SHA-256 digest and the page clocks; `remoteThreadContextUnsupportedError` held a pure machine-label scan next to its `webT` copy.

## Decisions
- New `packages/goat2-client/src/sendTrace.ts`: `SendTraceEvent`, `SendTraceInput`, `sanitizeSendTraceEvent` and `createSendTraceLog` (digest and clocks injected, capacity 200), exported via `exports/connection.ts`. Web `sendTrace.ts` keeps its five exports and binds SHA-256, `Date.now` and `performance.now`.
- `remoteThreadContextMachineNames` joins `hasRemoteThreadContextRecord` in `composerContext.ts`, exported via `exports/settings.ts`; the web refusal keeps its signature and copy.
- The facade keeps only `HostClient`, `localStorageCache`, `newId` and the 13 types that `apps/web/src/v1/` still imports through it (that tree is untouched). Names with Web importers outside `v1/` are now imported from `@goat2/client` at those 19 files; names with no importer are dropped, as are the cache file's unused constant re-exports.
- `scripts/ratchets.json` stays untouched; `host-client-lines` reports LOWERABLE until the ratchet owner lowers it.
- A-Gate and C-Gate: codex gpt-6.1-terra at xhigh.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p3-client-core-wave | Part 3 client core | send trace, machine names, facade trim | see PR (2026-12-10) |

## Verification Proofs
- `host-client-lines`: 91 / 156 (client.ts 21, client/cache.ts 21, client/hostClient.ts 12, client/platform.ts 37).
- `pnpm --filter @goat2/client test` (Node 26.12.1): 86 files, 712 tests passed. `pnpm -r typecheck`: exit 0.
- `apps/web` Vitest over `src/host`, `src/notifications`, `src/inbox`, `src/agents`, `src/desktop` and the provider port tests: all passed.
- `pnpm check:ratchets`: pass, impure imports 0/0, React Compiler bailouts 0/0. `pnpm check:i18n`: 0 problems. `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- NOT RUN: full CI suite (manual batch only); packaged app run (no visual or runtime change).

## Open Gaps
The remaining facade names are imported through `host/client.ts` by `apps/web/src/v1/`. Moving those importers to `@goat2/client` belongs to the v1-lift lane and would cut about 15 more lines.
