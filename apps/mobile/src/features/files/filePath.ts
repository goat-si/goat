import type { FilesystemEntryMetadata } from "@goat2/contracts";
import { expandHomeWithCwd, isHomeRelativePath } from "@goat2/client";
import { filePreviewDelimiter } from "@goat2/client/delimited-preview";
import { isWorkspaceAudioPreviewPath, isWorkspaceVideoPreviewPath } from "@goat2/client/file-preview";
import { isAbsolutePath, isWindowsAbsolutePath } from "@goat2/client/path";

// One rule for absolute paths on every surface (@goat2/client shared/path.ts); callers import it from here.
export { isAbsolutePath };

export interface FileBreadcrumb {
  readonly label: string;
  readonly path: string;
  readonly kind: "project" | "directory" | "file";
}

export function fileRoutePathSegments(path: string): string[] {
  const segments = path.split("/").filter((segment) => segment.length > 0);
  return path.startsWith("/") ? ["", ...segments] : segments;
}

function isWindowsPathStyle(value: string): boolean {
  return isWindowsAbsolutePath(value) || /^[A-Za-z]:\\/.test(value);
}

function joinPath(base: string, next: string, separator: "/" | "\\"): string {
  const cleanBase = base.replace(/[\\/]+$/, "");
  if (separator === "\\") {
    return `${cleanBase}\\${next.replaceAll("/", "\\")}`;
  }
  return `${cleanBase}/${next.replace(/^\/+/, "")}`;
}

export function basename(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? path;
}

export function resolveWorkspaceFilePath(cwd: string, relativePath: string): string {
  if (isAbsolutePath(relativePath)) {
    return relativePath;
  }
  if (isHomeRelativePath(relativePath)) {
    return expandHomeWithCwd(relativePath, cwd);
  }

  const separator: "/" | "\\" = isWindowsPathStyle(cwd) ? "\\" : "/";
  return joinPath(cwd, relativePath, separator);
}

function normalizeRelativePath(value: string): string | null {
  const segments: string[] = [];
  for (const segment of value.replaceAll("\\", "/").split("/")) {
    if (segment.length === 0 || segment === ".") {
      continue;
    }
    if (segment === "..") {
      if (segments.length === 0) {
        return null;
      }
      segments.pop();
      continue;
    }
    segments.push(segment);
  }
  return segments.length > 0 ? segments.join("/") : null;
}

export function resolveFileLinkPath(
  workspaceRoot: string | null | undefined,
  targetPath: string,
): string | null {
  if (isHomeRelativePath(targetPath)) {
    if (targetPath.split(/[\\/]/).includes("..")) {
      return null;
    }
    return expandHomeWithCwd(targetPath, workspaceRoot);
  }
  return isAbsolutePath(targetPath) ? targetPath : normalizeRelativePath(targetPath);
}

export function resolveMarkdownFileLinkPath(
  workspaceRoot: string,
  markdownDirectory: string,
  targetPath: string,
): string | null {
  if (isHomeRelativePath(targetPath)) {
    return resolveFileLinkPath(workspaceRoot, targetPath);
  }
  return resolveWorkspaceFilePath(markdownDirectory, targetPath);
}

export function resolveWorkspaceRelativeFilePath(
  workspaceRoot: string | null | undefined,
  targetPath: string,
): string | null {
  const resolved = resolveFileLinkPath(workspaceRoot, targetPath);
  if (resolved === null || isHomeRelativePath(resolved)) return null;
  targetPath = resolved;
  if (!isAbsolutePath(targetPath)) return targetPath;
  if (!workspaceRoot) {
    return null;
  }

  const normalizedTarget = targetPath.replaceAll("\\", "/");
  const normalizedRoot = workspaceRoot.replaceAll("\\", "/").replace(/\/+$/, "");
  const caseInsensitive = isWindowsAbsolutePath(targetPath) || isWindowsAbsolutePath(workspaceRoot);
  const comparableTarget = caseInsensitive ? normalizedTarget.toLowerCase() : normalizedTarget;
  const comparableRoot = caseInsensitive ? normalizedRoot.toLowerCase() : normalizedRoot;
  if (!comparableTarget.startsWith(`${comparableRoot}/`)) {
    return null;
  }

  const relativePath = normalizedTarget.slice(normalizedRoot.length + 1);
  if (relativePath.split("/").includes("..")) {
    return null;
  }
  return normalizeRelativePath(relativePath);
}

export function isVideoPreviewFile(path: string): boolean {
  return isWorkspaceVideoPreviewPath(path);
}

export function isAudioPreviewFile(path: string): boolean {
  return isWorkspaceAudioPreviewPath(path);
}

export function isSvgImagePreviewFile(path: string): boolean {
  return /\.svg$/i.test(path);
}

export function isMarkdownPreviewFile(path: string): boolean {
  return /\.(?:md|mdx|markdown|mdown|mkd)$/i.test(path);
}

export function fileBreadcrumbs(projectName: string, relativePath: string): FileBreadcrumb[] {
  const absolute = isAbsolutePath(relativePath);
  const windows = absolute && /^[A-Za-z]:[\\/]/.test(relativePath);
  const separator = windows && relativePath[2] === "\\" ? "\\" : "/";
  const parts = relativePath.split(windows ? /[\\/]/ : /\//).filter(Boolean);
  return [
    { label: projectName, path: "", kind: "project" },
    ...parts.map((part, index) => ({
      label: part,
      path: windows && index === 0
        ? part + separator
        : (absolute && !windows ? "/" : "") + parts.slice(0, index + 1).join(separator),
      kind: index === parts.length - 1 ? ("file" as const) : ("directory" as const),
    })),
  ];
}

export function needsWorkspaceFileContents(input: {
  readonly relativePath: string | null;
  readonly metadataKind: FilesystemEntryMetadata["kind"] | undefined;
  readonly activeMode: "preview" | "source";
}): boolean {
  const path = input.relativePath;
  return (
    input.metadataKind !== "directory" &&
    path !== null &&
    !isVideoPreviewFile(path) &&
    !isAudioPreviewFile(path) &&
    (input.activeMode === "source" ||
      isMarkdownPreviewFile(path) ||
      filePreviewDelimiter({ name: path }) !== null)
  );
}

export function fileHeaderSubtitle(projectName: string, relativePath: string): string {
  const parentDir = relativePath.slice(
    0,
    Math.max(relativePath.lastIndexOf("/"), relativePath.lastIndexOf("\\"), 0),
  );
  return isAbsolutePath(relativePath)
    ? parentDir
    : [projectName, parentDir].filter(Boolean).join(" · ");
}
