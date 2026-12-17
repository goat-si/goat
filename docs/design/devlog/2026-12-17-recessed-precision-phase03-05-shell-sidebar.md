# GOAT 2 Recessed Precision — Wave 1 Lane A (Phases 03–05: Flush-Dock Shell, Concentric Terminals Tray, Sidebar Keycap & 4-State Separation)

## Goal

Execute **Phases 03, 04, and 05** of the GOAT 2 Recessed Precision overhaul stacked on Phase 02 (`origin/goat/3246e04a`, `b1c1d8a38f83`), with strict zero-overlap parallel write boundaries against sibling Wave 1 lanes:

1. **Phase 03 — Flush-Dock Shell & Double Bottom-Left 14px Curve (`INV-04`):** Replace hardcoded `14px` well radii with `var(--well-radius)` across `ThreadFrame`, `P.Frame` (`2R-1.tsx`), and popout chrome, wire `var(--well-rim-top)` catchlights, and eliminate the bottom-left 14px wedge mismatch in `ThreadFrame` via a zero-DOM CSS background on `[data-chat-column]` matching `--surface-sidebar` seamlessly in Light and Dark.
2. **Phase 04 — Secondary Sidebar Bottom Finish (`Terminals` Tray, `INV-05`):** Remove the full-width `border-top` cut line in `mux.css` that collided with the 14px bottom-left arc, style `Terminals` as a concentric `margin: 0 6px 6px; border-radius: 8px` (`14 - 6 = 8px`) recessed tray (`--surface-code-well`) with zero drag-hitzone clipping, and hide the unnecessary `Threads N ^` horizontal hairline.
3. **Phase 05 — Sidebar Row Keycap, Rail & `INV-08` 4-State Separation (`KEYCAP-DEPTH-01`, `INV-01`, `INV-08`):** Replace the double-rimmed `6px` selected row with a single-rim `8px` keycap (`--surface-row-active` + `--border-bevel-inner` + `--bevel-highlight`/`--bevel-contact-shadow`), remove drag ghost gradients (`bg-linear-to-b`), enforce `INV-08` 4-state clarity via `data-row-status` (`needs-you`, `running`, `unread`, `done`) with zero `bg-info` dots on thread rows, and unify active rail styling (`Memory`, `Terminals`, `RailThreadsButton`, `2R-1.tsx` rail items & `BotRowNeedsSelected`).

## Baseline & Parallel A-Gate Audit Summary

- **Base branch / SHA:** `origin/goat/3246e04a` (`b1c1d8a38f83ddb2b2e19221c081b4e8650b2f76`, PR #6241).
- **Pre-Build Parallel A-Gate Audits (2026-12-17, read-only `full-access`):**
  - **Astra (`gpt-6.3-astra`):** `REQUEST_CHANGES` — 0 P0, 3 P1, 5 P2. Caught locked literal assertions in `shellPolish.test.tsx`, `topStatus.icon === "done"` actually meaning unread completion (avoid placing a check on `isUnread`, reserve `done` check for genuinely read settled/completed rows per `threadListPriority.ts:83-91,122-135`), needs-you dot disappearing inside hover-hidden status container (place outside as `shrink-0`), folded `28px` `Terminals` height preservation via `inset 0 0 0 1px` shadow rather than outer border, `TopSectionList` `[data-top-member]`/`[data-top-status]` parity, and `app/rail.tsx` active state wiring.
  - **Opus (`anthropic/claude-opus-5-5`):** `REQUEST_CHANGES` — 0 P0, 5 P1, 12 P2. Independently caught locked `shellPolish.test.tsx` & `RailThreadsButton.test.tsx` assertions, `isUnread` vs `done` semantics, locked launch-group dot contracts (`failedMarks.test.tsx`, `sidebarPrioritySort.test.tsx`, `singleHexTokens.test.ts`), narrow `168px`/`236px` needs-you dot hiding, `Terminals` inset shadow vs 28px folded height, bottom-left-only `[data-chat-column]` gradient patch to avoid a top `y=40` rim gap in `ThreadFrame`, `visibility: hidden` (preserving flex spacer) on `sidebar-settled-header` hairline, `BotRowNeedsSelected` 8px keycap, and `scripts/paper-parts.d/overlay.json` regeneration note.

## Decisions & Implemented Changes

1. **Phase 03 (`apps/web/src/threads/ThreadFrame.tsx`, `apps/web/src/paper/parts/2R-1.tsx`, `apps/web/src/popout/SurfacePopoutChrome.tsx`):**
   - Replaced `14px` corner radius literals on `[data-main-well]`, `[data-workspace-bg]`, and `[data-card]` with `var(--well-radius)` and applied `var(--well-rim-top)` on top borders (keeping `var(--well-rim)` / `var(--shell-rim)` on left borders so `darkModeSurfaces.test.ts` stays green and preserving `0px` right/bottom flush dock with zero floating moat or box-shadow).
   - Fixed the `ThreadFrame` bottom-left 14px wedge mismatch with zero extra DOM by painting a `calc(var(--well-radius) + 2px)` bottom-left `var(--surface-sidebar)` background patch on `[data-chat-column]` strictly when `inlineOpen` is true (keeping `var(--surface-shell)` when collapsed or in narrow overlay mode, and avoiding any `y=40` top-edge hairline gap).
   - Updated `PopoutWindowFrame` (`SurfacePopoutChrome.tsx`) `[data-main-well]` top catchlight to `var(--well-rim-top)`.
   - Synced the 4 updated replacement strings (`Frame`, `RailMainBot`, `BotRowNeedsSelected`, `RowDotSelected`) in `scripts/paper-parts.d/overlay.json` so `apps/web/src/paper/parts.test.ts` stays green.
2. **Phase 04 (`apps/web/src/mux/mux.css`, `apps/web/src/sidebar/sidebar.css`):**
   - Removed `.goat-mux-terminals`'s full-width `border-top` cut line and styled it as a concentric `margin: 0 6px 6px; border-radius: 8px; background-color: var(--surface-code-well); box-shadow: inset 0 0 0 1px var(--border-subtle); overflow: visible;` recessed tray (preserving the `28px` folded height and the `top: -5px; height: 9px` drag hit-zone), with `0ms` enter / `90ms` leave hover (`--surface-row-hover` + preserved `inset 0 0 0 1px var(--border-subtle)` rim) and `--goat2-focus-ring` focus-visible outline.
   - Hid the unnecessary horizontal hairline inside `[data-testid="sidebar-settled-header"]` via `visibility: hidden` in `sidebar/sidebar.css` (preserving flex-1 spacing without touching `collapsible-section-header.tsx`).
3. **Phase 05 (`apps/web/src/components/sidebar/SidebarThreadRow.tsx`, `apps/web/src/sidebar/sidebar.css`, `apps/web/src/app/rail.tsx`, `apps/web/src/shell/RailThreadsButton.tsx`, `apps/web/src/paper/parts/2R-1.tsx`):**
   - Removed the double-rim `light:ring-1 light:ring-inset light:ring-sidebar-border/70` and `light:shadow-xs` on active rows and replaced `rounded-md` with `rounded-lg` + `border-radius: 8px` single-rim tactile keycap in `sidebar.css` (`--surface-row-active`, `--border-bevel-inner`, `--bevel-highlight`, `--bevel-contact-shadow`).
   - Removed the `bg-linear-to-b` drag ghost gradient (`FE-GRADIENT-02`), scoped `[data-row-selected="true"]:not([aria-current="page"])` so multi-selecting the active row preserves its keycap rim, and applied the Selected-Row Promotion Rule (`--fg-faint` -> `--fg-muted`) on `[data-row-selected="true"]`.
   - Enforced `INV-08` 4-state clarity via `data-row-status` on both `card` and `slim` `[data-sidebar-row]` elements (plus scoped `[data-top-member]` keycap & `[data-top-status]` needs-you dot/hidden-unread-dot rules in `sidebar.css`), with zero `bg-info` dots in `SidebarThreadRow.tsx`:
     - `needs-you` (`approval` / `input` / `request`, including lifted child requests): explicit `6px` filled `--signal-needs` dot (`[data-row-status-dot="needs-you"]`) placed outside the hover-hidden status container so it stays visible at `168px` width and during hover/focus on both `card` and `slim` rows.
     - `running` (`working` / `waiting`): neutral stepped ring (`observeSidebarSpinner` / `CircleDotIcon`).
     - `unread`: `font-semibold` (`600`) title, zero blue dot, zero green dot.
     - `done`: calm neutral `CheckIcon` (`[data-row-status-icon="done"]`) strictly when `status === "ready" && !isUnread && !isWoke && hasCompletedOutcome` (preferring explicit `latestRunOutcome === "completed"` passed from `SidebarRowItem.tsx`, falling back to `thread.latestRun?.status === "completed"` only when absent) on both `card` and `slim` rows (never blank/initial, seen-failed, cancelled, or interrupted rows).
   - Wired missing active state on `Memory` (`app/rail.tsx`), active fill + primary stroke on `Terminals` (`app/rail.tsx`), unified active fill + stroke on `2R-1.tsx` rail items (`RailMore`, `RailInbox`, `RailUsage`, `RailPulls`, `RailMemory`, `RailRoutines`, `RailMachines`, `RailSettings`, `RailMainBot`) and `RailThreadsButton.tsx` (`--surface-row-selected` / `--fg-primary`), and upgraded `BotRowNeedsSelected` (`2R-1.tsx`) to an `8px` single-rim keycap with matching `RowDotSelected` cutout halo.

## C-Gate Audit Trail

- **C-Gate Round 1 (2026-12-17, parallel `full-access` diff audit):**
  - **Astra (`gpt-6.3-astra`, high):** `REQUEST_CHANGES` — 0 P0, 1 P1 (`SidebarThreadRow.tsx:611-615` `variantAction === "unsettle"` caused blank, seen-failed, cancelled, and interrupted settled rows to be marked `done`), plus P2 polish (`slim` row `done` check, `RailMore` active state, stronger `SidebarThreadRow.test.tsx` assertions).
  - **Opus (`anthropic/claude-opus-5-5`, high):** `REQUEST_CHANGES` — 0 P0, 1 P1 (`apps/web/src/paper/parts.test.ts` failed because `scripts/paper-parts.d/overlay.json` still had pre-Phase-03/05 replacement strings for `2R-1.tsx`), plus P2 polish (`[data-row-selected="true"]:not([aria-current="page"])` rim precedence, `.goat-mux-terminals-bar:hover` inset rim preservation, stronger tests, accurate `TopSectionRowStatus.tsx` scope note).
  - **Resolution:** Fixed both P1 blockers and the P2 polish items in one pass (`SidebarThreadRow.tsx`, `sidebar.css`, `mux.css`, `2R-1.tsx`, `scripts/paper-parts.d/overlay.json`, `SidebarThreadRow.test.tsx`).
- **C-Gate Round 2 (2026-12-17, parallel `full-access` diff audit):**
  - **Opus (`anthropic/claude-opus-5-5`, high):** `APPROVE` (0 P0, 0 P1; 2 follow-up P2s: `TopSectionRowStatus.tsx` out-of-scope tones and `2R-1.tsx` Paper export regeneration note).
  - **Astra (`gpt-6.3-astra`, high):** `REQUEST_CHANGES` — 0 P0, 1 P1 (`cardShell.ts:351-355,456` folds non-empty `latestAnswerExcerpt` on idle rows to `"completed"` even when `latestRunOutcome` is `"interrupted"`/`"stopped_by_person"`, and omits `"completed"` when excerpt is empty).
  - **Resolution:** Wired `latestRunOutcome={hoverCard.latestRunOutcome ?? null}` from `apps/web/src/sidebar/SidebarRowItem.tsx` into `SidebarThreadRow.tsx`, preferring explicit `latestRunOutcome === "completed"` with legacy fallback to `thread.latestRun?.status === "completed"`, and added unit regression tests for both interrupted-with-excerpt and completed-with-empty-excerpt cases.

## Verification Proofs

Observed fresh in this worktree after resolving all C-Gate Round 1 & Round 2 P1/P2 findings:
- `bash scripts/disk-preflight.sh` -> exit `0` (`disk-preflight: ok, 818 GB free`, `dev-machine-check: ok`).
- `pnpm --filter @goat2/web exec vitest run --project unit` (16 targeted files: `paper/parts`, `ThreadFrame`, `SidebarTerminals`, `shellPolish`, `SidebarThreadRow`, `rail`, `RailThreadsButton`, `darkModeSurfaces`, `singleHexTokens`, `sidebarPrioritySort`, `failedMarks`, `ThreadSidebarVirtualList`, `ThreadSidebarViewToggle`, `ThreadSidebarHeader`, `surfacePopout`, `recessedPrecisionTokens`) -> exit `0` (`16` files, `84/84` tests passed).
- `pnpm --filter @goat2/web exec vitest run --project browser src/sidebar/launchDotsNarrowClip.browser.test.tsx src/popout/SurfacePopoutRoute.browser.test.tsx src/sidebar/rowTooltip.browser.test.tsx src/sidebar/hoverSurfaceExclusive.browser.test.tsx` -> exit `0` (`4` files, `15/15` tests passed).
- `pnpm --filter @goat2/web typecheck` -> exit `0`.
- `pnpm --filter @goat2/web build` -> exit `0` (`vite v8.4.0`, `8961` modules).
- `node apps/web/scripts/check-web-flat.mjs` -> exit `0` (`5897` files checked, zero missing Tailwind classes).
- `node scripts/check-discipline.ts origin/goat/3246e04a` -> exit `0` (`0 finding(s)`).
- `pnpm check:ratchets` -> `0` regressions in Lane A's diff; exits `1` solely due to `11` pre-existing `non-null-assertions` on base `origin/goat/3246e04a` (`b1c1d8a38f83`) in untouched `apps/web/src/appearancePaletteScope.ts:16,21,22,36`.
- Live Playwright Chromium Before vs After capture (`1440x900 @2x`, `/?fake=1N65-1`, Light & Dark + `168px` narrow sidebar with expanded settled shelf; ephemeral HTTP server & Chromium closed in `finally`):
  - Light & Dark `[data-main-well]`: `borderBottomLeftRadius: 14px` (from `var(--well-radius)`), `borderTopColor`: `rgba(21, 23, 27, 0.07)` / `rgba(255, 255, 255, 0.09)` (`var(--well-rim-top)`), seamless bottom-left wedge fill (`0px` seam), zero `box-shadow`, `0px` outer margin.
  - `Terminals` tray: `borderTop: 0px none`, `margin: 0px 6px 6px`, `borderRadius: 8px`, `backgroundColor: rgb(245, 246, 248)` / `rgb(16, 17, 20)`.
  - Sidebar rows: active keycap `borderRadius: 8px`, zero double rim; `168px` narrow sidebar verified `6x6` visible `needs-you` dots (`2/2`), calm `done` check icons strictly on completed settled rows, `0` `.bg-info` dots on thread rows, and `visibility: hidden` on `sidebar-settled-header` hairline.

`NOT RUN:` `cargo test` / `cargo check` (zero Rust files modified), `apps/mobile` Release Hermes iOS Simulator build (zero `apps/mobile` files modified), full `pnpm --filter @goat2/web test` entire repo sweep (16 unit + 4 browser suites ran locally; `ci:web` runs on PR), and `scripts/paper-parts.py --check <exports-dir>` (requires external Paper export directory; `--check-overlay` and `--check-split` passed in `parts.test.ts`).

## Open Gaps / Follow-Ups (Intentionally Out of Exclusive Write Scope)

1. `apps/web/src/sidebar/TopSectionRowStatus.tsx` (out of Lane A write scope): still emits `text-error-foreground`/`text-info-foreground`/`text-guest-foreground` and a hidden `bg-info` span on unread top-section rows; `sidebar.css` hides its `bg-info` dot and draws the `--signal-needs` dot, while full component migration belongs to a follow-up.
2. `apps/web/src/components/sidebar/sidebarSpinner.ts` (out of Lane A write scope): stepped spinner cadence remains `1.6s` (`16` steps × `100ms`); neutral color and stepped zero-layer rendering are preserved.
3. `apps/web/src/appearancePaletteScope.ts` (out of Lane A write scope, Phase 02 base `b1c1d8a38f83`): carries 11 pre-existing `non-null-assertions` flagged by `pnpm check:ratchets`; needs fixing on PR #6241 (`goat/3246e04a`).
4. `docs/PROVENANCE.md` (out of Lane A write scope): record `SidebarThreadRow.tsx` and `sidebar.css` updates in the provenance table during Wave integration if needed.
5. Launch group summary dots (`[data-launch-group]`) preserve existing `failedMarks.test.tsx`, `sidebarPrioritySort.test.tsx`, and `singleHexTokens.test.ts` contracts until Phases 14–15.
