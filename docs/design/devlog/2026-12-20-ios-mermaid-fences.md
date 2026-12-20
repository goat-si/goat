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

## Changes and focused verification

- `5803cbbd383` checks 640 KiB of UTF-8 before normalization, preserving the 600,000-space
  sequence fixture from #6799. Flowcharts permit 1,024 nonempty statements, 128 unique nodes
  and 256 edges. At `RichRenderers/MermaidDiagramView.swift:402`, each right group is limited
  to remaining edges divided by left occurrences, including repeated IDs. The preview at
  line 1258 shows the unmodified source on overflow. The 2,000 by 2,000 regression returns
  empty node and edge arrays. Original red at `94794870052` had 12 failed assertions.
- `03766dc8bcb`, `803c8c8b86b` and `655bc7219c3` use a scalar scan with explicit caller rules.
  The fixture in `apps/mobile-ios/Tests/Fixtures/` has the same Git blob
  (`7e8c997f216f991d445bf426765319dc2c6626ef`) as the 15 RN vectors at
  `262794c8b540:packages/goat2-client/src/shared/fenceOpenerVectors.json`.
  In the caller tests, the original code failed 11 assertions with new-API checks removed
  for that run. Integration tests then caught four CRLF and Unicode failures, two streaming
  fast-path failures and six prompt and gallery assertions. All now pass.
- The feed rejects backtick info in backtick fences. A rich block also rejects embedded CR.
  Streaming uses JS dot terminators and permits backticks in info. Library accepts up to
  three JS whitespace scalars. Prompt links skip closed fences only. Gallery images stay
  hidden through the open tail. Both scans track quote depth. They remain line readers,
  without the RN parser's full nested list handling.

Observed on the code at `655bc7219c3`, 44 selected XCTest cases passed, zero skipped or failed.
The Light and Dark headless renders showed the Mermaid source and Copy control after switching
static rendering to the feed's wrapped code convention. Live scrolling still uses ScrollView.

```sh
swift test --package-path apps/mobile-ios -j 4 --filter 'MermaidBudgetTests|FenceOpenerParityTests|ThreadRichFenceRouteTests|ThreadPromptLinkTests|ThreadMarkdownImageTests|HostMemoryReaderTests|RichLineScannersTests|ThreadFeedMarkdownScanTests|Wave10ERichRenderersTests.test(Mermaid|Detects)|Wave7DThreadFeedQualityTests.testP(02|12)Markdown|ThreadFeedRestRenderTests.testRichFencesAndArtifactChip'
git diff --check 68f2cfdf488..655bc7219c3
```

NOT RUN: full suite, device or simulator, PR and CI gates, release, or trunk integration.
For integrated QA, stream a short Mermaid fence, check code until closure and then the diagram.
Compare a 16 by 16 group with 17 by 17, check the second shows selectable source and copies
the original in both palettes. Exercise shorter and longer closers, CRLF and quote boundaries
in the feed, copied prompt and image gallery. Verify Library preserves comments in fenced code.
