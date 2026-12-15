// The Markdown parsers thread-link scanning (threadLinks.ts) needs only for text in which code could
// hide a link. They live apart from threadLinks.ts so a bundle can load remark-gfm, and the GFM
// extensions behind it, on the first such text instead of at app start (the mobile app does: see
// apps/mobile/startup-module-redirects.js).
import type { Root } from "mdast";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";

// GFM like the chat renderer, so footnotes and other GFM containers hold prose, not code.
const markdownParser = unified().use(remarkParse).use(remarkGfm);
const plainMarkdownParser = unified().use(remarkParse);

/** Parses with GFM when the text has footnotes, otherwise with plain CommonMark. */
export function parseThreadLinkMarkdown(markdown: string, footnotes: boolean): Root {
  return (footnotes ? markdownParser : plainMarkdownParser).parse(markdown);
}
