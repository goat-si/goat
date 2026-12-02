// Seam (bundle split): drop-in replacement for lifted v1 lib/incrementalHighlighting.ts with ZERO static
// import of @pierre/diffs. Uses the real renderTokenLines bound synchronously by lazySyntaxHighlighting.ts
// before any highlighter resolves, with a minimal plain-token span fallback if called directly in isolation.
import type {
  DiffsHighlighter,
  ThemedToken,
  TokensResult,
  renderTokenLines as PierreRenderTokenLines,
} from "@pierre/diffs";

import type { DiffThemeName } from "./lazyDiffTheme.ts";

type RenderTokenLinesFn = typeof PierreRenderTokenLines;
type RenderedLines = ReturnType<RenderTokenLinesFn>;

function fallbackTokenStyle(token: ThemedToken): string | undefined {
  const parts: string[] = [];
  if (token.color) parts.push(`color:${token.color}`);
  if (token.bgColor) parts.push(`background-color:${token.bgColor}`);
  return parts.length > 0 ? parts.join(";") : undefined;
}

const fallbackRenderTokenLines: RenderTokenLinesFn = (lines) =>
  lines.map((line) => ({
    type: "element" as const,
    tagName: "span" as const,
    properties: { class: "line" },
    children: line.map((token) => {
      const style = fallbackTokenStyle(token);
      return {
        type: "element" as const,
        tagName: "span" as const,
        properties: style ? { style } : {},
        children: [{ type: "text" as const, value: token.content }],
      };
    }),
  })) as RenderedLines;

let boundRenderTokenLines: RenderTokenLinesFn | null = null;

/** Called synchronously by lazySyntaxHighlighting.ts once @pierre/diffs finishes loading. */
export function bindRenderTokenLines(fn: RenderTokenLinesFn | undefined): void {
  if (typeof fn === "function") {
    boundRenderTokenLines = fn;
  }
}

function renderLines(tokens: ThemedToken[][]): RenderedLines {
  return (boundRenderTokenLines ?? fallbackRenderTokenLines)(tokens, {});
}

function highlightedDocument(
  result: TokensResult,
  lines = renderLines(result.tokens),
): { type: "root"; children: RenderedLines } {
  return {
    type: "root" as const,
    children: [
      {
        type: "element" as const,
        tagName: "pre",
        properties: {
          class: "diffs",
          style:
            result.rootStyle === false
              ? undefined
              : (result.rootStyle ??
                [
                  result.fg != null ? `color:${result.fg}` : "",
                  result.bg != null ? `background-color:${result.bg}` : "",
                ]
                  .filter(Boolean)
                  .join(";")),
          tabIndex: 0,
        },
        children: [
          {
            type: "element" as const,
            tagName: "code",
            properties: {},
            children: lines.flatMap((line, index) =>
              index === 0 ? [line] : [{ type: "text" as const, value: "\n" }, line],
            ),
          },
        ],
      },
    ],
  };
}

export function highlightCodeToHast(
  highlighter: DiffsHighlighter,
  code: string,
  language: string,
  theme: DiffThemeName,
) {
  return highlightedDocument(highlighter.codeToTokens(code, { lang: language, theme }));
}

export function createIncrementalHighlightedDocument(
  highlighter: DiffsHighlighter,
  language: string,
  theme: DiffThemeName,
) {
  const options = { lang: language, theme };
  let shell: TokensResult | undefined;
  let tokenizer: ReturnType<DiffsHighlighter["createStreamTokenizer"]> | undefined;
  let previous = "";
  const completedLines: RenderedLines = [];

  function dispose() {
    tokenizer?.dispose();
    tokenizer = undefined;
    previous = "";
    completedLines.length = 0;
  }

  return Object.assign(
    (code: string) => {
      // ANSI and partial CRLF sequences need the full-source normalization path.
      if (language === "ansi" || code.includes("\r")) {
        dispose();
        return highlightCodeToHast(highlighter, code, language, theme);
      }
      if (!code.startsWith(previous)) dispose();
      // Created on first use so an unknown language throws inside the caller's fallback.
      shell ??= highlighter.codeToTokens("", options);
      tokenizer ??= highlighter.createStreamTokenizer(options);
      const update = tokenizer.enqueue(code.slice(previous.length));
      if (update instanceof Promise) {
        dispose();
        void update.catch(() => {});
        return highlightCodeToHast(highlighter, code, language, theme);
      }
      previous = code;
      let line: ThemedToken[] = [];
      for (const token of update.stable) {
        if (token.content === "\n") {
          completedLines.push(...renderLines([line]));
          line = [];
        } else line.push(token);
      }
      // Completed line nodes retain their identity while the final line changes.
      return highlightedDocument(shell, [
        ...completedLines,
        ...renderLines([update.unstable]),
      ]);
    },
    { dispose },
  );
}
