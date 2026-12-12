# Lighter dark-mode chat canvas

Base: `1733317a5609e337c8e168babab8f37d163c370b` (`origin/goat2`).

The owner found the dark center chat canvas too dark to read for long (`#0D1117`, barely off the `#090C11` / `#090D13` chrome). The dark ladder moves up one step at every level, keeping the order shell < sidebar < canvas < elevated < popover < bubble, the slate hue, and light and high-contrast modes unchanged.

| Surface (tokens) | Old | New |
|---|---|---|
| Shell, rail (`--surface-shell`, `--goat2-bg`, `--goat2-rail`) | `#090C11` | `#0E1117` |
| Sidebar (`--surface-sidebar`, `--goat2-sidebar`) | `#090D13` | `#11151C` |
| Chat canvas (`--surface-well`, `--goat2-canvas`, `--goat2-surface`) | `#0D1117` | `#171B22` |
| Elevated (code well, composer, user bubble, bevels, inputs, message, seg track, sidebar muted) | `#161B22` | `#1F252F` |
| Popover, muted (`--surface-popover`, `--goat2-popover`, `--goat2-surface-muted`, effort track) | `#1C2128` | `#272D38` |
| Bot user bubble, popover selected | `#262C36` | `#2F3540` |
| Segment active | `#21262D` | `#2A303A` |
| Toggle off | `#30363D` | `#3A404A` |
| Strong border, effort fill | `#3D444D` | `#474E58` |
| Faint text (`--fg-faint`, `--goat2-faint`, v1 placeholder) | `#84848C` | `#8E919C` |
| Overlay surface / dialog / tooltip (`popupPolish.css`, the inline details card) | `#161618` / `#111113` / `#1C1C1F` | `#202023` / `#1B1B1E` / `#27272B` |

The lifted v1 stylesheet (`apps/web/src/index.css` dark variant and its sidebar), the default dark palette's code background (`themePaletteColors.ts`), the generated `public/live-visual-shell.html`, the onboarding fallbacks and `DESIGN.md`, `AGENTS.md` and the design-system reference follow the same values.

Contrast (WCAG, canvas / shell; old in brackets): primary `#F1F2F4` 15.41 / 16.87 (16.89 / 17.48), secondary `#CFD2DA` 11.42 / 12.49, muted `#9EA3B0` 6.84 / 7.49, faint `#8E919C` 5.49 / 6.01 (`#84848C` would drop to 4.15 on the composer). On the elevated `#1F252F`: primary 13.75, secondary 10.18, muted 6.10, faint 4.90. On the popover `#272D38`: muted 5.48; on the user bubble `#2F3540`: muted 4.88. Shiki's `goat-dark` theme is lifted to 4.5:1 against luminance 0.037; the new code well is 0.018. The bubble steps hold the CIE L* floors (user vs canvas 12.4, user vs bot 7.5).

Verification:

- `apps/web/src/threads/darkModeSurfaces.test.ts` gains a ladder test: luminance order across the six steps, primary >= 11, secondary >= 8 and muted >= 4.5 on the canvas, code well, popover and bubble, faint >= 4.5 on the canvas and the composer, and the v1 stylesheet's dark tokens equal to the app.css ladder. With faint at the old `#84848C` it fails (4.15 on the composer).
- Pinned values updated in `darkModeSurfaces`, `remainingHexTokens`, `ProviderGlyph`, `ProviderInstanceIconAndContentPolish`, `popupPolish.browser` and `BotChatGrokRhythm.browser` (its dark canvas ceiling moves from luminance 0.01 to 0.02; the new canvas is 0.0108). 23 token, theme, appearance and bubble files: 241 tests passed (two files that failed only in that loaded run passed alone three times).
- Pixel probe of 1440x900 dark captures (`?fake=worktree-handoff`), before -> after: shell `#090C11` -> `#0E1117`, sidebar `#090D13` -> `#11151C`, canvas `#0D1117` -> `#171B22`, composer `#161B22` -> `#1F252F`, details card `#161618` -> `#202023`.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.

NOT RUN: mobile (`apps/mobile` keeps its own palette, DESIGN.md 10.2).
