# Part 7 Visualize audit and html.render localization

Lane: Part 7 Visualize (`live-html` / `chart-json` / `html.render`) audit and polish. Base: `origin/goat2` e3cb83e359.

## Audit (what already landed)

| Item | State on base | Evidence |
|---|---|---|
| Resident prompt rule | Landed, lean | `crates/goat2-host-core/src/core/instructions.rs` `RULE_VISUALS` points at the `html.render` catalog guide; `RULE_VISUALS_PREVIEW` is one sentence added only when `html.preview` is listed |
| Guide vs parser | Aligned | `crates/goat2-host-mcp-catalog/src/registry.json` `html.render` guide lists the 8 chart types and series shape that `packages/v1/shared/src/chartJson.ts` accepts; it documents tab auto-follow and the `themechange` canvas redraw |
| Zero-egress CSP | Landed | `apps/web/public/live-visual-shell.html`, `apps/web/public/_headers`, `apps/web/vite.config.ts`; pinned byte for byte by `liveVisualShell.test.ts` |
| `themechange` canvas redraw | Landed | shell `applyTheme` dispatches it; the chart runtime redraws live charts and prunes detached ones (`vizChartRuntime.test.ts`) |
| Streaming tab auto-follow | Landed | shell `syncStreamingTabs`; `visualizeSecurity.test.ts` |
| Malformed block boundary | Landed | `ChatMarkdown.tsx` wraps `chart-json` and `live-html` in `RenderErrorBoundary` that falls back to the highlighted code; invalid final `chart-json` falls back to code; `HtmlRenderFrame` wraps its document |
| v1 seam | Clean | `python3 scripts/v1-lift.py --check`: 0 problems |

Baseline: 9 Visualize Vitest files, 82 tests, all pass on the base.

## Open gap

The `html.render` surfaces show hard-coded English while the `live-html` surfaces are localized. `apps/web/src/v1/components/chat/HtmlRenderFrame.tsx` has nine literals ("Open full screen", "Page unavailable", "Reconnect to the environment and try again.", "Unable to load {title}", "Unable to render {title}", "Click or scroll back to restore visual", "Visual error: …", "Fix visual", "Dismiss visual error"). `HtmlRenderDialog.tsx` has "Expanded {title} preview", "Close", "Zoom out", "Reset zoom", "Zoom in". `files/BrowserDocumentFrame.tsx` has the "Unable to open link" toast. The hard-coded-text gate does not scan these lifted files, so nothing caught it.

## Plan

1. Red first: `apps/web/src/v1/seam/components/chat/HtmlRenderVisual.i18n.test.tsx` renders `HtmlRenderFrame` (dehydrated placeholder, error banner with full-screen toolbar, load failure) and `HtmlRenderDialog` in Korean, and asserts the catalog strings.
2. Fix: `useWebT` via `~/seam/goat2/timeline/webI18n` (the pattern 19 adapted lifts use). Reuse `chat.visualFullScreen`, `chat.visualRestore`, `chat.visualError`, `chat.visualFix`, `chat.visualDismiss`, `chat.visualOpenFailed`, `browser.preview.zoomIn/zoomOut/resetZoom`, `previewSessions.close`. Add `chat.visualPageUnavailable`, `chat.visualPageUnavailableHint`, `chat.visualLoadFailed`, `chat.visualRenderFailed`, `chat.visualExpandedTitle` in all 9 locales.
3. Re-pin the three `adapted:` digests in `scripts/v1-lift.d/timeline_render.txt`.
4. No layout, token or behavior change; English text stays byte-identical.


## A-Gate (Codex gpt-6.1-terra, xhigh)

PASS, no P0/P1. Two P2 guide alignment findings, fixed forward in this slice:

1. The `html.render` guide suggested `series:[{name, values|points}]` for every type, but `parseChartJson` reads only `points`/`data` for scatter and only `values`/`data` for category charts (`packages/v1/shared/src/chartJson.ts` scatter and series branches). The guide now says `series?:[{name,values,color?}]` plus `(scatter: series:[{name,points:[[x,y]]}])`.
2. The guide promised streaming auto-follow for any `[data-tab-target]` tabs, but the shell's `syncStreamingTabs` only scans `.nav.nav-pills` and `[role='tablist']` containers. The guide now names those containers.

The resident `RULE_VISUALS` and the host-core instruction tests are unchanged; the guide keeps every pinned needle. The audit-table row "Guide vs parser: Aligned" above was wrong on base; it holds after this slice.

## Found while verifying: html.render demo page blocked by the app CSP

`apps/web/e2e/htmlrender.spec.ts` failed on the unmodified base: the fake host served `html.render` pages as `data:` URLs, and the app CSP's `frame-src 'self' blob: http: https:` (`apps/web/index.html`, since the 2026-12-06 CSP hardening) blocks `data:` frames. Real hosts serve same-origin asset URLs, so users were not affected; the verification scene was. `apps/web/src/host/fake-host/commands-start.ts` now gives HTML pages one `blob:` URL per asset; other files stay `data:` URLs (`fakeHost.attachments.test.ts` unchanged).

## Change

- `HtmlRenderFrame`, `HtmlRenderDialog`, `HtmlRenderDocument` use `useWebT` (`~/seam/goat2/timeline/webI18n`) with the reused keys and five new `chat.visual*` keys in all 9 locales; English text is byte-identical.
- `scripts/v1-lift.d/timeline_render.txt` re-pins the three `adapted:` digests; `docs/v1-lift-inventory.md` gains the three SEAM import rows.
- Tests: `apps/web/src/v1/seam/components/chat/HtmlRenderVisual.i18n.test.tsx` (Korean toolbar, error banner, load failure, dehydrated placeholder, dialog controls), `apps/web/src/v1/seam/components/chat/__tests__/htmlRenderGuide.test.ts` (guide shapes parse; tab containers named), `apps/web/e2e/htmlrender-korean.spec.ts` (Light/Dark screenshots).

## Verification

- Red first: the i18n test failed 4/4 on English text; the guide test failed 2/2; `htmlrender.spec.ts` failed on the base. All pass after the fix.
- Vitest: Visualize, host, i18n and bot follow-up suites pass.
- Playwright: `htmlrender-korean`, `htmlrender`, `htmllost`, `artifacts`, `chat-rich-block-alignment`: 22 passed.
- `pnpm -r typecheck`, `pnpm check:i18n` (0 missing, 0 new hard-coded), `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems), `cargo test -p goat2-host-mcp-catalog`, `node scripts/check-discipline.ts origin/goat2 HEAD` pass.

- `cargo test -p goat2-host-core --lib instructions`: 29 passed on the final guide text (no host-core file changed).

## C-Gate (Codex gpt-6.1-terra, xhigh) on c74b01a0e7a

PASS, no P0/P1. One P2 fixed forward: ARIA tab triggers auto-follow only with `aria-controls` (`tabTriggers` in `liveVisualShell.ts`), so the guide now names `[role='tab'][aria-controls]` and the guide test pins it.

NOT RUN: full CI lanes, Desktop/Electron shell.

