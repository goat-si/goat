# Softer dark chat canvas

## Goal
The owner found the dark-mode main chat area (pure black `#020203`) harsh and tiring in long chats and asked for a
calmer dark canvas. Done: Bot Chat and Thread Chat sit on a soft slate charcoal `#0D1117` with the elevated dark
surfaces rebalanced above it, light mode unchanged, every text token still WCAG AA.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `0a3179bf651` (2026-12-11).
- Observed: the dark hierarchy lives in `apps/web/src/app.css` (`html.dark`), `apps/web/src/index.css` (`@variant dark` for
  the root and `[data-app-sidebar]`) and the dark `codeBackground` override in `apps/web/src/themePaletteColors.ts`, which
  feeds the generated `apps/web/public/live-visual-shell.html`.
- Observed: the Electron initial window color (`#171717`) and `apps/web/index.html` carry no pure black; the shared
  `@goat2/client` palette (used by mobile) is not on `#020203`, so neither changed.

## Decisions
- Well `#0D1117`; code well, composer, raised cards and bubbles `#161B22`; popovers and muted `#1C2128`; bot user bubble
  and popover selection `#262C36`; seg active `#21262D`; shell/rail `#090C11`; sidebar `#090D13` (owner brief).
- High-contrast dark override left as it was.
- Hover count labels (worker fold, routine filters) step from faint to muted ink on hover, because faint on the new
  `#1C2128` hover fill measured 4.36:1 (review P2).
- DESIGN.md dark column and contrast ratios now match `app.css` exactly.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-ui-softer-dark-chat-canvas` | softer dark canvas lane | PR #5285 | `9fd9e89133d` before this entry (2026-12-11) |

## Verification Proofs
- `apps/web` vitest darkModeSurfaces, remainingHexTokens, ProviderInstanceIconAndContentPolish, appearanceSettings,
  BotChat, BotChatPolish, ProviderGlyph, liveVisualShell -> pass (`2257e9b3526`).
- `apps/web` full unit project -> 1030 files; the only failure (stale generated live-visual-shell.html) regenerated and passing.
- `packages/shared` `pnpm test` -> 113 files, 1740 tests pass.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0.
- Playwright fake host (`?fake=bot-long-answer`, `?fake=1NEM-1`, 1440x900): painted dark canvas `rgb(2,2,3)` before ->
  `rgb(13,17,23)` after; light Bot Chat byte-identical, light Thread Chat differs only in the live timer digits;
  `e2e/timeline-worklog-contrast.spec.ts` passes in light and dark. Screenshots attached to PR #5285.
- Independent review (Codex `gpt-6.1-terra`, high) on `2257e9b3526`: APPROVE, no P0/P1; both P2s fixed in `9fd9e89133d`.

NOT RUN: packaged Electron app, mobile (shared palette unchanged), full CI lane.

## Open Gaps
- None known. Theme preview thumbnail `apps/web/src/components/settings/ThemePreviewCircles.tsx` still draws its own
  `#141416` dark swatch; it is a preview, not a chat surface.
