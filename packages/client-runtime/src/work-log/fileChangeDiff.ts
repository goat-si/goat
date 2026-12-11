import type { OrchestrationV2TurnItem } from "@goat2/contracts";
import type { FileDiffMetadata } from "@pierre/diffs";
import { processFile } from "@pierre/diffs/utils/parsePatchFiles";
import {
  resolveFileDiffPath,
  type WorkLogDiffFile,
  type WorkLogFileChangeItem,
} from "@goat2/client/work-log";

// Moved to @goat2/client (Cut 3A): the pure diff helpers; v1 callers keep this path.
export {
  fileChangeTargetPaths,
  findPatchFile,
  INLINE_DIFF_MAX_LINES,
  inlineDiffLineCount,
  resolveFileDiffPath,
  resolveFileDiffPreviousPath,
} from "@goat2/client/work-log";

type FileChangeItem = Extract<OrchestrationV2TurnItem, { type: "file_change" }>;

// Fail typecheck when the parser's file metadata or v1's file_change item stop fitting the client's inputs.
type Assert<T extends true> = T;
export type FileDiffMetadataFitsClient = Assert<
  FileDiffMetadata extends WorkLogDiffFile ? true : false
>;
export type FileChangeItemFitsClient = Assert<
  FileChangeItem extends WorkLogFileChangeItem ? true : false
>;

/**
 * The one-file section of a multi-file git patch, for copying. Each section's header goes
 * through the parser, so a name git quoted and escaped (non-ASCII, tabs, quotes) still matches.
 */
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
