// Seam (lane F, owner 2026-11-30, gaps seen in Dev 9514279 and 52290b4): v1 apps/web/src @916b5ccc imports
// @goat/shared/markdownPipeline (packages/shared/src/markdownPipeline.ts, lifted byte-identical next door). Everything is
// v1's except two GOAT 2 deltas for assistant answers:
// 1. shouldPreserveAssistantLineBreaks is true for every assistant answer, so a single newline renders as a line break
//    (remarkBreaks, v1's CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS). v1 keeps them only in a '\u2605 Insight' block
//    (markdownPipeline.ts:770-771; TimelineAssistantRows.tsx:65/107 pass it to ChatMarkdown), which turned line-by-line
//    answers ('1\n2\n…\n200') into one paragraph. The owner left the choice to lane F.
// 2. Single-tilde strikethrough is off: both assistant lists end with [remarkGfm, { singleTilde: false }], which
//    reconfigures their remark-gfm entry the way v1's CHAT_USER_MARKDOWN_REMARK_PLUGINS does for user messages
//    (markdownPipeline.ts:306-311). Korean answers write ranges with '~' ('1만~2만 줄, 3~4일'), and v1's GFM default struck
//    the text between two of them; ~~double~~ still strikes.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import remarkGfm from "remark-gfm";
import type { Pluggable, PluggableList } from "unified";
import * as v1 from "../../../../packages/shared/src/markdownPipeline.ts";

export * from "../../../../packages/shared/src/markdownPipeline.ts";

export function shouldPreserveAssistantLineBreaks(_text: string): boolean {
  return true;
}

const NO_SINGLE_TILDE: Pluggable = [remarkGfm, { singleTilde: false }];

export const CHAT_MARKDOWN_REMARK_PLUGINS: PluggableList = [...v1.CHAT_MARKDOWN_REMARK_PLUGINS, NO_SINGLE_TILDE];

export const CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS: PluggableList = [
  ...v1.CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  NO_SINGLE_TILDE,
];
