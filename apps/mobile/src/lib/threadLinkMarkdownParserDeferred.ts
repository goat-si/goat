// Metro hands this module to every mobile import of packages/shared/src/threadLinkMarkdownParser.ts
// (see startup-module-redirects.js). threadLinks.ts imports it from app start, and the real module's
// remark-gfm import evaluates about 100 modules. Thread-link scanning parses only text with a thread
// link and a fence-like line, so most launches never load the parser. The load is a synchronous
// require, so every caller (a notification tap, a deep link, a background refresh) gets the same tree.
import type * as ThreadLinkMarkdownParser from "@goat2/shared/threadLinkMarkdownParser";

type ThreadLinkMarkdownParserModule = typeof ThreadLinkMarkdownParser;

export function createDeferredThreadLinkMarkdownParser(
  load: () => ThreadLinkMarkdownParserModule,
): ThreadLinkMarkdownParserModule {
  let loaded: ThreadLinkMarkdownParserModule | undefined;
  return {
    parseThreadLinkMarkdown: (markdown, footnotes) =>
      (loaded ??= load()).parseThreadLinkMarkdown(markdown, footnotes),
  };
}

// The package export carries a "default" condition, so this require() resolves by package name;
// metro.config.js leaves this module's own resolution alone, so it reaches the real parser.
const deferred = createDeferredThreadLinkMarkdownParser(
  () =>
    require("@goat2/shared/threadLinkMarkdownParser") as ThreadLinkMarkdownParserModule,
);

export const parseThreadLinkMarkdown = deferred.parseThreadLinkMarkdown;
