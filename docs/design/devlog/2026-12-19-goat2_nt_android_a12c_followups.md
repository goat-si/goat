# 2026-12-19 · goat2_nt_android_a12c_followups

Lane A12, third PR. Built on #6712 (1cf4264946), with the trunk at 52f957cf26 merged in.

## Scope

Parity pass 12 row N13-101 (P2): with math rendering turned off, inline math still rendered. RichBlockView dropped the
document's mathRenderingEnabled before MarkdownText, ParagraphView and TableView, and MarkdownText read only the rich
content scope. RN passes the flag to every text block (native/EnrichedMarkdownText.tsx:314-317).

## Change

- RichMarkdownDocument.kt passes its mathRenderingEnabled to every text block through a composition local; MarkdownText
  uses it before falling back to the scope's value.
- InlineMathSettingTest (Robolectric): the document turns math off while the scope turns it on, and inline math stays
  source text in paragraphs, headings, lists, quotes and tables.

## Results

- Red 165f4b15b7, fix 483c24655a. The gate runs on the lidge relay (this Mac is at its disk floor for Gradle).
