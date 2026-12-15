# Markdown math in chat and artifact previews

## Plan and audit

C4 (local preference migration), one Web/Desktop change on `e3f1ed6b1628980d5aa6a8c3adb40896acb1b8b4`. The reported symptom is literal TeX in both readers. From source, GOAT 1 at `916b5ccc1b2` gated parsing at `apps/web/src/components/ChatMarkdown.tsx:509` and defaulted off at `packages/contracts/src/settings.ts:449`. GOAT 2 inherits false at `apps/web/src/hooks/useSettings.ts:40`. The switch selects the stable math plugin lists at `apps/web/src/components/ChatMarkdown.tsx:1764,1894`. Artifact preview uses that component through `apps/web/src/rightPanel/ArtifactPanelSurface.tsx:44` and `apps/web/src/BotMarkdown.tsx:27`.

1. Reproduce in Chromium before editing production. Test the reported Korean formulas, four delimiters, headings, list, table, paragraph and display, currency, skills, shell variables, code and an incomplete stream in the shared parser and real Web readers. Capture both themes.
2. Default the Web client and General reset to enabled from one value. Older snapshots stored the entire settings object on unrelated edits (`apps/web/src/hooks/useSettings.ts:116`). Per the revised brief, treat unversioned false as the legacy default, including indistinguishable old opt-outs. Apply this idempotently in memory on read. On the next successful settings save, atomically include a math-specific version marker in the same JSON, stripping it when hydrating client settings. Honor versioned booleans across reloads and unrelated edits. No extra writes during render, no shared contract change. Test fresh/missing/invalid, legacy true and false, toggle off, reload, unrelated save, reset and failed persistence. Older builds still read the ordinary boolean.
3. Reuse remark-math with the existing micromark override, the shared sanitizer and the existing lazy MathTypeset module, local CSS/fonts and trust restrictions. Check actual KaTeX output, font metrics, code isolation and stable completed nodes through streaming. Correct any additional parser or style defect only if reproduced. No new dependencies, CSP, caps or host changes. Mobile already uses native enriched Markdown with its own opt-in (`apps/mobile/src/native/EnrichedMarkdownText.tsx:352`, `apps/mobile/src/features/settings/appearance/AppearancePreferencesProvider.tsx:326`). Leave it unchanged.
4. Verify shared tests, affected Web unit and Chromium suites, light/dark screenshots, recursive typecheck, oxlint, ratchets, i18n, Web build and entry checker, discipline and diff checks. Independent design and final reviews must each clear P0/P1 before implementation and publication respectively. One Ready PR, no labels or merge.


## Design review

The initial design at `02d05dbad4` passed D-1 (0 P0, 0 P1). The revised brief requires legacy users to receive the new default too. Re-review the migration before production edits. Chromium must exercise both readers with all reported expressions, visible Korean glyphs, loaded local fonts, no KaTeX errors or strict warnings, and literal non-math examples.

## Implementation and proof

- D-1 re-review of `dd9919076d` passed with 0 P0 and 0 P1. It identified a stale-window case. An unrelated save now takes the latest stored math choice, covered by `apps/web/src/hooks/mathRenderingSettings.test.ts`.
- RED at `c2707c4c17` on the unchanged production baseline. `pnpm --filter @goat2/web test:browser MarkdownMath.browser` found 0 of 10 formulas in each reader in both themes. The settings tests had six failures and both partial-stream cases failed on missing math. `pnpm --filter @goat2/shared test markdownMath` passed 62 tests, isolating the default as the cause.
- At `34774ed6f7` the same Chromium command passed both themes with real `V1ThreadTimeline` and `ArtifactPanelSurface`, exact TeX annotations, Korean text, fraction layout, font checks, negative cases and live off/on transitions. The browser suite writes one screenshot per reader and theme. The implementation uses the existing parser and lazy KaTeX styles unchanged. General resets to the same default as hydration. The version marker is local to storage and does not enter the settings model.
- Existing users who intentionally disabled math before this update must switch it off again under General. A later opt-out survives reloads. The development branch carries no image files. The PR records exact-head gates and before/after evidence.
- NOT RUN: Native mobile builds and simulator checks. No mobile production files or shared runtime behavior changed.
