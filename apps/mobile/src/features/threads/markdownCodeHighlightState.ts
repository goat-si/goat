import { useMemo } from "react";

import { resolveHighlightLanguage } from "../../lib/highlightLanguage";
import { highlightCode, type HighlightedLines, type HighlightScheme } from "../../lib/highlights";
import { MAX_CHAT_HIGHLIGHT_CHARACTERS } from "../../native/codeBlockMarkdown";

/**
 * Colours code shown inline in the feed (fences, REPL cells, workflow scripts, review comments).
 * Code past MAX_CHAT_HIGHLIGHT_CHARACTERS stays plain wherever it is shown: it is lexed and
 * expanded on the JS thread and every token becomes a nested Text.
 */
export function useMarkdownCodeHighlight(input: {
  readonly code: string;
  readonly enabled: boolean;
  readonly language: string | null | undefined;
  readonly theme: HighlightScheme;
}): HighlightedLines | null {
  const { code, enabled, theme } = input;
  const language = input.language?.trim();
  return useMemo(
    () =>
      enabled && language && code.length <= MAX_CHAT_HIGHLIGHT_CHARACTERS
        ? highlightCode(code, resolveHighlightLanguage({ language }), theme)
        : null,
    [code, enabled, language, theme],
  );
}
