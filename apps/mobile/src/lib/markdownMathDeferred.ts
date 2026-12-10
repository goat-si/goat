// Metro hands this module to every mobile import of @goat/shared/markdownMath (see
// startup-module-redirects.js): composer tokens reach it from app start, and the real module's
// remark-math import evaluates KaTeX. Text without a math opener never loads the parser.
import type * as MarkdownMath from "@goat/shared/markdownMath";

type MarkdownMathModule = typeof MarkdownMath;

// Every opener the real parser accepts ($, \( and \[, ```math and ~~~math) contains one of these.
const MATH_OPENER_CHARACTER = /[$\\`~]/;

export function createDeferredMarkdownMath(load: () => MarkdownMathModule): MarkdownMathModule {
  let loaded: MarkdownMathModule | undefined;
  const markdownMath = () => (loaded ??= load());
  return {
    parseMarkdownWithMath: (source) => markdownMath().parseMarkdownWithMath(source),
    markdownMathRanges: (source, tree) =>
      tree === undefined && !MATH_OPENER_CHARACTER.test(source)
        ? []
        : markdownMath().markdownMathRanges(source, tree),
    // The real mathKind answers null for any class without language-math.
    mathKind: (className) =>
      className?.includes("language-math") ? markdownMath().mathKind(className) : null,
  };
}

// The package export lists only an "import" condition, which a require() call does not match, so
// this names the source file; metro.config.js leaves this module's own resolution alone.
const deferred = createDeferredMarkdownMath(
  () => require("../../../../packages/v1/shared/src/markdownMath.ts") as MarkdownMathModule,
);

export const parseMarkdownWithMath = deferred.parseMarkdownWithMath;
export const markdownMathRanges = deferred.markdownMathRanges;
export const mathKind = deferred.mathKind;
