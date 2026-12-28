// Markdown that needs the HTML parser before its chunk arrived (lib/markdown/markdownHtmlParser.ts).
import { useSyncExternalStore, type ReactElement } from "react";
import {
  loadMarkdownHtmlParser,
  markdownHtmlParserState,
  subscribeMarkdownHtmlParser,
  type MarkdownHtmlParserState,
} from "../lib/markdown/markdownHtmlParser.ts";
import { webT } from "../i18n/index.ts";
import { Button } from "../components/ui/button";
import { isProvisionalMarkdown, provisionalMarkdown } from "../components/chat/markdownRenderer";

export const useMarkdownHtmlParserState = (): MarkdownHtmlParserState =>
  useSyncExternalStore(subscribeMarkdownHtmlParser, markdownHtmlParserState, markdownHtmlParserState);

/**
 * The message's element, drawn again once the parser arrives (its state is an argument so the compiled caller does).
 * When the parser did not load, a message that needs it shows its source as plain text with a retry.
 */
export function renderMarkdownWithParser(
  render: (text: string) => ReactElement,
  text: string,
  parser: MarkdownHtmlParserState,
): ReactElement {
  const element = render(text);
  if (parser !== "failed" || !isProvisionalMarkdown(element)) return element;
  return provisionalMarkdown(
    <div data-markdown-html-parser-failed="">
      <pre className="whitespace-pre-wrap break-words font-sans">{text}</pre>
      <p role="alert" className="mt-2 flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
        {webT("app.chunkLoadFailed")}
        <Button type="button" size="xs" variant="outline" onClick={() => { loadMarkdownHtmlParser().catch(() => undefined); }}>
          {webT("app.errorBoundary.tryAgain")}
        </Button>
      </p>
    </div>,
  );
}
