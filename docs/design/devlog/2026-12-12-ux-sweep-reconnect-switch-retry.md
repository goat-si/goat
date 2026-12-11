# UX Sweep Batch 1 — Reconnect Recovery, Multi-Machine Host Switch & Retryable Error States

## Goal
Fix 6 user-visible web interactive regressions in Range 4 (reconnect recovery, multi-machine host switching, dead-end error states without Retry, and orphaned loading states) with zero file overlap against open PRs or active redesign lanes.

## Baseline & Audit Evidence
- Baseline commit: `d00f54238d3` (`origin/goat2`, 2026-12-12).
- Confirmed by RED-first unit tests on the baseline commit:
  1. `apps/web/src/settings/GithubAppSignInCard.tsx`: status failure rendered a dead-end alert without Retry and never reloaded on WebSocket reconnect; swapping `HostProvider` clients kept the previous host's `appName` and `error` on screen while the new host loaded.
  2. `apps/web/src/usage/useScopedUsageLedger.ts` + `apps/web/src/usage/UsageMode.tsx`: `answers`/`pending` maps were keyed only by target string (`fleet`/`machine:<id>`), leaking Host A's cached ledger across `client` swaps; failed reads stayed stuck after reconnect.
  3. `apps/web/src/settings/memory/RemoteMemoryScope.tsx`, `apps/web/src/settings/bot/RemoteBotsScope.tsx`, `apps/web/src/settings/SecuritySystemSettingsPage.tsx`: all three wrappers froze `hostCtx.client` / `transport` in `useState(() => ...)`, keeping commands bound to a stale/closed primary host across `HostProvider` swaps when the scoped peer `nodeId` stayed identical.
  4. `apps/web/src/settings/ArchivedThreadsPage.tsx`: mounting offline (`hostConnected === false`) or disconnecting mid-fetch left `loadingDeleted = true` spinning indefinitely.
  5. `apps/web/src/settings/BotsChannelsSettingsPage.tsx`: cold-start offline rendered `[data-bot-settings-loading]` indefinitely alongside `[data-offline-banner]` because `loading` was not gated on `online`.
  6. `apps/web/src/forge/V1PullRequestsSurface.tsx` + `apps/web/src/forge/V1PullRequestDetailSurface.tsx`: toggling `visible={false}` or losing `enabled` mid-fetch cancelled the promise without clearing `loading = true`, orphaning the skeleton/spinner.

## Decisions
- Added `apps/web/src/host/useHostConnectionEpoch.ts` backed by `HostClient.subscribeConnection` and `disconnectCount` so reconnect recovery wakes synchronously without `requestAnimationFrame` coalescing (catching same-frame and background-tab drop/reconnect cycles).
- Kept PR strictly disjoint from open PRs (`#5310`, `#5301`, `#5300`, `#5306`, `#5297`, `#5288`, `#5085`).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/ux-sweep-reconnect-switch-retry` | UX sweep lane | Range 4: reconnect, host switch, retryable errors, orphaned spinners | pending commit (2026-12-12) |

## Verification Proofs
- RED-first unit run on `d00f54238d3`: all new regression assertions failed before the fix.
- GREEN targeted unit tests (7 files, 39/39 tests): `pnpm --filter @goat2/web exec vitest run --project unit src/settings/GithubAppSignInCard.test.tsx src/usage/useScopedUsageLedger.test.tsx src/settings/memory/RemoteMemoryScope.test.tsx src/settings/ArchivedThreadsPage.test.tsx src/settings/BotsChannelsRemote.test.tsx src/settings/SecuritySystemRemote.test.tsx src/forge/V1PullRequestDetailSurface.test.tsx` — 39 passed, 0 failed.
- Browser screenshot verification (`GithubAppSignInCard.browser.test.tsx`, 8/8 light & dark including `error-retry` light & dark): passed.
- `pnpm check:i18n`: 9 languages, 9445 keys, 0 missing, 0 problems.
- `pnpm check:ratchets`: PASS (0 regressions, 0 react-compiler-bailouts, 141/141 react-effect-hooks).
- Independent C-Gate review (Codex `gpt-6.1-terra` high): Round 1 `REQUEST_CHANGES` (1 P1 on `RemoteMemoryScope` intermediate render binding + 1 non-blocking note on `useScopedUsageLedger` same-frame reconnect); both addressed and verified -> Round 2 `APPROVE`.
- `pnpm --filter @goat2/web typecheck`: verified clean on final head.
- `node scripts/check-discipline.ts HEAD^1 HEAD`: verified `discipline: 0 finding(s)`.
- `NOT RUN:` Rust workspace tests / mobile suites (changes are strictly under `apps/web/src` and `docs/design/devlog/`).

## Open Gaps
- Range 4 items overlapping open PRs or active redesign lanes (`Workspace.tsx` `#5085`, `BotSettings.tsx` `#5297`, `ArtifactViewer.tsx` `thr_1138c881`) deferred until those land.
