/** Recover a reviewed right-side range only when a complete, internally consistent hunk contains it. */
export function suggestionOriginal(input: { diffHunk?: string | undefined; originalStartLine?: number | undefined; originalLine?: number | undefined }, rightSide: boolean): string | undefined {
  const { diffHunk, originalStartLine: start, originalLine: end } = input;
  if (!rightSide || !diffHunk || !Number.isSafeInteger(start) || !Number.isSafeInteger(end) || !start || !end || start > end || end - start > 10000) return undefined;
  const lines = diffHunk.split("\n");
  const header = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(lines.shift() ?? "");
  if (!header) return undefined;
  const oldCount = Number(header[2] ?? 1), newCount = Number(header[4] ?? 1);
  let oldSeen = 0, newSeen = 0, newLine = Number(header[3]);
  let hasPreviousLine = false;
  const found: string[] = [];
  for (const [index, line] of lines.entries()) {
    if (line === "\\ No newline at end of file") {
      if (!hasPreviousLine) return undefined;
      hasPreviousLine = false;
      continue;
    }
    if (line === "" && index === lines.length - 1 && oldSeen === oldCount && newSeen === newCount) continue;
    const marker = line[0];
    if (marker !== " " && marker !== "+" && marker !== "-") return undefined;
    hasPreviousLine = true;
    if (marker !== "+") oldSeen++;
    if (marker !== "-") {
      if (newLine >= start && newLine <= end) found.push(line.slice(1));
      newLine++; newSeen++;
    }
  }
  return oldSeen === oldCount && newSeen === newCount && found.length === end - start + 1 ? found.join("\n") : undefined;
}
