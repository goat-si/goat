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
import type { Code, Construct, Effects, Extension, State, Tokenizer } from "micromark-util-types";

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

const AUTOLINKS: ReadonlySet<string | undefined> = new Set(["protocolAutolink", "wwwAutolink"]);

/**
 * A bare address takes every character up to a space, so for it and the constructs it is made of, the text ends where mark
 * syntax starts. The parser itself still has to get the character that is there.
 */
function endAtSyntax(construct: Construct, there: { code: Code } = { code: null }): Construct {
  return {
    ...construct,
    tokenize(effects, ok, nok) {
      const { now } = this;
      let finished = false;
      const finish = (next: State): State => () => {
        finished = true;
        return next(there.code);
      };
      const guard = (state: State): State => (code) => {
        const atSyntax = syntax.has(now().offset);
        if (code !== null || !atSyntax) there.code = code;
        const next = state(atSyntax ? null : code);
        return next && !finished ? guard(next) : next;
      };
      const part = (inner: Parameters<Effects["attempt"]>[0]) => ("tokenize" in inner ? endAtSyntax(inner as Construct, there) : inner);
      const bounded: Effects = {
        ...effects,
        attempt: (inner, ...states) => effects.attempt(part(inner), ...states),
        check: (inner, ...states) => effects.check(part(inner), ...states),
      };
      return guard(construct.tokenize.call(this, bounded, finish(ok), finish(nok)));
    },
  };
}

function endAutolinksAtSyntax(extension: Extension): Extension {
  if (!extension.text) return extension;
  const ended = (construct: Construct) => (AUTOLINKS.has(construct.name) ? endAtSyntax(construct) : construct);
  const text = Object.entries(extension.text).map(([code, constructs]) => [
    code,
    Array.isArray(constructs) ? constructs.map(ended) : constructs && ended(constructs),
  ]);
  return { ...extension, text: Object.fromEntries(text) as Extension["text"] };
}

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

interface Point {
  readonly offset?: number;
}

interface TreeNode {
  type?: string;
  position?: { readonly start: Point; readonly end: Point };
  data?: object;
  children?: TreeNode[];
}

const within = (node: TreeNode, [start, end]: SourceRange) => {
  const from = node.position?.start.offset;
  const to = node.position?.end.offset;
  return from !== undefined && to !== undefined && from >= start && to <= end;
};

// The syntax belongs to the mark's place in the source: a later plugin may parse that place again.
function wrapped(mark: InlineMark, children: TreeNode[], opener: Point | undefined): TreeNode {
  const start = opener ?? children[0]?.position?.start;
  const end = children.at(-1)?.position?.end;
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
  let opener: Point | undefined;
  let before: TreeNode["position"];
  for (const child of node.children) {
    // The syntax leaves nothing behind, and does not end a mark: an inner one counts as its text.
    if (child.type === SYNTAX) {
      before = child.position;
      const last = children.at(-1);
      if (current && last?.position && before?.start.offset === current.source[1]) {
        last.position = { start: last.position.start, end: before.end };
      }
      continue;
    }
    const mark = marks.find((known) => within(child, known.source));
    if (!mark) {
      wrapChildren(child, marks);
      children.push(child);
    } else if (mark === current) {
      covered.push(child);
      children[children.length - 1] = wrapped(mark, covered, opener);
    } else {
      covered = [child];
      opener = before?.end.offset === mark.source[0] ? before.start : undefined;
      children.push(wrapped(mark, covered, opener));
    }
    current = mark;
  }
  node.children = children;
}

/**
 * The parser, told where the mark syntax of its text is. It wraps what each mark covers, before a plugin replaces nodes. A mark
 * that starts inside emphasis and ends after it becomes one per part.
 */
export function parseWithInlineMarks<Parse extends (document: string, ...rest: never[]) => unknown>(
  parse: Parse,
  data: { micromarkExtensions?: Extension[] },
): Parse {
  let adapted: Extension[] | undefined;
  return ((document: string, ...rest: never[]) => {
    if (!adapted) data.micromarkExtensions = adapted = (data.micromarkExtensions ?? []).map(endAutolinksAtSyntax);
    const scan = scanInlineMarks(document);
    const outer = syntax;
    syntax = new Map(scan?.cuts);
    try {
      const tree = parse(document, ...rest);
      if (scan && scan.cuts.length > 0) wrapChildren(tree as TreeNode, scan.marks);
      return tree;
    } finally {
      syntax = outer;
    }
  }) as Parse;
}
