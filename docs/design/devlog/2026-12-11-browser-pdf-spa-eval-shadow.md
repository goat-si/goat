# Browser Use live-web P1: PDF reading, slow-SPA recovery, evaluate truncation, shadow slot order

## Goal

Four field-reported Browser Use problems, fixed on both backends (Desktop automation port and the host's direct-CDP
backend), each with a failing-first regression test:

1. tab.read() on a PDF tab answered viewer stub text (dashes) and tab.fetch() of a PDF answered the raw file bytes.
2. A slow single-page app that never fires its load event wedged the tab after the navigation deadline.
3. tab.evaluate() cut long results at about 4 KB without saying so.
4. waitFor({ text }) read slotted light-DOM text out of composed order (follow-up to #5242).

## Baseline & Audit Evidence

Baseline: origin/goat2 853902ddd3 (2026-12-11).

- Shadow order (observed in code): the text collector in packages/secret-redaction/src/pageWitness.ts and its copy
  crates/goat2-host-screen/src/direct_cdp/js/page_wait.js pushed a shadow host's slotted light children after all of
  its shadow children and never expanded a SLOT, so "Total: 42 USD incl. tax" read as "Total: incl. tax 42 USD" and a
  filled slot's fallback text counted.
- evaluate (observed in code): Desktop maskAndAdmitJsonValue (apps/desktop/src/preview/automation/AutomationActions.ts)
  capped every string at maxRunChars (4096) and dropped values past the node and depth caps, ignoring the cut flag;
  the cell prelude answered only answer.result. Direct CDP replaced values past depth 16 with "[max-depth]" silently.
- Slow SPA (observed): Desktop loadUrlAllowingRedirects awaited wc.loadURL(), which settles on did-finish-load only,
  with no deadline. Direct CDP: Page.navigate answers only once the document response arrives; against a server that
  never answers it blocked to the op deadline and the navigation stayed pending, after which every page-script call
  on the tab (status, observe, read) blocked to its own deadline (reproduced with a real Chromium: each status took
  its full 4 s budget). A committed page that never fired load answered unknown and latched the tab.
- PDF (observed): the old extractor turned a Chrome-printed PDF (Identity-H fonts with ToUnicode maps) into
  "! á\nÚ B ú , é ó"; Desktop tab.fetch() never asked for extraction; the direct-CDP page fetch decoded PDF bytes as
  UTF-8; read only took the PDF path when the observed text was completely empty.

## Decisions

- PDF extraction runs on the trusted side (Node on Desktop, Rust on the host) before masking, so extracted text is
  masked like page text. One extractor design in two copies (apps/desktop/src/screen/PdfText.ts and
  crates/goat2-host-screen/src/direct_cdp/pdf_text.rs) checked against the same fixtures
  (crates/goat2-host-screen/src/direct_cdp/testdata/pdf, made by make_fixtures.py; the Chrome print is sanitized: font
  programs and Type3 glyph drawings emptied). Hard caps: 4 MiB input, 20k objects, 1k pages, 4 MiB per inflated
  stream, 32 MiB inflated total, 2M operators, nesting 32, form depth 4, 512k output characters. Encrypted documents
  are reported, never decrypted. flate2 joins goat2-host-screen (already in the lockfile via goat2-host-assets).
- tab.fetch() of a PDF answers text plus pdf: { status, pages, note? } and never the file bytes; a PDF is recognised by
  content type or by %PDF- in its first KiB, read up to 4 MiB and moved as base64.
- tab.read(): a PDF tab is read from the document whatever the viewer shows; a page that only embeds a PDF keeps its
  own text when the fetch answers another type.
- tab.evaluate() keeps answering the raw value when nothing was cut; when the browser cut it, it answers
  { truncated: true, value, totalChars, returnedChars, cutStrings?, omittedValues?, nextStep } (skill references
  updated). The caps themselves are unchanged.
- Navigation settles by its deadline (250 ms kept back for the answer): a committed document counts as landed and
  keeps loading; an uncommitted navigation is stopped (wc.stop / Page.stopLoading) and answers unknown, which observe()
  clears as before.
- Direct-CDP headless Chromium downloads a PDF it is navigated to (Page.navigate answers isDownload), so headless tabs
  read PDFs through tab.fetch(); read's PDF branch (headful viewer) is a pure function with its own tests.
- tab.pdf()'s printed-secret check uses scanPdfText: every string the document shows (page tree plus streams no page
  uses) and fail-closed: a cap, an undecodable stream, a parse error, a form past the depth cap, encryption or any
  glyph without a Unicode map withholds the bytes. Reading keeps the page-tree rules.
- Independent review (codex gpt-6.1-terra, reasoning high), read-only: round 1 at 2b11cfc4a1 (3 P1: repeated stream
  references, CMap range work, magic bytes split across reads; 2 P2: history-lost refusal, fail-open print scan),
  round 2 at 387fe1c3d1 (3 P1: codespace scan per glyph, Rust raw copies before the budget check, scan completeness).
  round 3 at 773c515716 (2 P1: long CMap destinations, decoded output built before the sink cap), round 4 at
  1290c2ef08 (1 P1: a /W range with an absurd CID looped forever; 1 P2: multi-unit glyph names), round 5 at
  dfc0c9696e (exhaustive loop walk: object-stream offset aliases, Rust deep clones and linear Dict lookup, the TS
  object-header regex backtracking, ASCII85 expansion; plus failed-object re-parses, trailers inside strings and
  shared Differences/Widths found in the lane's own sweep), round 6 at fd2dd5f424 (2 P1: shared /Kids, /Contents and
  /Filter arrays walked once per node, page or reference with no charge; parse budgets checked only after an object
  was built, so offsets into whitespace before one array kept 16.2M values), round 7 at 0871731854 (1 P1: the outer
  walk of a /W array shared by many Type0 fonts was uncharged when its width lists were empty or its ranges
  reversed; each entry now counts before its payload is read). Each fixed with a failing-first test in
  both suites where it applies (apps/desktop/src/screen/PdfTextBounds.test.ts, crates/goat2-host-screen/src/
  direct_cdp/pdf_text_bounds_tests.rs). The owner asked for review until 0 P0/P1, so rounds run past the
  repository's two-round default.
- Extractor resource bounds, per document: 4 MiB input, 32 MiB parsed bytes, 32 MiB decoded bytes (input and output
  of every stream read), 4 MiB per stream and per filter stage, 20k objects, 1k pages, 1M mapping entries (CMap
  writes, codespace ranges, widths, Differences), 4M mapped UTF-16 units and 256 per mapping, 2M operators and
  glyphs, nesting 32, form depth 4, 512k output units. Dictionaries are hashed; shared structures are referenced.
  Round 6 adds 1M parsed values (counted as each value is built; each parse sees only the parsed bytes left) and 1M
  units of work (each page-tree edge, content reference, stream read and filter stage, charged before it is
  followed). Content operands count against the operator budget and CMap array items against the mapping budget as
  they are built.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_feat-browser-pdf-spa-eval-shadow | browser live-web P1 lane | all four items | see the PR (2026-12-11) |

## Verification Proofs

Recorded in the PR body with commands and results on the exact head. Observed on 773c515716's parent fixes:
cargo test --locked -p goat2-host-screen -p goat2-screen-cell -p goat2-host-skills all green; clippy -D warnings and
fmt --check clean; apps/desktop node --test full suite 0 failures; pnpm -r typecheck 0; check-discipline 0 findings;
packages/secret-redaction vitest 525 passed. pnpm check:ratchets: every lane-owned ratchet passes;
host-core-src-lines fails 119680/119679 on origin/goat2 64b0d790b5 itself (this branch changes no file under
crates/goat2-host-core).

NOT RUN: live GOAT Desktop app session against real PDF and slow-SPA sites (behavior proven by unit and integration
tests with fakes and a real headless Chromium for direct CDP); headful Chrome PDF viewer through direct CDP; cross-OS
(Windows/Linux) runs; CPU-load flake proofs (no new fake-child deadline tests).

## Open Gaps

- Direct-CDP open/goto of a PDF URL in headless Chromium still answers unknown (the browser downloads it); agents read
  it with tab.fetch(). A clearer refusal would be a new wire reason (contract change), left for a follow-up.
- A page that embeds a PDF next to its own text answers the page text only; reading the embedded document needs
  tab.fetch() of its src.
- Encrypted PDFs (even owner-password-only ones) answer a note, not text.

