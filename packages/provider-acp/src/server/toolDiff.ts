import { workspaceRelativeFilePath } from "@goat/shared/path";
import { FILE_HEADERS_ONLY, formatPatch, structuredPatch } from "diff";
import { unknownRecord } from "./clientPolicy.ts";
import type { AcpToolCallState } from "./runtimeModel.ts";

export function structuredFileChanges(toolCall: AcpToolCallState) {
  const content = toolCall.data.content;
  if (!Array.isArray(content)) return [];
  return content.flatMap((entry) => {
    const diff = unknownRecord(entry);
    if (diff?.type !== "diff" || !Array.isArray(diff.changes)) return [];
    return diff.changes.flatMap((candidate) => {
      const change = unknownRecord(candidate);
      const operation = typeof change?.operation === "string" ? change.operation.trim() : "";
      const path = typeof change?.path === "string" ? change.path.trim() : "";
      if (operation.length === 0 || path.length === 0) return [];
      const oldPath = typeof change?.oldPath === "string" ? change.oldPath.trim() : "";
      const fileType = typeof change?.fileType === "string" ? change.fileType.trim() : "";
      const mimeType = typeof change?.mimeType === "string" ? change.mimeType.trim() : "";
      return [
        {
          operation,
          path,
          ...(oldPath.length === 0 ? {} : { oldPath }),
          ...(fileType.length === 0 ? {} : { fileType }),
          ...(mimeType.length === 0 ? {} : { mimeType }),
        },
      ];
    });
  });
}

// Bound diff search to protect the event loop; empty-sided diffs need no search.
const ACP_V1_DIFF_MAX_EDITS = 1_000;
const HUNK_HEADER = /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/m;

function quoteGitPath(path: string): string {
  let quoted = "";
  let needsQuotes = false;
  for (const character of path) {
    const code = character.charCodeAt(0);
    const escaped =
      character === '"' || character === "\\"
        ? `\\${character}`
        : character === "\t"
          ? "\\t"
          : character === "\n"
            ? "\\n"
            : character === "\r"
              ? "\\r"
              : code < 0x20 || code === 0x7f
                ? `\\${code.toString(8).padStart(3, "0")}`
                : character;
    needsQuotes ||= escaped !== character;
    quoted += escaped;
  }
  return needsQuotes ? `"${quoted}"` : path;
}

function gitHeaderPath(prefix: "a/" | "b/", path: string): string {
  return quoteGitPath(`${prefix}${path}`);
}

function resolvePatchPath(path: string, workspaceRoot: string | null | undefined): string {
  const relative = workspaceRelativeFilePath(path, workspaceRoot);
  return relative !== null && relative !== "." ? relative : path;
}

function hunksOf(diff: string): string | undefined {
  const start = diff.search(HUNK_HEADER);
  return start === -1 ? undefined : diff.slice(start).replace(/\n+$/, "");
}

function buildGitFileSection(input: {
  readonly path: string;
  readonly oldPath?: string | undefined;
  readonly operation?: string | undefined;
  readonly hunks: string;
  readonly workspaceRoot?: string | null | undefined;
}): string {
  const next = resolvePatchPath(input.path, input.workspaceRoot);
  const previous = resolvePatchPath(input.oldPath ?? input.path, input.workspaceRoot);
  const lines = [`diff --git ${gitHeaderPath("a/", previous)} ${gitHeaderPath("b/", next)}`];
  if (input.operation === "add") {
    lines.push("new file mode 100644", "--- /dev/null", `+++ ${gitHeaderPath("b/", next)}`);
  } else if (input.operation === "delete") {
    lines.push("deleted file mode 100644", `--- ${gitHeaderPath("a/", previous)}`, "+++ /dev/null");
  } else {
    if (previous !== next) {
      lines.push(
        `similarity index ${input.hunks.length === 0 ? 100 : 50}%`,
        `rename from ${quoteGitPath(previous)}`,
        `rename to ${quoteGitPath(next)}`,
      );
    }
    if (input.hunks.length > 0) {
      lines.push(`--- ${gitHeaderPath("a/", previous)}`, `+++ ${gitHeaderPath("b/", next)}`);
    }
  }
  if (input.hunks.length > 0) lines.push(input.hunks);
  return lines.join("\n");
}

export function acpToolCallSnippetEdit(content: unknown) {
  if (!Array.isArray(content)) return undefined;
  const diffs = content.flatMap((entry) => {
    const diff = unknownRecord(entry);
    return diff?.type === "diff" ? [diff] : [];
  });
  const diff = diffs.length === 1 ? diffs[0] : undefined;
  if (diff === undefined || unknownRecord(diff.patch)?.format !== "snippet") return undefined;
  return typeof diff.oldText === "string" && typeof diff.newText === "string"
    ? { oldStr: diff.oldText, newStr: diff.newText }
    : undefined;
}

export function acpToolCallDiffUnpreviewable(content: unknown): boolean {
  return (
    Array.isArray(content) &&
    content.some((entry) => {
      const format = unknownRecord(unknownRecord(entry)?.patch)?.format;
      return format === "omitted" || format === "snippet";
    })
  );
}

export function acpToolCallDiffPatch(content: unknown): string | undefined {
  if (!Array.isArray(content) || acpToolCallDiffUnpreviewable(content)) return undefined;
  const diffs = content.flatMap((entry) => {
    const diff = unknownRecord(entry);
    return diff?.type === "diff" ? [diff] : [];
  });
  const patches = diffs.flatMap((diff): ReadonlyArray<{ text: string; path?: string }> => {
    const patch = unknownRecord(diff.patch);
    if (typeof patch?.text === "string") {
      const change =
        Array.isArray(diff.changes) && diff.changes.length === 1
          ? unknownRecord(diff.changes[0])
          : undefined;
      if (
        patch.format === "git_patch" &&
        patch.text.trimStart().startsWith("@@ ") &&
        typeof change?.path === "string"
      ) {
        const oldPath = typeof change.oldPath === "string" ? change.oldPath : change.path;
        const before = change.operation === "add" ? "/dev/null" : JSON.stringify(`a/${oldPath}`);
        const after =
          change.operation === "delete" ? "/dev/null" : JSON.stringify(`b/${change.path}`);
        return [
          {
            text: `diff --git ${JSON.stringify(`a/${oldPath}`)} ${JSON.stringify(`b/${change.path}`)}\n--- ${before}\n+++ ${after}\n${patch.text.trimStart()}`,
          },
        ];
      }
      return [{ text: patch.text }];
    }
    if (typeof diff.path !== "string" || typeof diff.newText !== "string") return [];
    const oldText = typeof diff.oldText === "string" ? diff.oldText : undefined;
    const structured = structuredPatch(
      oldText === undefined ? "/dev/null" : diff.path,
      diff.path,
      oldText ?? "",
      diff.newText,
      undefined,
      undefined,
      {
        context: 3,
        maxEditLength: oldText && diff.newText ? ACP_V1_DIFF_MAX_EDITS : Number.POSITIVE_INFINITY,
      },
    );
    return structured === undefined || structured.hunks.length === 0
      ? []
      : [{ text: formatPatch(structured, FILE_HEADERS_ONLY), path: diff.path }];
  });
  const hasGitHeader = patches.some(({ text }) => /^diff --git /m.test(text));
  return patches.length === 0
    ? undefined
    : patches
        .map(({ text, path }) =>
          hasGitHeader && path !== undefined
            ? `diff --git ${JSON.stringify(`a/${path}`)} ${JSON.stringify(`b/${path}`)}\n${text}`
            : text,
        )
        .join("\n");
}

/**
 * Formats ACP tool-call diffs as a git-style patch with `diff --git` headers so clients can
 * parse and render inline diffs mid-turn with the same parser checkpoint diffs use.
 */
export function acpFileChangeGitPatch(
  content: unknown,
  workspaceRoot?: string | null,
): string | undefined {
  if (!Array.isArray(content) || acpToolCallDiffUnpreviewable(content)) return undefined;
  const diffs = content.flatMap((entry) => {
    const diff = unknownRecord(entry);
    return diff?.type === "diff" ? [diff] : [];
  });
  const sections: Array<string> = [];
  for (const diff of diffs) {
    const patch = unknownRecord(diff.patch);
    if (typeof patch?.text === "string") {
      const trimmed = patch.text.trimStart();
      if (/^diff --git /m.test(trimmed)) {
        sections.push(trimmed.replace(/\n+$/, ""));
        continue;
      }
      const change =
        Array.isArray(diff.changes) && diff.changes.length === 1
          ? unknownRecord(diff.changes[0])
          : undefined;
      const hunks = hunksOf(trimmed);
      if (hunks === undefined) continue;
      if (patch.format === "git_patch" && typeof change?.path === "string") {
        sections.push(
          buildGitFileSection({
            path: change.path,
            oldPath: typeof change.oldPath === "string" ? change.oldPath : change.path,
            operation: typeof change.operation === "string" ? change.operation : undefined,
            hunks,
            workspaceRoot,
          }),
        );
        continue;
      }
      const filePath =
        typeof diff.path === "string" && diff.path.trim().length > 0
          ? diff.path
          : typeof change?.path === "string" && change.path.trim().length > 0
            ? change.path
            : undefined;
      if (filePath === undefined) continue;
      const header = trimmed.slice(0, trimmed.search(HUNK_HEADER));
      const operation =
        typeof change?.operation === "string"
          ? change.operation
          : /^--- \/dev\/null$/m.test(header)
            ? "add"
            : /^\+\+\+ \/dev\/null$/m.test(header)
              ? "delete"
              : undefined;
      sections.push(
        buildGitFileSection({
          path: filePath,
          oldPath: typeof change?.oldPath === "string" ? change.oldPath : filePath,
          operation,
          hunks,
          workspaceRoot,
        }),
      );
      continue;
    }
    if (typeof diff.path !== "string" || typeof diff.newText !== "string") continue;
    const oldText = typeof diff.oldText === "string" ? diff.oldText : undefined;
    const structured = structuredPatch(
      oldText === undefined ? "/dev/null" : diff.path,
      diff.path,
      oldText ?? "",
      diff.newText,
      undefined,
      undefined,
      {
        context: 3,
        maxEditLength: oldText && diff.newText ? ACP_V1_DIFF_MAX_EDITS : Number.POSITIVE_INFINITY,
      },
    );
    if (structured === undefined) continue;
    if (structured.hunks.length === 0) {
      if (oldText === undefined) {
        sections.push(
          buildGitFileSection({
            path: diff.path,
            operation: "add",
            hunks: "",
            workspaceRoot,
          }),
        );
      }
      continue;
    }
    const hunks = hunksOf(formatPatch(structured, FILE_HEADERS_ONLY));
    if (hunks === undefined) continue;
    sections.push(
      buildGitFileSection({
        path: diff.path,
        operation: oldText === undefined ? "add" : "modify",
        hunks,
        workspaceRoot,
      }),
    );
  }
  return sections.length === 0 ? undefined : `${sections.join("\n")}\n`;
}
