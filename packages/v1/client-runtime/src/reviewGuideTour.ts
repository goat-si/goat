import type { PullRequestReviewGuideStop } from "@goat/contracts";
import { stopFilePaths, type DiffRow } from "@goat2/client/review-guide-tour";

// Moved to @goat2/client (Cut 3D): v1 callers keep this path. The two helpers below have no GOAT 2
// caller (one only v1's tests), so they stay here and @goat2/client gains no unwired export.
export * from "@goat2/client/review-guide-tour";

export function stopSubline(stop: PullRequestReviewGuideStop): string {
  const count = stopFilePaths(stop).length;
  if (count === 0) return "Context, no code";
  return count === 1 ? "1 file" : `${count} files`;
}

/**
 * The renderer fills the code around a hunk from both files and needs them to agree
 * outside it, which the real old file does not wherever another hunk changed lines.
 */
export function excerptExpansionOldContents(
  newContents: string,
  rows: ReadonlyArray<DiffRow>,
): string | null {
  const head = rows[0];
  if (head === undefined || rows.some((row) => row.hunk !== head.hunk)) return null;
  const newLines = newContents.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  const before = head.newAt - 1;
  const newCount = rows.filter((row) => row.newLine !== null).length;
  const oldBefore = head.oldAt - 1;
  const prefix = newLines.slice(0, before);
  const oldPrefix =
    oldBefore >= prefix.length
      ? [...Array.from({ length: oldBefore - prefix.length }, () => "\n"), ...prefix]
      : prefix.slice(prefix.length - oldBefore);
  const oldRows = rows.filter((row) => row.oldLine !== null).map((row) => row.text);
  const suffix = newLines.slice(before + newCount);
  // Synthetic context still needs its own line after an old EOF row.
  if (suffix.length > 0 && oldRows.at(-1)?.endsWith("\n") === false) oldRows.push("\n");
  return [...oldPrefix, ...oldRows, ...suffix].join("");
}
