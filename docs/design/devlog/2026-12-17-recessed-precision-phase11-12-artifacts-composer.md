# GOAT 2 Recessed Precision — Phase 11 & 12: Artifacts / `live-html` Kit, Zero Side Stripes & Composer Alignment

## Goal

Implement **Recessed Precision Phase 11 & 12** cleanly stacked on Phase 02 (`origin/goat/3246e04a`, `6ddcb582801`):
1. **Phase 11 (Artifacts, `live-html` / `chart-json` UI Kit & Zero Side Stripes, `INV-02`, `INV-07`):**
   - Propagate the 5-step Recessed Precision surface scale (`--surface-canvas`, `--surface-code-well`, `--surface-card`, `--surface-card-raised`, `--surface-overlay`) and Korean sans stack from `@goat2/client/html-render` (`packages/goat2-client/src/shared/htmlRender.ts`) and `apps/web/src/hooks/useHtmlRenderTheme.ts` into every rendered artifact and live visual widget without overriding `--hairline-width` in unlayered theme styles.
   - Upgrade `GOAT_VIZ_KIT_CSS` (`packages/shared/src/htmlRender.ts`), `GOAT_LIVE_VISUAL_KIT_CSS` (`apps/web/src/components/chat/liveVisualShell.ts`), `apps/web/public/live-visual-shell.html`, `ChartJsonCard.tsx`, `HtmlRenderFrame.tsx`, and `LiveVisualFrame.tsx` with `@media (resolution >= 1.5x)` `0.5px` optical hairlines, `tabular-nums`, `>= 12px` typography floor (`INV-07`), Korean `1.65` line-height + `>= 600` bold, borderless tonal badges (`INV-03`), and zero GPU overhead (`backdrop-filter: none`, zero `will-change`).
   - Remove ALL one-sided vertical accent stripes (`border-s-2` / `border-inline-start: 2px`, `INV-02` / `FE-SIDE-ACCENT-01`) across GitHub Markdown alerts (`ChatMarkdown.tsx`, `markdownAlertPresentations.ts`), Markdown & composer draft blockquotes (`recessedPrecisionChat.css`), diff review annotations (`DiffCommentAnnotation.tsx`), and chat cards (`ToolCallCard.tsx`, `ProposedPlanCard.tsx`, `HandoffCard.tsx`, `SecretRequestCard.tsx`), unifying inline code, code blocks, and recessed cards onto `--surface-code-well` with full-perimeter hairline borders.
2. **Phase 12 (Composer Shoulder Alignment & Default No-Blur Solid, `INV-03`, `INV-05`, `INV-06`, `INV-10`):**
   - Align `ComposerBanner.tsx` (attached, floating, `Peek`) and `ComposerSurface.tsx` (`Host`, `Main`) seamlessly onto `var(--goat2-composer-radius, var(--well-radius, 14px))` with concentric `10px` inner radii (`max(0px, calc(... - 4px))`) and a borderless tonal `ContextStrip` (`--surface-row-hover`, `border-transparent`), preserving the `1px` overlap seam, dark-mode interior top catchlight, solid `--surface-bevel-inner` default fill (`#FDFDFE` Light / `#2B2E35` Dark) with zero default blur, borderless resting inner controls (`INV-03`), and the `26px`/`28px` control-row layout invariant.

## Baseline & A-Gate Audit Summary

- **Base branch / SHA:** `origin/goat/3246e04a` (`6ddcb5828018edd5ada39517993cea7ea316de27`, PR #6241).
- **Pre-Build Parallel A-Gate Audits (2026-12-17):**
  - **Astra (`gpt-6.3-astra`, `full-access`):** Conditional approve (`0` P0, `2` P1) — caught that `--surface-card`/`--surface-card-raised`/`--surface-overlay` are not defined in `apps/web/src/app.css` (host DOM components must use `--surface-code-well`, `--surface-bevel-inner`, `--surface-popover` directly while iframes receive `--surface-*` from `htmlRenderTheme()`), flagged Rust `crates/goat2-host-assets/src/assets/html_bootstrap.html` parity (out of Lane E exclusive write scope; recorded in Open Gaps), advised respecting `--goat2-composer-radius` from `lift-entry.css` (`sharp`/`soft`/`docked`), avoiding double-framing `.chat-markdown-codeblock pre`, and using `max(12px, ...)` in kit CSS.
  - **Opus (`anthropic/claude-opus-5-5`, `full-access`):** Go after `6` P1 fixes (`0` P0) — caught fast-forwarding to `6ddcb582801` for `non-null-assertions` ratchet cleanliness, `[data-v1]` prefix `(0,2,1)` specificity for `recessedPrecisionChat.css` (without touching `index.css`/`app.css`/`lift-entry.css` or competing with Tailwind utilities), covering `.composer-tiptap blockquote`, keeping `--hairline-width` exclusively inside kit CSS (never inside unlayered `<style id="goat-theme">`), avoiding `:lang(ko)` on `<html lang="en">` (using global `font-weight: 600` on `strong, b` and existing `p[data-hangul]`), confirming zero default `backdrop-filter` exists on composer surfaces (so Liquid Glass opt-in stays intact), and confirming baseline `liveVisualShell.test.ts:269` failure from Phase 02 palette drift until `public/live-visual-shell.html` is regenerated.

## Decisions

1. **Zero Global Stylesheet Edits (`apps/web/src/components/chat/recessedPrecisionChat.css`):** Scoped `[data-v1]` markdown/blockquote/code rules live in a dedicated component stylesheet imported by `ChatMarkdown.tsx` and `ComposerSurface.tsx`, avoiding merge conflicts with parallel Wave 1/2 lanes touching `app.css`, `index.css`, or `lift-entry.css`.
2. **Iframe Token Ownership (`packages/goat2-client/src/shared/htmlRender.ts`, `packages/shared/src/htmlRender.ts`, `apps/web/src/components/chat/liveVisualShell.ts`):** `htmlRenderTheme()` adds `--surface-canvas`, `--surface-code-well`, `--surface-card`, `--surface-card-raised`, and `--surface-overlay` alongside all existing variables (additive, zero mobile breakage) and updates `HTML_RENDER_DEFAULT_FONTS.sans` to match `DEFAULT_SANS_FONT_STACK` (`DESIGN.md` §8.1). `--hairline-width` (`1px` -> `0.5px` @ `resolution >= 1.5x`) stays owned by kit CSS so unlayered `#goat-theme` never shadows the retina media query. `apps/web/public/live-visual-shell.html` is regenerated byte-identically from `buildLiveVisualShellHtml()`.
3. **Full-Perimeter Recessed Cards & Zero Side Stripes (`INV-02`, `INV-03`, `INV-07`):** GitHub alerts, plain & composer blockquotes, `DiffCommentAnnotation`, `ToolCallCard`, `ProposedPlanCard`, `HandoffCard`, `SecretRequestCard`, `ChartJsonCard`, and frame skeletons/error banners render on `--surface-code-well` with full-perimeter `var(--hairline-width, 1px)` rings, borderless tonal inner chips/icon wells, and `>= 12px` typography.
4. **Composer `14px` Shoulder Alignment (`INV-05`, `INV-06`, `INV-10`):** `ComposerBanner` (`Surface` attached/floating, `Peek`, `Root` concentric corners) and `ComposerSurface` (`Host`, `Main`, borderless `10px` `ContextStrip`) align onto `var(--goat2-composer-radius, var(--well-radius, 14px))` and `--surface-bevel-inner` / `--border-bevel-inner` with interior top catchlight, preserving `before:bottom-4` (`16px`) and `--chat-composer-attachment-overlap` so `AsyncWaitingComposerStability.browser.test.tsx` and the `1px` overlap seam remain intact.

## C-Gate Review Summary

- **Parallel C-Gate Reviews (2026-12-18):**
  - **Astra (`gpt-6.3-astra`, `high`, `full-access`):** `approve` (`0` P0, `0` P1). Flagged P2/P3 polish: clamp `h3` to `max(12px, 0.98rem)` in `liveVisualShell.ts`, replace `text-xs` with `text-[12px]` on `ChartJsonCard` legend/footer (`INV-07` at 14px root), enable `showLegend: true` in `recessedPrecisionArtifactsComposer.browser.test.tsx`, and run `check-discipline` on the committed range.
  - **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`):** `approve` (`0` P0, `0` P1). Flagged P2/P3 polish: wrap `:not(pre)>code` as `:where(:not(pre)>code)` in `packages/shared/src/htmlRender.ts`, drop duplicate `[html[data-theme-id]_&]` lines in `ComposerBanner.tsx` and duplicate `border-inline-start` in `recessedPrecisionChat.css`, make `innerPre` and `legendBtn` assertions unconditional in `recessedPrecisionArtifactsComposer.browser.test.tsx`, and keep screenshot upload wording accurate until PR upload runs.
- All P2/P3 polish items above were applied and `apps/web/public/live-visual-shell.html` (`51,996` bytes) was regenerated byte-identically from `buildLiveVisualShellHtml()`.

## Active Branches/SHAs

| Branch | Scope | Base SHA |
|---|---|---|
| `goat/378b3846` | Wave 2 · Lane E (Phase 11 + 12: Artifacts/Visuals Kit, Zero Side Stripes, Composer Alignment) | `origin/goat/3246e04a` (`6ddcb582801`) |

## Verification Proofs

Observed on exact final diff of `goat/378b3846` after C-Gate polish:
- `bash scripts/disk-preflight.sh` -> exit `0` (`disk-preflight: ok`, `dev-machine-check: ok`, 791 GB free).
- `pnpm --filter @goat2/web exec vitest run --project unit` (17 targeted suites: `liveVisualShell`, `visualizeSecurity`, `chartJsonAndRuntime`, `htmlRenderGuide`, `LiveVisualFrame.p1`, `liveVisualId`, `ChartJsonCard.i18n`, `ChatMarkdownAlerts`, `ChatMarkdownFinalizedRemount`, `ChatMarkdownStreamingStability`, `HtmlRenderFrame`, `HtmlRenderVisual.i18n`, `ProviderInstanceIconAndContentPolish`, `SecretRequestCard.protected`, `SecretRequestCard`, `ThreadComposerBannerStack`, `htmlRenderBootstrap`) -> exit `0` (`17/17` files, `101/101` tests passed, including `public/live-visual-shell.html` byte-identical sync).
- `pnpm --filter @goat2/web exec vitest run --project browser` (7 targeted suites: `recessedPrecisionArtifactsComposer`, `compiledChatCards`, `AsyncWaitingComposerStability`, `ComposerNarrowLayout`, `ComposerStatusBanners`, `ScrollToEndPosition`, `chatRichBlockAlignment`) -> exit `0` (`7/7` files, `35/35` tests passed).
- `pnpm --filter @goat2/shared exec vp test run src/htmlRender.test.ts src/htmlRenderBridge.test.ts` -> exit `0` (`2/2` files, `20/20` tests passed).
- `pnpm --filter @goat/mobile exec vp test run src/features/threads/HtmlRenderWebView.test.tsx src/features/threads/McpAppWebView.test.tsx src/features/threads/LiveVisualWebView.hardening.test.tsx src/features/threads/LiveVisualWebView.p1.test.tsx src/features/threads/__tests__/LiveVisualWebView.test.tsx` -> exit `0` (`5/5` files, `35/35` tests passed — zero mobile regression).
- `pnpm --filter @goat2/web typecheck` -> exit `0`.
- `pnpm --filter @goat2/web build` -> exit `0` (`vite`, `6.92s`).
- `pnpm check:ratchets` -> exit `0` (`0` regressions; `8` ratchets lowerable).
- Headless Chromium visual captures (Before vs After, Light & Dark: Composer+Banner+ContextStrip, Markdown Alerts/Blockquotes/Cards/DiffComment, `chart-json` + `live-html` iframe) visually inspected locally in scratch and staged for PR evidence upload via `scripts/pr-evidence-upload.sh` (0 PNGs committed).

`NOT RUN:` `cargo test -p goat2-host-assets` and Rust `crates/goat2-host-assets/src/assets/html_bootstrap.html` edits (outside Lane E exclusive write scope; PR applies `ci:web` only), full workspace `pnpm --filter @goat2/web test` (17 targeted unit + 7 browser suites ran; full `ci:web` runs on PR), Playwright `e2e/chat-rich-block-alignment.spec.ts` (browser unit `chatRichBlockAlignment.browser.test.tsx` passed), and `apps/mobile` Release Hermes iOS Simulator build (zero `apps/mobile` files modified — deferred to Phase 15).

## Open Gaps

1. **P1 — Rust `html_bootstrap.html` static kit parity (out of Lane E exclusive write scope):** `crates/goat2-host-assets/src/assets/html_bootstrap.html` still embeds pre-Phase-11 static default fallback colors and `0.75rem`/`0.78rem` rules for `th`, `.stat-delta`, `.badge`, and `#goat-viz-tooltip` before the host `goat/theme` message updates CSS variables. Follow-up Rust slice should sync `html_bootstrap.html` with `GOAT_LIVE_VISUAL_KIT_CSS` (`--hairline-width`, `max(12px, ...)` floor, Korean `1.65` line-height, `--surface-code-well`) and verify with `cargo test -p goat2-host-assets`.
