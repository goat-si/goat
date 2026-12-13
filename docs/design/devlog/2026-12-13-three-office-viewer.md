# 2026-12-13 — 3-Office Native Preview (DOCX / XLSX / PPTX)

- **Branch:** `goat/808aadd0`
- **Base:** `2f90cb0744c` (`goat2`)
- **Authoritative reference:** T3 Code `bf4a56c8cde` (MIT, (c) 2026 T3 Tools Inc.) and opencode (MIT, (c) 2025 opencode, `apps/web/src/components/files/office/LICENSE.opencode`)
- **Work class:** C4 (untrusted document parsing, sandbox/zero-exfiltration boundary, dependency additions, build pipeline)

## Plan

Port T3 Code's 3-Office (`.docx`, `.xlsx`, `.pptx`) Web Worker + WASM + `OffscreenCanvas` preview architecture into GOAT 2's Files panel (`apps/web/src/office/` + existing seam `apps/web/src/components/files/OfficeFilePreview.tsx`) with:

1. **Zero regressions on existing viewers & ratchets:**
   - Non-Open-XML Office formats (`.odt`, `.ods`, `.odp`, `.rtf`, `.epub`, `.ipynb`) remain on `NoFilePreview.tsx`.
   - HTML document preview remains on `DocumentViewerFrame` / `/doc-viewer-shell.html` (`BrowserDocumentFrame.exfil.browser.test.tsx` 45/45 green).
   - Zero new files under `apps/web/src/components/` (`web-components-dir-files` 711/711), zero new `useEffect`/`useLayoutEffect`/`useMemo`/`useCallback` (`react-effect-hooks` 139/139, `manual-memo-hooks` 25/25), zero React Compiler bailouts (`0/0`), zero Rust edits (`crates/goat2-host-core/src/` net lines `0`).
2. **C4 Zero-Exfiltration & Parser Hardening:**
   - All-format XML/rels validation (`apps/web/src/office/officeXml.ts`, `officeArchive.ts`): reject `<!DOCTYPE>`, enforce nesting depth `<= 64`, cap `.rels` and non-spreadsheet `.xml` at 8 MiB (spreadsheet worksheets/sharedStrings at 64 MiB), strip external relationships across `.docx`, `.xlsx`, and `.pptx` except safe `http:`/`https:` hyperlinks, strip embedded fonts in `.docx` and `.pptx`, enforce safe ZIP entry names while resolving relative `.rels` targets safely.
   - Per-kind ZIP central-directory validator (`apps/web/src/office/officeZipDirectory.ts`): 50 MiB cap for `.docx`/`.pptx`, 128 MiB streaming cap + 8 MiB ratio floor for `.xlsx`, `<= 2,048` entries, encrypted ZIP entry rejection (`encryption-unsupported`).
   - Remove `fetch()` from `apps/web/src/office/word-images.ts` (CSP-safe across Dev, Hosted Web, Desktop Electron; accepts `media:{n}` tokens and bounded JS-decoded `data:image/...` only, rejects `blob:` and external schemes).
   - Strict `SaxesParser` SVG sanitizer + pixel/zero-dimension clamp in `apps/web/src/office/vector-pictures.ts` (blocks DOCTYPE, scripts, `foreignObject`, SMIL animations, `on*` handlers, non-fragment `href`/`src`/`url(...)`, CSS `@import`, filter blur DoS, and enforces `<= 16,777,216` px).
   - Offline bundled fonts only: `./fonts` imported first in all three rendering workers (`configureFontCdn({ baseUrl: false })`).
3. **Zero-Effect React 19 Controllers & Lazy Bundle Isolation:**
   - `officeViewerSession.ts`, `officePagesController.ts`, `wordSession.ts`, `presentationSession.ts`, `spreadsheetSession.ts`, `spreadsheetGridController.ts` use `useSyncExternalStore` + `queueMicrotask` deferred teardown (StrictMode-safe and preserves password worker across prompt states) + cached React 19 ref callbacks + `observeResize`.
   - Lazy i18n group `apps/web/src/i18n/groups/office.ts` excluded from `coreCatalog.ts` with complete 9-locale `office.json` translations (`en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`).
   - Lazy stylesheet `apps/web/src/office/officeViewer.css` loaded only when `OpenXmlOfficeViewer.tsx` mounts (0 bytes added to entry CSS/JS).
   - `dropUnreferencedAssetsPlugin()` + `wholeCjkFontsOnlyPlugin()` in `apps/web/vite.config.ts` keep every hosted asset `< 25 MiB` (Cloudflare Pages limit).

## Audit (Dual A-Gate — Passed Round 2)

- **Reviewer 1 (`antigravity / gemini-4-neon`, high):** Round 1 `REVISE` (5 P1s: all-format XML/rels validation for pptx/xlsx, removing `fetch()` in `word-images.ts`, strict SVG sanitizer & pixel bounds in `vector-pictures.ts`, per-kind ZIP directory limits, StrictMode/React Compiler/test update). Round 2 **`APPROVE`**.
- **Reviewer 2 (`codex / anthropic/claude-opus-5-5`, high):** Round 1 `REVISE` (1 P1: StrictMode teardown & password worker lifecycle + `.slice(0)` buffer transfer + stable ref callbacks). Round 2 **`APPROVE`**.

## Build & Live Aside Visual Fix

- Installed `@betteroffice/{docx,xlsx,pptx}@0.6.1`, `@betteroffice/{fonts,fonts-cjk}@0.5.0`, `@noble/ciphers: catalog:` (`1.3.0`), `saxes@6.0.0` in `apps/web/package.json` and updated `third-party-licenses.config.json`.
- Built core engine, 4 workers, 6 zero-effect controllers, 6 React UI components, lazy `officeViewer.css`, and 9-locale `office.json` under `apps/web/src/office/` and `apps/web/src/i18n/`.
- Wired `apps/web/src/components/files/{OfficeFilePreview,AttachmentFilePreview,WorkspaceDocumentPreview}.tsx` and updated `NoFilePreview.browser.test.tsx` (`docx` -> `odt`), `docs/PROVENANCE.md`, and `docs/structure/60_planned.md`.
- **Live Aside Browser visual catch:** Inspecting Light & Dark screenshots via `aside repl` caught that `apps/web/src/office/` is outside `v1-lift-manifest.json`'s Tailwind scan list, causing `WordTextLayer` (`text-transparent`) to render visible ghost text over the Word canvas and hiding active Excel sheet tab highlights. Fixed by adding lazy `apps/web/src/office/officeViewer.css` + inline `color: "transparent"` on `WordTextLayer` and re-verifying all 6 Light & Dark screenshots in Aside Browser (crisp, zero ghosting, zero console errors, zero external requests).

## Check (Fresh Verification Proofs & Dual C-Gate)

### Dual C-Gate Diff Audit
- **C-Gate 2 (`codex / anthropic/claude-opus-5-5`, high):** Round 1 **`APPROVE`** (0 P0/P1; P2 notes on JSZip `0x7075` Unicode Path post-load validation, live `rSvg`/`rImg` XML refs in browser exfil fixtures, `.goat-office-sheet-notice` positioning, base64 whitespace regex, and specific `PreviewError` code assertions — all addressed in Round 2).
- **C-Gate 1 (`antigravity / gemini-4-neon`, high):** Round 1 **`REVISE`** (2 P1s + 1 P2):
  - **P1-1 (Fixed):** Replaced scalar `start = -1` with depth-tracked `removeDepth` across `sanitizeGenericRelsXml` (`officeXml.ts`) and `metadata`/`wordExpansion`/`finalizeWordDocument` (`officeArchiveWord.ts`), preventing nested `<Relationship>` bypass; matched `.rels` and `[Content_Types].xml` case-insensitively; stripped root-escaping internal targets; added post-`JSZip.loadAsync` entry path & case-insensitive collision validation (`officeArchive.ts`).
  - **P1-2 (Fixed):** Hardened `isSafeSvgXml` (`vector-pictures.ts`) with `parser.on("processinginstruction", reject)` (`<?xml-stylesheet?>`), `styleDepth` counter for nested `<style>`, backslash-escape / `image-set()` / unclosed `url(` rejection in `hasForbiddenCssReference`, and case/whitespace-insensitive presentation attribute detection.
  - **P2 (Fixed):** Refreshed subscribed `WordTextLayer` stores when incremental Word layout completes (`wordSession.ts`), added `.goat-office-sheet-notice` in `officeViewer.css`, allowed multiline base64 in `word-images.ts`, and wired live `<w:drawing><a:blip r:embed="rSvg"/>` & `<p:pic><a:blip r:embed="rSvg" r:link="rImg"/>` in `OfficeFilePreview.browser.test.tsx`.

### Fresh Verification Proofs (Post-Round 2 Fixes)
- Unit & guard tests: `officeArchive.test.ts` (7), `officeEncryptedStreams.test.ts` (2), `vector-pictures.test.ts` (4), `catalogGroups.test.ts` (4), `entryIsolation.test.ts` (2) — **5 files, 19/19 PASS**.
- Real Chromium browser tests (`--project browser`): **3 files, 56/56 PASS** (`114.11s`):
  - `OfficeFilePreview.browser.test.tsx`: **5/5 PASS** (real DOCX canvas + text layer, multi-sheet XLSX tab switching, multi-slide PPTX + speaker notes + Next navigation, corrupt error + MS-CFB Agile wrong->right password unlock, and loopback TCP/UDP trap proving 0 TCP / 0 UDP across adversarial DOCX, XLSX, PPTX with live `rSvg`/`rImg` refs over HTTP and `blob:`).
  - `NoFilePreview.browser.test.tsx`: **6/6 PASS** (Light/Dark WCAG contrast for `.tar.gz`, `.sqlite`, `.odt`).
  - `BrowserDocumentFrame.exfil.browser.test.tsx`: **45/45 PASS** (isolated from Office trap in `exfilTrapCommands.ts`).
- `pnpm check:i18n`: **PASS** (9 locales, 10,666 keys, 0 missing keys, 0 problems, 0 hardcoded UI strings).
- `pnpm lint:oxlint`: **PASS** (0 warnings, 0 errors on 58 touched/new files).
- `pnpm -r typecheck`: **PASS** (all workspace packages including `@goat2/web`, `@goat2/desktop`, `@goat2/mobile`).
- `pnpm --filter @goat2/web build` + `node --test apps/web/scripts/check-entry-bundle.test.mjs` + `node apps/web/scripts/check-entry-bundle.mjs`: **PASS** (entry bundle & feature budgets green, 0 lazy English keys in entry).
- `pnpm --filter @goat2/web build:hosted`: **PASS** (max asset `22.13 MiB < 25 MiB` Cloudflare Pages limit).
- `pnpm check:ratchets`: **PASS** (exit 0; 0 React Compiler bailouts, all ceilings held).
- `python3 scripts/check-frontend-layers.py` & `python3 scripts/check-layers.py --manifests`: **PASS**.
- Live Aside Browser verification (`aside repl --account u0`): Light & Dark DOCX, 2-sheet XLSX, and 2-slide PPTX verified with `consoleErrors: []`, `externalRequests: []`, and visual screenshot inspection.
- `NOT RUN:` Rust cargo suites (`0` Rust files modified).
