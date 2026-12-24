// How `:mark[text]{rank=1 tone=good}` reaches a Markdown tree. @goat2/client finds the marks in the source. Here the Markdown
// parser skips their syntax at exactly those places, and what a mark covers is wrapped in a `mark` element. The source keeps
// its offsets, which task edits and file citations rely on.
import {
  type InlineMark,
  type InlineMarkScan,
  scanInlineMarks,
  type SourceRange,
} from "@goat2/client/inline-mark-text";
import type { directiveFromMarkdown } from "mdast-util-directive";
import { markdownLineEnding } from "micromark-util-character";
import type { Construct, Extension, State, Tokenizer } from "micromark-util-types";

export {
  holdBackIncompleteMark,
  MARK_RANKS,
  MARK_TONES,
  type MarkRank,
  type MarkTone,
  stripInlineMarks,
} from "@goat2/client/inline-mark-text";

declare module "micromark-util-types" {
  interface TokenTypeMap {
    inlineMarkSyntax: "inlineMarkSyntax";
    /** The part of the syntax on one line. */
    inlineMarkSyntaxLine: "inlineMarkSyntaxLine";
  }
}

const COLON = 58;
const RIGHT_BRACKET = 93;
const SYNTAX = "inlineMarkSyntax";
const SYNTAX_LINE = "inlineMarkSyntaxLine";

// The mark syntax of the text being parsed: where each piece starts, and where it ends. Parsing is synchronous.
let syntax: ReadonlyMap<number, number> = new Map();

const tokenizeSyntax: Tokenizer = function (effects, ok, nok) {
  const { now } = this;
  let end = 0;
  return start;

  function start(code: number | null) {
    const known = syntax.get(now().offset);
    if (known === undefined) return nok(code);
    end = known;
    effects.enter(SYNTAX);
    return lineStart(code);
  }

  // A quote or list marker in front of the next line is not part of the text, so the end may be passed.
  function lineStart(code: number | null): State | undefined {
    if (code === null || now().offset >= end) {
      effects.exit(SYNTAX);
      return ok(code);
    }
    if (markdownLineEnding(code)) {
      effects.enter("lineEnding");
      effects.consume(code);
      effects.exit("lineEnding");
      return lineStart;
    }
    effects.enter(SYNTAX_LINE);
    return inLine(code);
  }

  function inLine(code: number | null): State | undefined {
    if (code === null || markdownLineEnding(code) || now().offset >= end) {
      effects.exit(SYNTAX_LINE);
      return lineStart(code);
    }
    effects.consume(code);
    return inLine;
  }
};
const skipSyntax: Construct = { name: SYNTAX, tokenize: tokenizeSyntax };

export const inlineMarkSyntax: Extension = { text: { [COLON]: skipSyntax, [RIGHT_BRACKET]: skipSyntax } };

export const inlineMarkFromMarkdown: ReturnType<typeof directiveFromMarkdown> = {
  enter: {
    [SYNTAX](token) {
      this.enter({ type: SYNTAX } as never, token);
    },
  },
  exit: {
    [SYNTAX](token) {
      this.exit(token);
    },
  },
};

/** The parser, told where the mark syntax of its text is. */
export function parseWithInlineMarks<Parse extends (document: string, ...rest: never[]) => unknown>(parse: Parse): Parse {
  return ((document: string, ...rest: never[]) => {
    const outer = syntax;
    syntax = new Map(scanInlineMarks(document)?.cuts);
    try {
      return parse(document, ...rest);
    } finally {
      syntax = outer;
    }
  }) as Parse;
}

interface TreeNode {
  type?: string;
  position?: { readonly start: { readonly offset?: number }; readonly end: { readonly offset?: number } };
  data?: object;
  children?: TreeNode[];
}

const within = (node: TreeNode, [start, end]: SourceRange) => {
  const from = node.position?.start.offset;
  const to = node.position?.end.offset;
  return from !== undefined && to !== undefined && from >= start && to <= end;
};

function wrapped(mark: InlineMark, children: TreeNode[]): TreeNode {
  const [start, end] = [children[0]?.position?.start, children.at(-1)?.position?.end];
  return {
    type: "inlineMark",
    children,
    data: { hName: "mark", hProperties: { dataMarkRank: String(mark.rank), dataMarkTone: mark.tone } },
    ...(start && end ? { position: { start, end } } : {}),
  };
}

function wrapChildren(node: TreeNode, marks: InlineMarkScan["marks"]): void {
  if (!node.children) return;
  const children: TreeNode[] = [];
  let current: InlineMark | undefined;
  let covered: TreeNode[] = [];
  for (const child of node.children) {
    // The syntax leaves nothing behind, and does not end a mark: an inner one counts as its text.
    if (child.type === SYNTAX) continue;
    const mark = marks.find((known) => within(child, known.source));
    if (!mark) {
      wrapChildren(child, marks);
      children.push(child);
    } else if (mark === current) {
      covered.push(child);
      children[children.length - 1] = wrapped(mark, covered);
    } else {
      covered = [child];
      children.push(wrapped(mark, covered));
    }
    current = mark;
  }
  node.children = children;
}

/** Wraps what each mark of the source covers. A mark that starts inside emphasis and ends after it becomes one per part. */
export function wrapInlineMarks(tree: TreeNode, source: string): void {
  const scan = scanInlineMarks(source);
  if (scan && scan.cuts.length > 0) wrapChildren(tree, scan.marks);
}
