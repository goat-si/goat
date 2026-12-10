// One scenario for the syntax-token merge of commands with embedded scripts, run by @goat2/client, the web timeline
// (apps/web seam embeddedScriptTokens) and the phone (apps/mobile lib/highlights) so all three answer the same lines.
import type { EmbeddedScript, SyntaxToken, SyntaxTokenLines } from "../embeddedScriptTokens.ts";

/**
 * A stand-in for a grammar: runs of letters and digits are "<language>-w", every other run "<language>-p", offsets
 * counted over the whole text including line breaks. Throws for "unknown", as a highlighter does for a missing grammar.
 */
export function scenarioTokenize(text: string, language: string): SyntaxTokenLines {
  if (language === "unknown") throw new Error("Language not found");
  const lines: SyntaxToken[][] = [];
  let lineStart = 0;
  for (const lineBreak of [...text.matchAll(/\r?\n/gu), undefined]) {
    const end = lineBreak?.index ?? text.length;
    const tokens: SyntaxToken[] = [];
    for (const run of text.slice(lineStart, end).matchAll(/[A-Za-z0-9]+|[^A-Za-z0-9]+/gu)) {
      const word = /^[A-Za-z0-9]/u.test(run[0]);
      tokens.push({ content: run[0], offset: lineStart + run.index, color: language + (word ? "-w" : "-p") });
    }
    lines.push(tokens);
    if (lineBreak) lineStart = lineBreak.index + lineBreak[0].length;
  }
  return lines;
}

export interface EmbeddedScriptTokensCase {
  readonly name: string;
  readonly code: string;
  /** What the shell parser (v1 work-log/embedded-scripts) finds in code. */
  readonly embedded: ReadonlyArray<EmbeddedScript>;
  /** [content, color] per token, per line, after the merge. */
  readonly expected: ReadonlyArray<ReadonlyArray<readonly [string, string]>>;
}

export const EMBEDDED_SCRIPT_TOKEN_CASES: ReadonlyArray<EmbeddedScriptTokensCase> = [
  {
    name: "python -c restyles the inline script and keeps the shell quotes",
    code: "python3 -c 'print(1)'",
    embedded: [
      {
        language: "python",
        text: "print(1)",
        starts: [12, 13, 14, 15, 16, 17, 18, 19],
        ends: [13, 14, 15, 16, 17, 18, 19, 20],
      },
    ],
    expected: [
      [
        ["python3", "shellscript-w"],
        [" -", "shellscript-p"],
        ["c", "shellscript-w"],
        [" '", "shellscript-p"],
        ["print", "python-w"],
        ["(", "python-p"],
        ["1", "python-w"],
        [")", "python-p"],
        ["'", "shellscript-p"],
      ],
    ],
  },
  {
    name: "a heredoc script restyles its own lines only",
    code: "node <<EOF\nlet a\nEOF",
    embedded: [{ language: "javascript", text: "let a\n", starts: [11, 12, 13, 14, 15, 16], ends: [12, 13, 14, 15, 16, 17] }],
    expected: [
      [
        ["node", "shellscript-w"],
        [" <<", "shellscript-p"],
        ["EOF", "shellscript-w"],
      ],
      [
        ["let", "javascript-w"],
        [" ", "javascript-p"],
        ["a", "javascript-w"],
      ],
      [["EOF", "shellscript-w"]],
    ],
  },
  {
    name: "a script in a language without a grammar keeps the shell colors",
    code: "sh -c 'ls'\r\nend",
    embedded: [{ language: "unknown", text: "ls", starts: [7, 8], ends: [8, 9] }],
    expected: [
      [
        ["sh", "shellscript-w"],
        [" -", "shellscript-p"],
        ["c", "shellscript-w"],
        [" '", "shellscript-p"],
        ["ls", "shellscript-w"],
        ["'", "shellscript-p"],
      ],
      [["end", "shellscript-w"]],
    ],
  },
];

/** The merged lines as [content, color] pairs, the shape EMBEDDED_SCRIPT_TOKEN_CASES pins. */
export function scenarioPairs(lines: SyntaxTokenLines): Array<Array<readonly [string, string]>> {
  return lines.map((line) => line.map((token) => [token.content, token.color ?? ""] as const));
}

/** Offsets of the merged tokens must cover each line of code exactly, in order. */
export function scenarioOffsetsCover(code: string, lines: SyntaxTokenLines): boolean {
  return lines.every((line) =>
    line.every((token, index) => {
      const next = line[index + 1];
      return code.slice(token.offset, token.offset + token.content.length) === token.content &&
        (next === undefined || next.offset === token.offset + token.content.length);
    }),
  );
}
