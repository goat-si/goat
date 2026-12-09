# 2026-12-10 web hook ratchets (Part 3 web performance)

Branch `goat2_p3-web-hook-ratchets`, based on `goat2` 7e9d94acbf.

## What changed

- Nine Settings pages (About, Appearance, Developer, Devices, General, Memory, Notifications, Shortcuts, Storage) each
  carried the same `useLayoutEffect` that points the lifted v1 router seam at the page and back to Providers on unmount;
  five were unjustified. They now call one hook, `apps/web/src/settings/useSettingsV1Location.ts`, which holds the one
  justified effect. Order and cleanup per page are unchanged (same layout effect, same deps, same cleanup path).
- Removed nine manual memo hooks that React Compiler already caches with the same or finer deps:
  `AgentsVirtualList` (3), `AgentsSurface` (1), `DeveloperSettingsPage` (1), `BotFaceV1` (1), `ThreadColumn` (3:
  `timelinePrompts`, `sideDraftAdapter`, `statusBanners`).
- Ceilings: `react-effect-hooks` 169 -> 164, `manual-memo-hooks` 83 -> 74 (measured).

## Audit notes (removals tried and kept)

Each removal was checked in the compiled output of oxc-transform-react (the compiler the app ships). Kept as manual
memos because the compiler does not cache them, or an uncompiled `unit` Vitest test depends on their identity:

- `useSteerOrderedEntries` (steerOrder.ts): with no hook call left the compiler skips the function.
- `ThreadFind` `matches`, `DeveloperSettingsScreen` `providerSummary`, `ThreadColumn` `outbox` and `pending`: left
  uncached in compiled output.
- `McpAppFrame` subscribe/getSnapshot, `ProviderUpdatesAction` `checkNewer`, `PressureHoldBanner` store: compiled output
  caches them, but the uncompiled `unit` project asserts stable identity.
- `useMemoryDreamReview` `reload`/`resolve`: uncompiled, a fresh `reload` re-subscribes the memory status watch every
  render and the regressions test loops forever.

Lesson for later batches: the `unit` Vitest project runs every test without the compiler, so a memo can go only when no
uncompiled test or uncompiled caller depends on its identity.

## Verification

- `pnpm --filter @goat2/web typecheck`: pass.
- Vitest (`unit` and `unit-compiled`), 30 files covering every touched module: 228 passed.
- `pnpm check:ratchets`: pass; react-effect-hooks 164/164, manual-memo-hooks 74/74, react-compiler-bailouts 0/0.
- `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- Review: Codex gpt-6.1-terra xhigh, round 1 PASS (no P0/P1); P3 noted: AgentsVirtualList recomputes its order on search
  keystrokes (search shows only past the agent threshold; O(n)).

NOT RUN: browser Vitest project (`AgentsSurface.browser.test.tsx`), full workspace CI.
