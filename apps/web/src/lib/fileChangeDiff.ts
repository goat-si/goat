import type { FileDiffMetadata } from "@pierre/diffs";
import { processFile } from "@pierre/diffs/utils/parsePatchFiles";
import { resolveFileDiffPath } from "@goat2/client/work-log";

// Moved to @goat2/client (Cut 3A): the pure diff helpers; v1 callers keep this path.
export {
  fileChangeTargetPaths,
  findPatchFile,
  INLINE_DIFF_MAX_LINES,
  inlineDiffLineCount,
  resolveFileDiffPath,
  resolveFileDiffPreviousPath,
} from "@goat2/client/work-log";


/** Parse each patch header so quoted and escaped Git paths still match. */
export function extractFilePatch(patch: string, file: FileDiffMetadata): string {
  const path = resolveFileDiffPath(file);
  for (const section of patch.split(/^(?=diff --git )/m)) {
    if (!section.startsWith("diff --git ")) continue;
    const firstHunk = section.search(/^@@ /m);
    const header = processFile(firstHunk === -1 ? section : section.slice(0, firstHunk), {
      isGitDiff: true,
    });
    // A hunk can end in a blank context line, a single space that trimEnd would drop.
    if (header !== undefined && resolveFileDiffPath(header) === path) {
      return section.replace(/[\r\n]+$/, "");
    }
  }
  return "";
}
