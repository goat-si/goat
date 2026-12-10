// GOAT 2 (diff hunk actions): turns one hunk of the Changes panel's rendered diff model into the pure hunk patch
// @goat2/client builds for `git_apply_patch`, and decides which hunk actions a file in a scope offers.
import type { FileDiffMetadata } from "@pierre/diffs";
import {
  buildHunkPatch,
  hunkActionsForScope,
  type HunkPatchAction,
  type HunkPatchHunk,
  type HunkPatchLine,
} from "@goat2/client/hunk-patch";
import { resolveFileDiffPath, resolveFileDiffPreviousPath } from "../../../lib/diffRendering";

/** The line as the patch must carry it: one trailing newline dropped, a carriage return kept. */
function lineText(raw: string | undefined): string {
  if (raw === undefined) return "";
  return raw.endsWith("\n") ? raw.slice(0, -1) : raw;
}

/** One hunk of a rendered file diff as plain patch lines, or null when the index is out of range. */
export function hunkFromFileDiff(fileDiff: FileDiffMetadata, index: number): HunkPatchHunk | null {
  const hunk = fileDiff.hunks[index];
  if (!hunk) return null;
  const lines: HunkPatchLine[] = [];
  for (const part of hunk.hunkContent) {
    if (part.type === "context") {
      for (let i = 0; i < part.lines; i += 1) {
        lines.push({ kind: "context", text: lineText(fileDiff.additionLines[part.additionLineIndex + i]) });
      }
      continue;
    }
    for (let i = 0; i < part.deletions; i += 1) {
      lines.push({ kind: "deletion", text: lineText(fileDiff.deletionLines[part.deletionLineIndex + i]) });
    }
    for (let i = 0; i < part.additions; i += 1) {
      lines.push({ kind: "addition", text: lineText(fileDiff.additionLines[part.additionLineIndex + i]) });
    }
  }
  return {
    oldStart: hunk.deletionStart,
    newStart: hunk.additionStart,
    header: hunk.hunkContext,
    lines,
    oldNoNewlineAtEnd: hunk.noEOFCRDeletions,
    newNoNewlineAtEnd: hunk.noEOFCRAdditions,
  };
}

/** The standalone patch of one hunk of `fileDiff` (repository-relative paths). */
export function hunkPatchFromFileDiff(fileDiff: FileDiffMetadata, index: number): string | null {
  const hunk = hunkFromFileDiff(fileDiff, index);
  if (!hunk) return null;
  const path = resolveFileDiffPath(fileDiff);
  const previousPath = resolveFileDiffPreviousPath(fileDiff);
  return buildHunkPatch({ path, previousPath: previousPath !== path ? previousPath : null }, hunk);
}

/**
 * The hunk actions a file offers in a scope. Only edited files qualify: a new, deleted, renamed or binary file has
 * no single hunk git can stage or revert on its own, and a file whose diff is still loading has no hunks yet.
 */
export function fileHunkActions(fileDiff: FileDiffMetadata, scope: string | null): ReadonlyArray<HunkPatchAction> {
  if (!scope || fileDiff.type !== "change" || fileDiff.hunks.length === 0) return [];
  return hunkActionsForScope(scope);
}
