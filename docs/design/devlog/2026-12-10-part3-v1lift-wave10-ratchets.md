# Part 3 TS: v1-lift wave 10 and memo / render-phase burndown (2026-12-10)

Lane TS-10 (Opus 5.5 with a Codex gpt-6.1-terra xhigh reviewer). Branch `goat2_part3-v1lift-wave10-ratchets`, base
`origin/goat2` @ `c7c64a0787` (after #5039, wave 9). `scripts/ratchets.json` and `docs/PROVENANCE.md` are left
untouched so parallel PRs cannot conflict; the coordinator lowers the ceilings after landing. No `useEffect` or
`useLayoutEffect` in `apps/web/src/v1/` is edited (Lane TS-Effects owns them).

## Counts (`pnpm check:ratchets` and `git grep` on base and head)

| Metric | Base `c7c64a0787` | Head |
|---|---|---|
| Non-test seam files importing `@goat/shared/*` or `@goat/client-runtime/*` (`git grep -lE` on `apps/web/src/v1/seam`) | 204 | 201 |
| `manual-memo-hooks` | 47 / 69 | 37 / 69 |
| `use-render-phase-calls` | 40 / 49 | 35 / 49 |
| `react-compiler-bailouts`, `react-compiler-unlisted-bailouts` | 0 / 0 each | 0 / 0 each |

## v1-lift wave 10

Four pure seam copies; each body behaves the same as `packages/v1` (comments rewritten, private helpers unexported):

| GOAT 2 file | GOAT 1 source (packages/v1) | Consumers moved off packages/v1 |
|---|---|---|
| `apps/web/src/v1/seam/components/pullRequest/pullRequestAnchor.ts` | `shared/src/pullRequestAnchor.ts` without `pullRequestDiffPathMatches` (no seam caller; needs `@noble/hashes`) | `components/pullRequest/PullRequestLinkPreview.tsx`, `components/pullRequest/pullRequestLinkSubject.ts` |
| `apps/web/src/v1/seam/components/chat/mediaKind.ts` | `shared/src/mediaPreview.ts` (`mediaKindFromPath`, `mediaMimeType` and the extension tables); video from the seam `goat2/composer/videoMime.ts` | `components/chat/markdownImageGallery.ts` |
| `apps/web/src/v1/seam/goat2/sidebar/launchLift.ts` | `shared/src/threadLaunchState.ts` (`ownLaunchLift`, `launchStateOfLift`, their types) | `goat2/sidebar/launchFoldFamilies.ts` |
| `apps/web/src/v1/seam/goat2/details/remainingPercent.ts` | `shared/src/usageLimits.ts` (`remainingPercent`) | `goat2/details/V1ThreadDetailsPopover.tsx` |

Tests (each compares against the GOAT 1 export): `pullRequestAnchor.test.ts` (parse, commit and anchor match over
2,688 generated links; review-anchor resolution cases), `mediaKind.test.ts` (6,630 generated paths and URLs),
`launchLift.test.ts` (every flag, status, delegated request and unseen mark: 1,404 inputs; every lift),
`remainingPercent.test.ts` (-50 to 150 in tenths plus NaN and infinities).

## Memo hooks (47 -> 37)

- `goat2/DeveloperSettingsScreen.tsx` `providerSummary`, `goat2/timeline/ThreadFind.tsx` `matches`,
  `goat2/sideChat/sideChatPort.ts` `key` (a string, so equal on every render either way).
- `goat2/changes/V1ChangesSurface.tsx` and `goat2/timeline/V1ThreadTimeline.tsx` `threadRef` (cached on `threadId`).
- `goat2/sidebar/ThreadSidebarList.tsx` `pinnedSortable` and `pinnedCollision` (both cached on `pinnedSortableKeys`,
  so the dnd-kit context keeps its identity as PERF-P0-05 needs).
- `threads/thread-mode/ThreadColumn.tsx` `outbox` and `pending`.
- `state/entities.ts` `useThreadShells`: the list is built by `threadShellsOf(cards, opensVersion)`, a call the compiler
  caches on both arguments, so a recorded open still rebuilds it.
- Tried and reverted: none. Left: `providers/Catalog.tsx` `items` (`catalog()` reads the locale implicitly, so only
  the hand-written `locale` dep keeps it fresh), and everything wave 9 kept for its stated reasons.

## useRenderPhase (40 -> 35)

- `goat2/forge/useViewedFiles.ts`: the field copy is a plain destructure (the compiler never caches a destructure).
- `components/sidebar/SidebarOpenSubagent.tsx`, `goat2/WorktreeTableSection.tsx`: the relative label's clock is the
  subscribed `useNowMinute` tick (as `RelativeTimeLabel` and `V1ThreadDetailsPopover` do), so labels move on each
  minute even when nothing else re-renders. Known edge (review P2, fixed forward if wanted): the floored minute can lag
  the wall clock by up to 59 s, so an event at 12:00:59 still reads "just now" at 12:02:00.
- `hooks/useForkPaletteItems.tsx`: the palette port's card is read through `useSyncExternalStore(subscribePalettePort, ...)`;
  React reads that snapshot on every render (the cards have no change event, as before) and also on a port swap.
- `assets/assetUrls.ts` `useAssetUrls`: the ref cache keyed on `(keys, version)` is `freshCachedUrls(keys, version)`,
  which the compiler caches on the same two inputs.
- Tried and reverted: `goat2/sidebar/RailMorePopover.tsx` initial geometry as a `useState` initializer (the compiler
  bails out: "Cannot access refs during render"); `assets/assetUrls.ts` `useAssetUrlState` freshness as
  `useDeadlinePassed(expiresAt - MIN_LIFE_MS)` (review P1: the deadline turned a shown asset to loading 60 s before
  expiry on an idle page, which unmounts a live `McpAppFrame` iframe or a playing `InlineAudioPreview`; the comment
  there now says why it has no timer).

## Review

Codex gpt-6.1-terra xhigh, read-only, on `111a1f7a00`: one P1 (the asset deadline above, fixed in the next commit) and
one P2 (minute-floor lag, recorded above). It checked the compiler output: `useViewedFiles` destructures on every render
and `useAssetUrls` caches on `(keys, version)`; no fresh-identity defect in the inspected output; lifted bodies match the
bundled `packages/v1/shared` sources.

## Verification (head, cc-05)

- `pnpm check:ratchets`: EXIT=0 with the counts above.
- `python3 scripts/v1-lift.py --check`: 1571 lifted, 228 bridges, 68 externals, 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `pnpm check:i18n`: 0 problems.
- `apps/web` `pnpm run typecheck` (both tsconfigs): EXIT=0.
- apps/web `pnpm test` (unit + unit-compiled) on `111a1f7a00`: 977 files passed, 6942 tests passed, 1 skipped, EXIT=0. After the review fix (`2cd2f9906d`): the 16 test files that cover `useForkPaletteItems` and the asset URL hooks, in both projects: 136 passed. Full rerun on `ab1b34f465` (the reviewed code plus the fix): 977 files passed, 6942 tests passed, 1 skipped, EXIT=0.
- `pnpm -r typecheck` (workspace concurrency 1) on `2cd2f9906d`: EXIT=0; `pnpm check:ratchets` on `2cd2f9906d`: EXIT=0, 37 / 35 / 0 / 0.
- NOT RUN: browser and perf Vitest projects (`test:browser`, `test:perf`), Playwright e2e, a real-client pass (no display on cc-05).

