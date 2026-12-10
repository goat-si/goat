/**
 * Standalone single-hunk patches for the Changes panel's hunk Stage / Unstage / Revert actions.
 *
 * Pure: the caller hands over one hunk as plain lines (the renderer's own diff model is converted at the UI
 * boundary) and gets back the text the host's `git_apply_patch` feeds to `git apply`. The host recounts and
 * checks the patch before it changes anything; this module refuses input it could not frame correctly.
 */

/** What `git_apply_patch` does with a hunk patch (host: `GitApplyPatchAction`). */
export type HunkPatchAction = "stage" | "unstage" | "revert" | "reapply";

export type HunkPatchLineKind = "context" | "deletion" | "addition";

export interface HunkPatchLine {
  readonly kind: HunkPatchLineKind;
  /** The line without its trailing newline; a carriage return stays in the text. */
  readonly text: string;
}

export interface HunkPatchHunk {
  /** First old-side line number, from `-X` in the hunk header. */
  readonly oldStart: number;
  /** First new-side line number, from `+X` in the hunk header. */
  readonly newStart: number;
  /** The function context after the second `@@`, when the diff had one. */
  readonly header?: string | undefined;
  readonly lines: ReadonlyArray<HunkPatchLine>;
  readonly oldNoNewlineAtEnd?: boolean | undefined;
  readonly newNoNewlineAtEnd?: boolean | undefined;
}

export interface HunkPatchFile {
  /** Repository-relative path on the new side. */
  readonly path: string;
  /** Repository-relative path on the old side when the file was renamed. */
  readonly previousPath?: string | null | undefined;
}

export class HunkPatchError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "HunkPatchError";
  }
}

const NO_NEWLINE_MARKER = "\\ No newline at end of file";
const LINE_PREFIX: Readonly<Record<HunkPatchLineKind, string>> = { context: " ", deletion: "-", addition: "+" };

function checkPath(path: string): string {
  if (path.length === 0) throw new HunkPatchError("A hunk patch needs a file path.");
  // Quoted or escaped paths are framed differently by git; tabs and newlines would end the header line.
  if (/[\u0000-\u001f\u007f"\\]/.test(path)) throw new HunkPatchError(`Unsupported characters in path: ${JSON.stringify(path)}`);
  if (path.startsWith("/") || /^[A-Za-z]:/.test(path)) throw new HunkPatchError(`Path must be repository-relative: ${path}`);
  const segments = path.split("/");
  if (segments.includes("..") || segments.includes(".")) throw new HunkPatchError(`Path must stay inside the repository: ${path}`);
  if (segments[0] === ".git") throw new HunkPatchError(`Path must not point into .git: ${path}`);
  return path;
}

/** Builds the patch of one hunk of one file, recounting the header from the lines. */
export function buildHunkPatch(file: HunkPatchFile, hunk: HunkPatchHunk): string {
  const newPath = checkPath(file.path);
  const oldPath = file.previousPath ? checkPath(file.previousPath) : newPath;
  if (!hunk.lines.some((line) => line.kind !== "context")) throw new HunkPatchError("A hunk patch needs at least one changed line.");
  if (!Number.isInteger(hunk.oldStart) || hunk.oldStart < 0 || !Number.isInteger(hunk.newStart) || hunk.newStart < 0) {
    throw new HunkPatchError("Hunk start lines must be whole numbers.");
  }

  let oldCount = 0;
  let newCount = 0;
  let lastOld = -1;
  let lastNew = -1;
  hunk.lines.forEach((line, index) => {
    if (line.text.includes("\n")) throw new HunkPatchError("A hunk line must not contain a newline.");
    if (line.kind !== "addition") {
      oldCount += 1;
      lastOld = index;
    }
    if (line.kind !== "deletion") {
      newCount += 1;
      lastNew = index;
    }
  });

  const context = hunk.header?.replace(/[\r\n]+/g, " ").trim();
  const out = [
    `diff --git a/${oldPath} b/${newPath}`,
    `--- a/${oldPath}`,
    `+++ b/${newPath}`,
    `@@ -${hunk.oldStart},${oldCount} +${hunk.newStart},${newCount} @@${context ? ` ${context}` : ""}`,
  ];
  hunk.lines.forEach((line, index) => {
    out.push(`${LINE_PREFIX[line.kind]}${line.text}`);
    const oldEnds = hunk.oldNoNewlineAtEnd === true && index === lastOld;
    const newEnds = hunk.newNoNewlineAtEnd === true && index === lastNew;
    if (oldEnds || newEnds) out.push(NO_NEWLINE_MARKER);
  });
  return `${out.join("\n")}\n`;
}

const SCOPE_ACTIONS: Readonly<Record<string, ReadonlyArray<HunkPatchAction>>> = {
  unstaged: ["stage", "revert"],
  uncommitted: ["stage", "revert"],
  staged: ["unstage"],
};

/**
 * The hunk actions a Changes scope offers. Working-tree scopes (whose new side is the working tree) can stage
 * or revert a hunk; the staged scope can unstage one. Turn, thread, branch, commit and pull request scopes
 * compare recorded snapshots, so a hunk there has no direct index or working-tree action.
 */
export function hunkActionsForScope(scope: string): ReadonlyArray<HunkPatchAction> {
  return SCOPE_ACTIONS[scope] ?? [];
}

/** The action that undoes `action` with the same patch. */
export function undoHunkAction(action: HunkPatchAction): HunkPatchAction {
  switch (action) {
    case "stage":
      return "unstage";
    case "unstage":
      return "stage";
    case "revert":
      return "reapply";
    case "reapply":
      return "revert";
  }
}

