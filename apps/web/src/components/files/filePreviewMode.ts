import type { AssetResource, ProjectReadFileError, ScopedThreadRef } from "@goat2/contracts";
import { formatWorkspaceFileReadError } from "../../files/fileReadError";
import { mediaFileReference } from "@goat2/client/runtime/mediaReference";
import { isAbsolutePath, isHostPath, workspaceRelativeFilePath } from "@goat2/shared/path";
import type { useWebT } from "../../i18n/index.ts";

export function resolveFilePreviewPath(path: string | null, cwd: string): string | null {
  if (path === null) return null;
  return path === "." || workspaceRelativeFilePath(path, cwd) === "." ? null : path;
}

/** Outside folders become the tree root; workspace folders are revealed in the project tree. */
export function resolveFileExplorerTarget(cwd: string, path: string | null, isDirectory: boolean) {
  return path !== null && isDirectory && isAbsolutePath(path)
    ? { cwd: path, selectedPath: null }
    : { cwd, selectedPath: path };
}

export const isMarkdownPreviewFile = (path: string): boolean =>
  /\.(?:md|mdx|markdown|mdown|mkd)$/i.test(path);

export function filePreviewReadErrorMessage(error: ProjectReadFileError): string {
  return formatWorkspaceFileReadError(error);
}

export function shouldShowFileExplorer(input: {
  readonly relativePath: string | null;
  readonly explorerOpen: boolean;
  readonly attachmentOpen: boolean;
}): boolean {
  if (input.attachmentOpen || (input.relativePath && isHostPath(input.relativePath))) {
    return false;
  }
  return input.explorerOpen || input.relativePath === null;
}

export function setMarkdownTaskChecked(
  markdown: string,
  markerOffset: number,
  checked: boolean,
): string {
  if (
    markerOffset < 0 ||
    markdown[markerOffset] !== "[" ||
    !/[ xX]/.test(markdown[markerOffset + 1] ?? "") ||
    markdown[markerOffset + 2] !== "]"
  ) {
    return markdown;
  }

  return `${markdown.slice(0, markerOffset + 1)}${checked ? "x" : " "}${markdown.slice(markerOffset + 2)}`;
}

/**
 * The server only signs `workspace-file` assets below the workspace root, so a
 * file opened from outside it, such as an absolute link in the thread, goes
 * through the host `media-file` resource the direct media viewer uses.
 */
export function workspaceAssetResource(input: {
  readonly kind: "workspace-file" | "media-file";
  readonly threadRef: ScopedThreadRef;
  readonly draft: boolean;
  readonly workspaceRoot: string;
  readonly absolutePath: string;
}): AssetResource {
  if (input.draft) {
    return { _tag: "draft-workspace-file", cwd: input.workspaceRoot, path: input.absolutePath };
  }
  const insideWorkspace =
    mediaFileReference(input.absolutePath, input.workspaceRoot).relativePath !== undefined;
  return {
    _tag: insideWorkspace ? input.kind : "media-file",
    threadId: input.threadRef.threadId,
    path: input.absolutePath,
  };
}

export function workspacePreviewAssetResource(input: {
  readonly threadRef: ScopedThreadRef;
  readonly draft: boolean;
  readonly workspaceRoot: string;
  readonly absolutePath: string;
}): AssetResource {
  return workspaceAssetResource({
    ...input,
    kind:
      mediaFileReference(input.absolutePath, input.workspaceRoot).relativePath === undefined
        ? "media-file"
        : "workspace-file",
  });
}

/** A revision that also changes each time the person refreshes the open file. */
export function refreshedRevision(revision: string | null, refreshRequestId: number) {
  return refreshRequestId === 0 ? revision : `${revision ?? ""}:files:${refreshRequestId}`;
}

export function workspaceMediaPreviewUrl(
  url: string,
  workspaceMutationId: string | null,
  refreshId: string | number,
): string {
  // Never append query strings to `blob:` or `data:` URLs (invalidates object URLs and corrupts data URIs).
  if (/^(?:blob|data):/i.test(url)) {
    return url;
  }
  const revision =
    workspaceMutationId === null
      ? ""
      : `workspace-revision=${encodeURIComponent(workspaceMutationId)}&`;
  return `${url}${url.includes("?") ? "&" : "?"}${revision}file-refresh=${encodeURIComponent(refreshId)}`;
}

export function renderedToggleLabel(
  t: ReturnType<typeof useWebT>,
  mode: "markdown" | "mermaid" | "html" | "table",
  rendered: boolean,
): string {
  if (mode === "mermaid") return t(rendered ? "files.preview.mermaidSource" : "files.preview.mermaidRendered");
  if (mode === "markdown") return t(rendered ? "files.preview.markdownSource" : "files.preview.markdownRendered");
  if (mode === "table") return t(rendered ? "files.preview.tableSource" : "files.preview.table");
  return t(rendered ? "files.preview.htmlSource" : "files.preview.htmlRendered");
}
