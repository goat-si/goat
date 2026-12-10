# Part 3 TS: v1-lift wave 8 and seam memo / render-phase burndown (2026-12-10)

Lane: Part 3 TS (Opus 5.5 with a Codex gpt-6.1-terra xhigh reviewer). Branch `goat2_part3-v1lift-ts-ratchets`, base
`origin/goat2` @ `079b148782`. `scripts/ratchets.json` is left untouched so parallel PRs cannot conflict; the
coordinator lowers the ceilings after landing. `docs/PROVENANCE.md` is left alone too (its rows are below).

## Goal

Fewer seam imports of packages/v1, fewer manual `useMemo`/`useCallback` calls and fewer `useRenderPhase` escape
hatches in apps/web, with no behavior change and React Compiler bailouts kept at 0/0.

## Counts (observed with `pnpm check:ratchets` and `rg` on base and head)

| Metric | Base `079b148782` | Head |
|---|---|---|
| Non-test seam files importing packages/v1 shared or client-runtime (`rg -l` on `apps/web/src/v1/seam`) | 236 | 233 |
| `manual-memo-hooks` | 69 / 69 | 60 / 69 |
| `use-render-phase-calls` | 47 / 49 | 45 / 49 |
| `react-compiler-bailouts`, `react-compiler-unlisted-bailouts`, `goat2-client-impure-imports` | 0 / 0 each | 0 / 0 each |
| `python3 scripts/v1-lift.py --check` | 1571 lifted, 228 bridges, 0 problems | unchanged |

## v1-lift wave 8

Three pure GOAT 1 helpers become seam-local copies (code identical to GOAT 1 @ `916b5ccc1b2`, checked with `cmp`
against `packages/v1`; comments rewritten):

| GOAT 2 file | GOAT 1 source @ `916b5ccc1b2` | Lines | Consumers moved off packages/v1 |
|---|---|---|---|
| `apps/web/src/v1/seam/goat2/composer/inlineSkills.ts` | `packages/shared/src/inlineSkills.ts` | 1-32 | `components/chat/SkillInlineText.tsx`, `goat2/composer/composerSkillSlashSources.ts`, `goat2/composer/composerTriggerSearch.ts`, `goat2/timeline/V1ThreadTimeline.tsx`, `goat2/timeline/ThreadFind.tsx` (the last four used raw relative `packages/v1/...` paths) |
| `apps/web/src/v1/seam/goat2/agents/agentDuration.ts` (adds `deriveSubagentElapsedMs`) | `packages/shared/src/orchestrationTiming.ts` | 1-20 | `components/chat/V2LifecycleRow.tsx` (its `formatDuration` was already local, wave 4) |
| `apps/web/src/v1/seam/goat2/terminal/projectScriptInput.ts` | `packages/shared/src/projectScripts.ts` | 127-134 | `goat2/terminal/projectScriptRun.ts` |

`deriveSubagentElapsedMs` keeps its `isOrchestrationV2WorkActive` import from `@goat/contracts` (the wire schema
package). None of the consumers is pinned in `scripts/v1-lift.d`. GOAT 1's `deriveActiveWorkStartedAt` and the rest of
`projectScripts.ts` stay in packages/v1 because no seam file uses them.

## Memo hooks (69 -> 60)

The 12 findings outside the seam were already audited and kept by `2026-12-10-react-compiler-memo-hygiene.md`. Of
the 57 seam findings, each candidate was removed and the file run through `oxc-transform-react` (the compiler apps/web
ships) to confirm the value lands in a cache block:

- Removed: `ComposerTriggerMenu` `groups` (moved below the last hook and the closed-menu early return),
  `V1ThreadRightPanel` `terminalLabels`, `terminalShortcutLabels`, `previewSessions`, `sideChatTabs`,
  `ThreadSidebarList` `finishPinDrag`, `handleRenameTitleChange`, `handleCancelRename`, `ComposerPromptEditor`
  `hasChipExtensions` (a boolean).
- Tried and reverted, because the compiler left them uncached: `ThreadFind` `matches` (moved below the last hook it
  merges with `selected`, so every next/previous step would rescan the thread), `DeveloperSettingsScreen`
  `providerSummary`, and both `steerOrder` memos (with no hook call left, `useSteerOrderedEntries` is no longer compiled).
  The rule seen: a value that later gets a method call (`.map`, `.findIndex`) is treated as possibly mutated, so its
  range stretches past the next hook and the compiler drops its cache.
- Kept on purpose: effect and `useSyncExternalStore` inputs (`ProviderUpdatesAction` `checkNewer`, `McpAppFrame`
  subscribe/snapshot), identity caches (`assetUrls` `keys`), callbacks returned from hooks
  (`useThreadComposerState`, `useComposerTriggers`, `assetUrls`), TipTap `extensions`, the sidebar ref callback
  `attachList` and the dnd-kit `pinnedSortable`/`pinnedCollision` (PERF-P0-05), `entities.ts` (hidden
  `opensVersion` input), `sideChatPort` `key` (a string the compiler does not cache), `V1ThreadTimeline` (`threadRef`
  feeds `openTurnDiff`, `projectedLines` has a hidden `webLocale` input), `V1ChangesSurface` `threadRef` (goes to
  the lifted `DiffPanel`).

## useRenderPhase (47 -> 45)

- `agents/MergeBackControl.tsx`: uncertain merge requests sit in a module map that changed outside React. The map now
  has a listener set notified after every set and delete, and `pending` comes from `useSyncExternalStore`. Before, a
  second row of the same fork kept a stale `pending` until something else re-rendered it; the new test in
  `MergeBack.component.test.tsx` fails on the old code (row b still enabled) and passes now.
- `device/DeviceAuthModal.tsx`: the setup guide link reads `document.documentElement.lang` through
  `useSyncExternalStore(subscribeWebLocale, ...)`. Behavior-neutral: `useWebT` already re-rendered the modal from the
  same subscription; the new test (link follows a lang change while open) passes on both.
- The remaining seam calls read refs, module caches or the clock on purpose. Merging adjacent calls was rejected: it
  lowers the count without removing any render-time read.

## Review

Codex gpt-6.1-terra xhigh, round 1: PASS, no P0/P1. It re-ran the compiler on every removed value and confirmed the
cache keys, the store snapshot stability and notify ordering, GOAT 1 parity, and 0 bailouts in 21 files. P2 notes, kept
as fix-forward: `ComposerTriggerMenu` `groups` is now cached with the whole menu block (it regroups when
`highlightedIndex` or another menu prop changes; one linear pass over a short list, and the list re-renders then
anyway); in the uncompiled `unit` Vitest mode the sidebar rename handlers are new each render (extra row renders only).

## Verification

See the PR for the final head. Commands: focused Vitest on the new and touched tests (wave 8: 68 passed; three
mutations, namely first-wins lookup, the zero clamp and the leading space, each failed the tests);
`vitest run --project unit --project unit-compiled` in apps/web; `NODE_OPTIONS=--max-old-space-size=6144 pnpm -r
typecheck` (the default Node heap ran out in apps/web's first `tsc` on this machine); `pnpm check:ratchets`;
`node scripts/react-compiler-bailouts.ts <touched files>` (CLEAN); `pnpm check:i18n`; `python3 scripts/v1-lift.py
--check`; `node scripts/check-discipline.ts origin/goat2 HEAD`.

NOT RUN: browser-mode Vitest (`*.browser.test.tsx`), Playwright e2e, a manual pass in the running app (no visible
change is expected).
## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part3-v1lift-ts-ratchets` | Part 3 TS lane | wave 8 lift (`bbb3a04e15`), memo/render-phase burndown (`53939413e8`), this devlog | see PR (2026-12-10) |

## Open Gaps

- Ceilings: after landing, lower `manual-memo-hooks` to 60 and `use-render-phase-calls` to 45 in `scripts/ratchets.json`
  (coordinator).
- Seam memo hooks left: most guard effect inputs, identity caches or values the compiler leaves uncached; the next step
  for `ThreadFind`, `DeveloperSettingsScreen` and `steerOrder` is a split that lets the compiler cache them (e.g. the
  match list in its own component or hook with no later method call), checked in the compiled output.
- Seam `useRenderPhase` calls left (43): each needs its ref or module cache turned into a subscribed store, as done
  for `MergeBackControl`; `PrMilestone`/`PrAssignees` (per-port entry cache) are the closest candidates.
