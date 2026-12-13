# OS-Native Surface Material, Typography, Scrollbars & Keybinding Chrome

- **Date:** 2026-12-14
- **Lane:** `OS-Design-A`
- **Class:** C3 (shared platform attribute contract, OS-native typography/rendering, window material chrome, scrollbar/selection styling, and shortcut keycap formatting across macOS, Windows, Linux, and Web)
- **Base:** `origin/goat2` (`2a3a8a6916`)

## 1. Plan & Audit Findings

### Reference & Codebase Audit (T3 Code / Orca Parity)
- T3 Code (`pingdotgg/t3code`) and Orca (`stablyai/orca`) separate Electron OS chrome cleanly via root-level platform attributes, CSS custom properties for typography/surfaces, OS-scoped window material guards (vibrancy on macOS, solid/Fluent neutral chrome without broken CSS `backdrop-filter` on Windows, opaque GTK/Wayland-safe surfaces on Linux), slim non-intrusive scrollbars on Windows/Linux, and platform-aware shortcut formatting.
- Current GOAT 2 gaps found during audit:
  1. **No canonical `data-platform` root attribute:** `document.documentElement` never receives `data-platform="darwin" | "win32" | "linux" | "web"` at boot; components inspect `navigator.platform` or `window.goat2Desktop?.platform` ad-hoc.
  2. **Single undifferentiated font stack & smoothing:** `apps/web/src/app.css` uses one `-apple-system, BlinkMacSystemFont, "Inter Variable", "Segoe UI", system-ui, sans-serif` stack across all OSes, and `applyAppearanceFontVariables` sets inline `-webkit-font-smoothing: antialiased` on `<html>` by default (`fontSmoothing: true`), which washes out ClearType text on non-Retina Windows and ignores Linux Hangul/Latin line-height tuning.
  3. **Window material / liquidGlass leaks:** `apps/web/src/desktop/windowMaterial.css` and `apps/web/src/appearance/liquidGlass.css` are in `v1-lift-manifest.json`'s `css` list (scoped to `[data-v1-body]` by PostCSS) and currently apply transparent backgrounds + `backdrop-filter: blur(...)` to `windows-mica` without guarding Windows or Linux against broken glass/transparency glitches.
  4. **Thick classic Chromium scrollbars on Windows/Linux:** Native GOAT 2 scroll areas rely on `scrollbar-width: auto` everywhere; macOS gets native overlay scrollbars, while Windows/Linux desktop get bulky default Chromium scrollbars. (`apps/web/src/shell/overlayScrollbars.browser.test.ts` and `apps/web/e2e/overlay-scrollbars.spec.ts` assert `scrollbar-width: auto` on `darwin`/`web`.)
  5. **Shortcut keycap audit:**
     - In-scope (`apps/web/src/shortcuts/`, `apps/web/src/desktop/snapShot.ts`): `shortcuts/` only has `dispatcher.ts`, while `snapShot.ts` implements its own local `formatSnapShotShortcutLabel`. Consolidating into `apps/web/src/shortcuts/platformShortcuts.ts` backed by `apps/web/src/lib/platform.ts` gives a canonical single source of truth with zero stray `⌘`/`⌥`/`⇧`/`⌃` on Windows/Linux.
     - Out-of-scope follow-ups identified (NOT touched due to strict disjoint scope):
       - `apps/web/src/features/stage/stageModel.ts:85` (`MODIFIER_SYMBOLS` always formats `cmd+shift+s` as `⌘⇧S` regardless of OS).
       - `apps/web/src/components/diffs/DiffCommentAnnotation.tsx:163` (literal `"⌘/Ctrl Enter to send"`).

### Disjoint Scope (Allowlist Only)
- `apps/web/src/lib/platform.ts`, `apps/web/src/lib/platform.test.ts`
- `apps/web/src/shortcuts/platformShortcuts.ts`, `apps/web/src/shortcuts/platformShortcuts.test.ts`
- `apps/web/src/desktop/windowMaterial.css`, `apps/web/src/desktop/OlderHostBanner.tsx`, `apps/web/src/desktop/useDesktopBridges.ts`, `apps/web/src/desktop/snapShot.ts`
- `apps/web/src/appearance/liquidGlass.css`, `apps/web/src/appearance/AppearanceGuard.tsx`, `apps/web/src/appearance/osNativeDesign.browser.test.tsx`
- `apps/web/src/app.css`
- `docs/design/devlog/2026-12-14-os-native-design-tokens.md`

## 2. Dual A-Gate Review (2x `antigravity / gemini-4-neon`)

Both independent reviewers (`A1` CSS Cascade/Platform Contract, `A2` OS Parity/Keycaps/Ratchets) returned `CHANGES_REQUIRED` with aligned P0/P1 findings, all resolved before Build:

- **P0-1 (Inline `-webkit-font-smoothing: antialiased` on `<html>`):** `applyAppearanceFontVariables()` (`appearanceFonts.ts:111`) writes inline `-webkit-font-smoothing: antialiased` by default (`fontSmoothing: true`). Resolved in `apps/web/src/app.css` with `html:is([data-platform="win32"], [data-platform="linux"]) { -webkit-font-smoothing: auto !important; }` so ClearType / FreeType wins over inline smoothing without modifying out-of-scope `appearanceFonts.ts` or regressing `typographySettings.test.tsx:245`.
- **P0-2 (PostCSS `[data-v1-body]` scoping & `lift-entry.css` blur cascade):** `windowMaterial.css` and `liquidGlass.css` are in `v1-lift-manifest.json`'s `css` list, so `v1-css-scope.js` rewrites `html[...]` there to `[data-v1-body][...]`. Resolved by putting live global `html[data-platform=...]` material, frame hairline, and `backdrop-filter: none` guards (outranking `lift-entry.css:775-784`) in unscoped `apps/web/src/app.css`, while also hardening `windowMaterial.css` and `liquidGlass.css` to remove `windows-mica` blur/transparency and gate vibrancy strictly to macOS. `[data-main-well]` keeps zero `box-shadow` / zero `backdrop-filter` (`DESIGN.md` §3.1).
- **P0-3 (Linux CI `overlayScrollbars` & Chromium `::-webkit-scrollbar` spec):** Resolved by setting `data-platform="darwin" | "win32" | "linux"` for Electron desktop (`window.goat2Desktop?.platform` / `window.desktopBridge?.platform`) and `data-platform="web"` for browsers (keeping Linux CI `overlayScrollbars.browser.test.ts` and `e2e/overlay-scrollbars.spec.ts` 100% green), and scoping `scrollbar-width: thin` strictly to `html:is([data-platform="win32"], [data-platform="linux"])` inside `@layer base` excluding `iframe, [data-v1], [data-v1] *, diffs-container, file-tree-container, [data-rail-nav-scroll=""]` so `[data-v1]` keeps its 6px WebKit scrollbar and zero `clientWidth` shift occurs on hover/scroll.
- **P0-4 / P1-4 / P1-5 (Unwired-seam orphan exports, `L2-kit` layer purity, frozen `useEffect` ratchets):** `apps/web/src/lib/platform.ts` stays a dependency-free `L2-kit` leaf; every runtime export in `lib/platform.ts` and `shortcuts/platformShortcuts.ts` has a real production consumer in the allowlist; zero new `useEffect` / `useLayoutEffect` hooks are added (reusing module-init SSR-safe boot in `OlderHostBanner.tsx`, existing `mountAppearanceGuard()` in `AppearanceGuard.tsx`, and existing mount `useEffect` in `useDesktopBridges.ts:413`).
- **P1-1 / P1-6 (`[data-v1]` font shadowing & `Pretendard-Bold` 700-only trap):** Bare `"Pretendard"` is excluded from `--font-sans`; `--goat2-os-font-sans`, `--goat2-os-font-mono`, and `--goat2-os-line-height` are threaded through `body`, `code, pre, kbd:not([data-slot="kbd"]), samp`, `.goat2-code-well`, and unlayered `[data-v1]` while preserving user inline `--font-sans`/`--goat2-font-sans` overrides.
- **P1-3 (`AppearanceGuard.tsx` closed Shadow DOM zero-custom-property invariant):** `GUARD_CSS` reads zero CSS custom properties; OS font stack literal is chosen statically in JS from `resolveHostOs()` at shadow creation time.
- **P1-7 (Platform vocabulary & literal `+`/glyph normalization):** `normalizePlatform()` handles `"darwin"|"win32"|"linux"`, `"macOS"|"Windows"|"Linux"`, and `"MacIntel"|"Win32"|"Linux x86_64"`. `platformShortcuts.ts` handles literal `+` (`CommandOrControl++`) and translates raw macOS glyphs (`⌘`/`⌥`/`⇧`/`⌃`) into `Ctrl`/`Alt`/`Shift` on non-macOS while preserving `formatSnapShotShortcutLabel`'s exact signature and outputs.

## 3. Build, Verification & Screenshots

### RED -> GREEN Proof
- **RED:** `pnpm --filter @goat2/web exec vitest run --project browser src/appearance/osNativeDesign.browser.test.tsx` failed `3 / 3` on unmodified `origin/goat2` (`fontFamily` missing `"SF Pro Text"`, `win32` `scrollbarWidth` was `"auto"` instead of `"thin"`, `--goat2-platform-material` was `""`).
- **GREEN (Chromium Browser):** `pnpm --filter @goat2/web exec vitest run --project browser src/appearance/osNativeDesign.browser.test.tsx src/appearance/AppearanceGuard.browser.test.tsx src/shell/overlayScrollbars.browser.test.ts src/sidebar/ThreadSidebarScrollbar.browser.test.tsx` -> **4 files, 20 / 20 passed** (`osNativeDesign` 4/4, `AppearanceGuard` 1/1, `overlayScrollbars` 13/13, `ThreadSidebarScrollbar` 2/2).
- **Unit Tests:** `pnpm --filter @goat2/web exec vitest run --project unit src/lib/platform.test.ts src/shortcuts/platformShortcuts.test.ts src/desktop/snapShot.test.ts src/desktop/useDesktopBridges.test.ts src/desktop/OlderHostBanner.test.tsx src/appearance/themeBoot.test.ts src/typographySettings.test.tsx` -> **7 files, 51 / 51 passed**.

### Full Gates
- `pnpm -r typecheck` -> exit `0` (all 22 workspace projects).
- `pnpm lint:oxlint` (all 9 changed/new TS/TSX files) -> **0 warnings, 0 errors**.
- `pnpm check:i18n` -> **0 missing keys, 0 problems, 0 hard-coded UI text**.
- `pnpm check:ratchets` -> exit `0` (**0 regressions**, `ts-orphan-exports-and-stubs` 0 new orphans, `frontend-layer-violations` 0/0, `react-effect-hooks` & `react-effect-hooks-justified` unchanged).
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` -> exit `0` (`entry JS: 4,839,529 B raw, 1,423,810 B gzip`, `entry bundle check passed`).
- `NOT RUN:` Full Rust `cargo test --workspace` and `apps/mobile` simulator E2E (strictly TS/CSS web-only change; `crates/**` and `apps/mobile/**` untouched).

### Cross-OS Chromium Visual Verification (`1440×900`, Light & Dark)
- Verified live built `apps/web/dist` across simulated Electron `darwin`, `win32`, and `linux` profiles in Light & Dark modes (`macos-light/dark`, `windows-light/dark`, `linux-light/dark`, plus `macos/windows/linux-shortcuts-dark`):
  - `darwin`: `data-platform="darwin"`, `SF Pro Text` + `Apple SD Gothic Neo`, `-webkit-font-smoothing: antialiased`, `macos-vibrancy`, `10px` corner token, `⌘`/`⌥`/`⇧` keycaps (`⌘N` on `+ New chat`, frosted dialog backdrop).
  - `win32`: `data-platform="win32"`, `Segoe UI Variable Text` + `Malgun Gothic`, ClearType `-webkit-font-smoothing: auto`, `windows-fluent`, `8px` corner token, `1px` outer window frame hairline, zero `backdrop-filter` blur, `Ctrl`/`Alt`/`Shift` keycaps (`Ctrl+N` on `+ New chat`, zero stray `⌘`).
  - `linux`: `data-platform="linux"`, `Inter` + `Noto Sans KR` + `Noto Sans CJK KR`, `-webkit-font-smoothing: auto`, `line-height: 1.55` (`24.8px`), `linux-gtk`, `0px` corner token, opaque background + `1px` outer window frame hairline, zero `backdrop-filter` blur, `Ctrl`/`Alt`/`Shift` keycaps (zero stray `⌘`).
  - `[data-main-well]` verified `backdropFilter: "none"` and `boxShadow: "none"` across all 6 profiles (`DESIGN.md` §3.1).

## 4. Dual C-Gate Review (2x `antigravity / gemini-4-neon`)

### Round 1 Findings (on `067cff7763`, both resolved before PR)
- **C1 P1-1 (`app.css:386-387`):** `::before` pseudo-elements inside `:is(...)` were dropped by CSS Selectors Level 4 / LightningCSS. Fixed by hoisting `[data-slot="composer-shell"]::before` and `[data-slot="composer-context-strip"]::before` outside `:is(...)` as top-level selectors and verifying `[data-slot="composer-shell"]::before` `backdropFilter === "none"` in Chromium.
- **C1 P1-2 (`app.css:402-409`):** Unlayered `background-color: ... !important` lost to Tailwind `@layer utilities` `.alert-glass` (`background: linear-gradient(...) !important`) under CSS Cascade Level 5, and `.dialog-glass` flattened dark dialog elevation. Fixed by moving opaque `.alert-glass` / `.surface-glass` / `.dialog-glass` / `.dropdown-glass` guards into `@layer base` using `background: ... !important` with `--goat2-overlay-dialog-surface` and `--goat2-overlay-surface-solid`, verified in Chromium (`alertGlass` `backgroundImage === "none"`).
- **C1 P2-1 / P2-3 / P2-4:** Kept `[data-slot="kbd"]` borderless (preserving `lift-entry.css` & `popupPolish.browser.test.tsx`), wired `--font-sans` / `--font-mono` on `:root` to `--goat2-os-font-sans` / `--goat2-os-font-mono`, and removed unused `--goat2-scrollbar-thumb-hover`.
- **C2 P1-1 (`platformShortcuts.ts`):** Handled standalone `"+"`, collapsed consecutive `+` separators cleanly (`CommandOrControl+++` -> `Ctrl++`, `Ctrl+++K` -> `Ctrl+K`), and removed unreachable `" ": "Space"` key entry.
- **C2 P1-2 / C1 P2-2 (`platform.ts` & `platformShortcuts.ts`):** Honored explicit `env.platform: "web"` (ignoring desktop `data-platform`/bridge), fixed live desktop/UA-hint override precedence in `resolveHostOs()`, and made `"web"` matching case-insensitive in `resolveShortcutIsMac()`.
- **C2 P2-1 / P2-2:** Expanded unit tests in `platform.test.ts` and `platformShortcuts.test.ts` plus `web` font stack, Linux mono stack, `.alert-glass`, and `composer-shell::before` assertions in `osNativeDesign.browser.test.tsx`.

### Round 2 Verification (commit `ffeb674481`)
- Re-ran all Chromium browser tests (`20/20`), unit tests (`51/51`), `typecheck`, `oxlint` (`0` warnings/errors), `check:i18n`, `check:ratchets` (`0` regressions), `web build && check-entry-bundle.mjs` (`4,839,638 B` raw / `1,423,813 B` gzip), `node scripts/check-discipline.ts origin/goat2 HEAD` (`0 findings`), and refreshed all 6 cross-OS Chromium screenshots.
- **Reviewer C1 (`antigravity / gemini-4-neon`):** `PASS` (0 P0, 0 P1, 0 P2; verified compiled CSS bundle & disjoint scope).
- **Reviewer C2 (`antigravity / gemini-4-neon`):** `PASS` (0 P0, 0 P1, 0 P2; verified shortcut tokenizer, platform env precedence, Chromium tests, and devlog hygiene).
