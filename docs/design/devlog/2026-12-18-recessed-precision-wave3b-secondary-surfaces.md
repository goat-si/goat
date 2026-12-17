# 2026-12-18 — GOAT 2 Recessed Precision: Wave 3B (Secondary Web Surfaces & Artifact Chrome)

- **Branch**: `goat/b8c3a84d`
- **Base**: `origin/goat/3246e04a` (Phase 02 PR #6241, base SHA `6312149b757` -> synced to `625b6c08aef`)
- **Prior implementation commit**: `9ed43897393` (initial Wave 3B sweep across 56 files before C-Gate Round 1 fixes)
- **Authority**: `authority.merge = false` (open PR for serial coordinator merge; apply `ci:web` label; embed Before/After Light & Dark PNGs via `scripts/pr-evidence-upload.sh`; 0 PNGs committed to git).

## Scope & Vertical Wiring (7 Surface Groups)

All edits stay strictly inside the exclusive Wave 3B write scope (zero edits to `ChartJsonCard.tsx`, shared root CSS `app.css`/`index.css`/`lift-entry.css`, `components/ui/**`, `sidebar/**`, `settings/**`, `inbox/**`, `fleet/**`, `board/**`, or ratchet JSON baselines):

1. **Browser Surface (`apps/web/src/browser/**`)**:
   - Removed default `backdrop-blur` and translucent popover fills (`INV-06`) across `BrowserPermissionDock.tsx`, `BrowserPromptDock.tsx`, `BrowserFindBar.tsx`, `BrowserDownloadPill.tsx`, `BrowserEnginePill.tsx`, `HostedBrowserWebview.tsx`, and `ZoomIndicator.tsx` in favor of opaque `bg-popover` (`--surface-popover`).
   - Preserved `ZoomIndicator.tsx` fade-out transition with `transition-[opacity,translate,visibility]` (Tailwind v4 `translate` + `visibility` timing) and preserved `BrowserFindBar.tsx` `ring-1 ring-border` (no layout-shifting `border`).
   - Replaced raw amber literals in `V1BrowserTab.tsx` takeover banner with semantic warning tokens (`bg-warning-surface`, `text-warning-foreground`, `border-warning/20`).
   - Clamped typography to `>= 12px` across `12px`/`14px`/`16px` root font sizes via `text-[length:max(12px,0.75rem)]`.
   - Neutralized the remote-engine indicator dot in `BrowserEnginePill.tsx` (`bg-foreground`) so `--signal-needs` stays reserved for Needs-you.
2. **Preview Sessions (`apps/web/src/preview-sessions/**`)**:
   - Removed default blur/translucent fills across `PreviewSessionStack.tsx`, `PreviewSessionPicture.tsx` (including all 3 stale/closed badges), and `DevicePreviewCard.tsx`.
   - Neutralized status dots (`INV-01`/`INV-08`) to a neutral working ring (`border-foreground/70`) gated with `observeVisibleAnimation` + `motion-safe:animate-status-pulse` and neutral remote indicator dots (`bg-foreground`).
   - Split `FROSTED_HOVER` out of `FROSTED_BASE` in `PreviewSessionStack.tsx` so the Stop button uses `hover:border-destructive hover:bg-destructive hover:text-primary-foreground` without conflicting `hover:text-foreground` or red-on-red `--destructive-foreground`, verified `>= 4.5:1` WCAG AA in Light, Dark, and `data-dark-brightness` 50%/100% lift modes.
3. **Files, Audio & Diff Tree (`apps/web/src/files/**`, `apps/web/src/components/files/**`, `apps/web/src/components/diffs/DiffFileTree.tsx`)**:
   - Gated `AudioPreview.tsx` and `ProjectFilePicker.tsx` loading spinners with `observeVisibleAnimation` + `motion-safe:visible-animate-spin` (0 new `useEffect` hooks).
   - Clamped `<12px` typography across `AudioPreview.tsx`, `InlineAudioPreview.tsx`, `VirtualTablePreview.tsx`, `ArchiveFilePreview.tsx`, `DiffFileTree.tsx`, and `fileMarkdownWysiwyg.css` (`max(12px, 0.86em)` for `.goat2-md-raw-inline`, `max(12px, var(--text-xs, 0.75rem))`), while keeping the full semantic blockquote border (`border: 1px solid var(--border-strong)`, zero side accent stripes).
4. **Usage (`apps/web/src/usage/**`, `apps/web/src/components/usage/**`)**:
   - Removed default `backdrop-blur` in `UsageDailyChart.tsx`, `UsageProviderChart.tsx`, and `UsageTokenHeatmap.tsx` tooltips (`bg-popover`, `rounded-xl`).
   - Clamped all `<12px` text and `<Badge>` call sites to `>= 12px` (`text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]`), switched online dots to `--signal-success`, and aligned `usageSidebar.css` to recessed neutral tokens + `html[data-reduced-motion="true"]` gating (`usage.css` was left untouched).
5. **Forge / Pull Requests (`apps/web/src/forge/**`, `apps/web/src/pulls/**`)**:
   - Clamped `<12px` labels and `<Badge>` call sites across `V1PullRequestsSurface.tsx`, `V1PullRequestsRow.tsx`, `V1PullRequestDetailSurface.tsx`, `V1PullRequestDetailHeader.tsx`, `PrAssignees.tsx`, `V1ThreadPrChip.tsx`, and `pulls.css`.
   - Moved `motion-safe:animate-skeleton` to container wrappers; changed `V1PullRequestDetailSurface.tsx` skeleton wrapper from `bg-card` to `bg-background` so `bg-muted` bars maintain visible contrast in both stock themes.
   - Removed nested double borders on `+N` overflow pills / label chips (`INV-03`), added `leading-none` on 16px avatar circles, applied `>= 600` weight emphasis for Korean legibility, and kept `V1GitActionsControl.tsx` at 996 lines (under 1000-line ratchet).
6. **Hosted Mobile Web, Onboarding & Guest (`apps/web/src/hosted/**`, `apps/web/src/onboarding/**`, `apps/web/src/components/chat/guestMessageStyle.tsx`)**:
   - Clamped `<12px` typography (`11px -> 12px`) in `MobileLiteWorkspace.tsx`, `HostedConnectionPill.tsx`, `guestMessageStyle.tsx`, and onboarding surfaces.
   - Normalized all `fontWeight: 550` / `650` / `700` values across `OnboardingJoinPeer.tsx`, `OnboardingIdentity.tsx`, `OnboardingHomeChoice.tsx`, `OnboardingSasVerify.tsx`, `HomeOfflineDockPrompt.tsx`, `onboardingStyles.ts`, and `welcomeProviders.css` to canonical `400`/`500`/`600`, removing ambient glow and keeping ink toggle switches readable in Light & Dark.
7. **Artifact Chrome & Approval Context (`apps/web/src/artifacts/artifacts.css`, `apps/web/src/requests/CodeCellApprovalContext.tsx`)**:
   - Fixed all `11px`/`11.5px` sizes in `artifacts.css` to `>= 12px`, aligned filter popover radius to `12px` (`--surface-popover`), and aligned recessed well/hairline tokens.
   - Replaced the `2px` left warning accent stripe (`INV-02`) in `CodeCellApprovalContext.tsx` with a tonal recessed `--surface-code-well` container, full 1px border, and top `[data-code-cell-warning-badge]` indicator, keeping `data-blocked-line` and removing misleading hex fallbacks.

## Audit & Review Log

### A-Gate (Parallel Full-Access Astra + Opus at `6ddcb582801`)
- **Astra** (`gpt-6.3-astra`, high, `full-access`): 0 P0, 3 P1 (`bg-black/80` overlays, `text-xs` / `<Badge size="sm">` `<12px` at small root font sizes, `PreviewSessionStack` visibility gating & neutral working ring). All incorporated.
- **Opus** (`anthropic/claude-opus-5-5`, high, `full-access`): 0 P0, 5 P1 (`ZoomIndicator` visibility transition, onboarding `550` weights, `PreviewSessionStack` status dot colors, `V1BrowserTab` amber banner, `v1-css-scope.js` `html[data-reduced-motion]` rewrite in manifest CSS). All incorporated.

### C-Gate Round 1 (Parallel Full-Access Astra + Opus at `9ed43897393`)
- **Astra**: `CHANGES_REQUIRED` — 0 P0, 2 P1:
  1. `PreviewSessionStack.tsx` Stop button had `hover:text-foreground` conflicting with `hover:text-destructive-foreground` over `hover:bg-destructive` (2.71:1 Light / 2.23:1 Dark). Fixed by splitting `FROSTED_HOVER` from `FROSTED_BASE` and using `hover:border-destructive hover:bg-destructive hover:text-primary-foreground` (verified `>= 4.5:1` in Chromium across Light, Dark, and dark-brightness lifts).
  2. Remaining `text-xs` / `<Badge>` sites computed `<12px` at `12px`/`14px` root font sizes. Clamped all touched sites & `<Badge>` callers to `text-[length:max(12px,0.75rem)]` and added real Chromium computed-style assertions in `apps/web/src/requests/wave3bRecessedPrecision.browser.test.tsx`.
  - P2s also fixed: `PreviewSessionPicture.tsx:716` stale badge `bg-background/85` -> opaque `bg-popover`, `V1PullRequestDetailSurface.tsx:526` skeleton container `bg-card` -> `bg-background`, `ZoomIndicator.tsx` `transition-[opacity,translate,visibility]`.
- **Opus**: `CHANGES_REQUIRED` — 0 P0, 1 P1 (same Stop button red-on-red hover bug), 5 P2.
  - Fixed P1 + P2s: opaque device stale badge, neutralized remote-engine dots (`bg-foreground`), added real Chromium computed-style test (`wave3bRecessedPrecision.browser.test.tsx`), wrote this Wave 3B devlog.

### C-Gate Round 2 (Parallel Full-Access Astra + Opus at `ec47d0b80be`)
- **Astra** (`gpt-6.3-astra`, high, `full-access`): **APPROVE** (0 P0, 0 P1). Independent Chromium pointer-hover probe on built CSS measured Stop icon contrast: Light `6.61:1`, Dark `7.20:1`, 50% lift `9.20:1`, 100% lift `11.79:1`; 7 clamped samples (including Badge and Find count) measured `12px` at root `12/14/16px` and `15px` at root `20px`.
- **Opus** (`anthropic/claude-opus-5-5`, high, `full-access`): **APPROVE** (0 P0, 0 P1). Independently passed `wave3bRecessedPrecision.browser.test.tsx` (3/3) and 5 unit suites (53/53); flagged 2 devlog wording discrepancies corrected in this follow-up commit.

## Fresh Verification Proofs

Executed on the final worktree state before C-Gate Round 2 (all exit 0):
- `bash scripts/disk-preflight.sh` -> exit 0 (`797 GB free`, `kache 2.4.0` ok)
- `pnpm --filter @goat2/web typecheck` -> exit 0
- `node apps/web/scripts/check-web-flat.mjs` -> exit 0 (`5910 files`, Tailwind `@source` coverage 100%)
- `pnpm --filter @goat2/web build` -> exit 0 (`built in 6.13s`)
- `pnpm check:ratchets` -> exit 0 (`0` regressions; `react-effect-hooks` 139/139, `web-components-dir-files` 711/711, `file-lines-over-1000` 0/0)
- `pnpm check:i18n` -> exit 0 (`9 languages`, `11614 keys`, `0` missing, `0` hard-coded UI text)
- Scoped unit tests (`pnpm --filter @goat2/web exec vitest run --project unit src/browser src/preview-sessions src/files src/components/files src/usage src/components/usage src/forge src/pulls src/hosted src/onboarding src/requests/CodeCellApprovalContext.test.tsx src/requests/wave3bRecessedPrecision.test.ts`):
  - Initial 164-file sweep caught `BrowserFindAndProfile.test.tsx` (`ring-1 ring-border` contract) and `fileMarkdownWysiwygCss.test.ts` (blockquote `1px solid var(--border-strong)` contract), plus a transient parallel timeout in `StageModeEntry.test.tsx`.
  - After fixing both contracts, rerun of `BrowserFindAndProfile.test.tsx`, `fileMarkdownWysiwygCss.test.ts`, `StageModeEntry.test.tsx`, `wave3bRecessedPrecision.test.ts`: **4/4 files, 28/28 tests passed**.
- Scoped Chromium browser tests (`pnpm --filter @goat2/web exec vitest run --project browser src/browser src/preview-sessions src/files src/components/files src/usage src/components/usage src/forge src/pulls src/hosted src/onboarding src/requests/wave3bRecessedPrecision.browser.test.tsx`): **53/53 files, 450/450 tests passed** (including `wave3bRecessedPrecision.browser.test.tsx` 3/3: opaque `bg-popover` alpha >= 0.99, `backdrop-filter: none`, `>= 12px` at 12/14/16px root, zero left warning stripe on `CodeCellApprovalContext`, and `>= 4.5:1` Stop-button destructive hover contrast across Light/Dark/50%/100% dark lift).
- Visual evidence capture (Playwright `@2x` 1440×900 against built `dist/`): Before & After Light/Dark PNGs for Usage, Pull Requests, and Artifacts verified with `0 pageErrors` (uploaded to PR via `scripts/pr-evidence-upload.sh`, 0 PNGs committed).

## NOT RUN

- `NOT RUN: cargo test / clippy / Rust host checks` — zero Rust or Go files modified.
- `NOT RUN: apps/mobile iOS/Android simulator builds` — zero `apps/mobile` files modified.
- `NOT RUN: full unfiltered apps/web vitest suite outside the 7 scoped Wave 3B directories` — `ci:web` label runs the full web CI matrix on the PR head.
