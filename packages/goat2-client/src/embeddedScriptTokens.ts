// Syntax tokens of a command with scripts embedded in it (bash -c '...', python - <<EOF ...), shared by the web
// timeline (HighlightedTokens) and the phone (lib/highlights.ts). Only the pure token merge lives here: finding the
// scripts parses the shell (unbash, packages/v1/client-runtime work-log/embeddedScripts.ts), which the web loads lazily
// with the shell command block so the parser stays out of its entry chunk.

/** starts[i]..ends[i] spans the original spelling of text[i], including escapes. */
export interface EmbeddedScript {
  readonly language: string;
  readonly text: string;
  readonly starts: ReadonlyArray<number>;
  readonly ends: ReadonlyArray<number>;
}

export interface SyntaxToken {
  readonly content: string;
  readonly offset: number;
  readonly color?: string;
  readonly fontStyle?: number;
}

export type SyntaxTokenLines = ReadonlyArray<ReadonlyArray<SyntaxToken>>;

/**
 * Restyles the characters of each embedded script with its own language's tokens, over the command's tokens. A script
 * whose language the tokenizer refuses keeps the command's styling. Adjacent characters with the same style merge
 * into one token; lines split at \n and \r\n as the command's own tokens do.
 */
export function withEmbeddedScripts(
  code: string,
  lines: SyntaxTokenLines,
  embedded: ReadonlyArray<EmbeddedScript>,
  tokenize: (text: string, language: string) => SyntaxTokenLines,
): SyntaxTokenLines {
  if (embedded.length === 0) return lines;
  const styles = Array.from<SyntaxToken | undefined>({ length: code.length });
  for (const token of lines.flat()) {
    styles.fill(token, token.offset, token.offset + token.content.length);
  }
  for (const script of embedded) {
    let scriptLines: SyntaxTokenLines;
    try {
      scriptLines = tokenize(script.text, script.language);
    } catch {
      continue;
    }
    for (const token of scriptLines.flat()) {
      if (token.content === "") continue;
      const last = token.offset + token.content.length - 1;
      styles.fill(token, script.starts[token.offset], script.ends[last]);
    }
  }
  return restyledLines(code, styles);
}

function restyledLines(code: string, styles: ReadonlyArray<SyntaxToken | undefined>): SyntaxToken[][] {
  const lines: SyntaxToken[][] = [];
  let start = 0;
  for (const lineBreak of [...code.matchAll(/\r?\n/gu), undefined]) {
    const end = lineBreak?.index ?? code.length;
    const tokens: SyntaxToken[] = [];
    for (let index = start; index < end; ) {
      const style = styles[index];
      let next = index + 1;
      while (next < end && styles[next]?.color === style?.color && styles[next]?.fontStyle === style?.fontStyle) {
        next += 1;
      }
      tokens.push({
        content: code.slice(index, next),
        offset: index,
        ...(style?.color ? { color: style.color } : {}),
        ...(style?.fontStyle ? { fontStyle: style.fontStyle } : {}),
      });
      index = next;
    }
    lines.push(tokens);
    if (lineBreak) start = lineBreak.index + lineBreak[0].length;
  }
  return lines;
}
