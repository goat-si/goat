const OPENER = ":mark[";

/**
 * One line of an answer without its mark syntax (`:mark[text]{rank=1}` becomes `text`), for previews and excerpts that never
 * parse Markdown and may be cut anywhere. One forward scan. Code keeps its text. Rendered Markdown uses the real parser
 * (packages/shared/src/codexMarkdownDirectives.ts).
 */
export function stripInlineMarks(text: string): string {
  if (!text.includes(OPENER)) return text;
  const kept: string[] = [];
  // Brackets open inside each open label.
  const labels: number[] = [];
  let ticks = 0;
  for (let at = 0; at < text.length; ) {
    const start = at;
    const character = text.charAt(at);
    at += 1;
    if (character === "\\") at += 1;
    else if (character === "`") {
      while (text[at] === "`") at += 1;
      const run = at - start;
      ticks = ticks === 0 ? run : ticks === run ? 0 : ticks;
    } else if (ticks === 0) {
      if (text.startsWith(OPENER, start)) {
        labels.push(0);
        at = start + OPENER.length;
        continue;
      }
      const open = labels.at(-1);
      if (open !== undefined && character === "[") labels[labels.length - 1] = open + 1;
      if (open !== undefined && character === "]") {
        if (open === 0) {
          labels.pop();
          if (text[at] === "{") {
            const end = text.indexOf("}", at);
            at = end < 0 ? text.length : end + 1;
          }
          continue;
        }
        labels[labels.length - 1] = open - 1;
      }
    }
    kept.push(text.slice(start, at));
  }
  return kept.join("");
}
