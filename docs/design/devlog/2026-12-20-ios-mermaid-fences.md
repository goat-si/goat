# Native iOS Mermaid preview and Markdown fences

## Plan and source audit

The feature base `68f2cfdf488` combines native iOS `d77ea64bdb1` with #6799 `f6621a3d100`.
All Swift paths below are relative to `apps/mobile-ios/Sources/Features/`.

- P20G-01. `RichRenderers/MermaidDiagramView.swift:199,343-403` normalizes the entire input,
  then multiplies two groups for each arrow. The feed at `Thread/ThreadRichFenceRoute.swift:72`
  supplies raw code. The preview creates a row per edge at line 983. Bound source bytes before
  normalization, distinct nodes before inserting, and the product against remaining edges
  before creating any edges for that hop. Drop partial output on failure. Keep the original text
  for the existing fallback and copy action. GOAT 1 `bd37d35b333` delegates layout to Pele
  (`apps/mobile/src/native/mermaidDiagrams.ts:74`), so Swift needs its own drawing budget.
- P20L-02..05. Follow RN `262794c8b540` and its shared opener vectors for feed, streaming,
  rich blocks, prompt links, images and Library. Keep the caller's own info-string policy.
  Leave GenUI, MCP, Priority, application configuration and public wire contracts alone.
- Verify focused Swift parser and caller regressions on the combined branch and check the diff.
  Device and release evidence belong to integration.
