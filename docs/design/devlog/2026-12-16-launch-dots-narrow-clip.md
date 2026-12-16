# 2026-12-16: Keep Leading Active Launch-Group Dots Visible When Sidebar Is Narrow

- **Base SHA:** `054a92aa48059d372d8a1d42310e2d88529af6d8` (`origin/goat2`)
- **Problem:** In `apps/web/src/sidebar/Goat2SidebarLaunchGroup.tsx`, `[data-launch-dot-legend]` orders dots most-pressing first (`attention` amber → `working` blue → `failed` red → `finished` green), but used `justify-end` with `overflow-hidden`. When a narrow sidebar compresses the dot strip alongside a long fold summary (e.g., `1167 threads · 1 running`), CSS Flexbox overflows out the start (left) edge, slicing or hiding the leading active/attention dots while keeping trailing green finished dots visible.
- **Fix:** Change `justify-end` to `justify-start` on `[data-launch-dot-legend]` in `apps/web/src/sidebar/Goat2SidebarLaunchGroup.tsx`. `ml-auto` still pushes the dot strip flush right whenever all dots fit, and when narrow and clipped, the leading active/needs-you dots stay fully visible at the start edge while only trailing finished dots clip on the right.
- **Verification (RED → GREEN):**
  - `apps/web/src/sidebar/launchDotsNarrowClip.browser.test.tsx` (Chromium Light & Dark): failed RED on base (`activeRect.left = 114 < legendRect.left + 3 = 137.0625`), passed GREEN after fix (leading `working` and `attention` dots unclipped at `168px` width; all 8 dots right-aligned at `280px` width).
  - `apps/web/src/sidebar/failedMarks.test.tsx`: 5/5 pass.
  - Web gates: `oxlint`, `typecheck`, `check:i18n`, `check:parity`, `check-discipline.ts`, `check:ratchets`.
  - `NOT RUN:` full web unit suite, packaged desktop/mobile builds, opt-in CI labels (`ci:web`, etc. omitted per owner Fast-CI-only directive).
