// Seam (lane F, owner 2026-11-30, gap seen in Dev 9514279): v1 apps/web/src @916b5ccc imports
// @goat/shared/markdownPipeline (packages/shared/src/markdownPipeline.ts, lifted byte-identical next door). Everything is
// v1's except one GOAT 2 delta: shouldPreserveAssistantLineBreaks is true for every assistant answer, so a single newline
// renders as a line break (remarkBreaks, v1's CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS). v1 keeps them only in a
// '\u2605 Insight' block (markdownPipeline.ts:770-771; TimelineAssistantRows.tsx:65/107 pass it to ChatMarkdown), which
// turned line-by-line answers ('1\n2\n…\n200') into one paragraph. The owner left the choice to lane F.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export * from "../../../../packages/shared/src/markdownPipeline.ts";

export function shouldPreserveAssistantLineBreaks(_text: string): boolean {
  return true;
}
