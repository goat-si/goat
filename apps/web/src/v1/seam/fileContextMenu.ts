import { webT } from "../../i18n/index.ts";
// Seam (lane F, wp7 / neon desktop open): replaces v1 apps/web/src/fileContextMenu.ts @916b5cc.
// Wires file context menu capabilities (Open, Reveal in Finder/Explorer/Files, Open with <editors>,
// Copy relative/full path) through GOAT 2's desktop bridge (window.goat2Desktop).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { EDITORS, type ContextMenuItem, type EditorId, type EnvironmentId } from "@goat2/contracts";
import { resolvePathLinkTarget } from "@goat2/client/file-links";

import { resolveDiffPathForWorkspace } from "../diffFileActions";
import { copyFilePath, resolveFilePathCopyTargets } from "../filePathCopy";
import { toastManager } from "../components/ui/toast";
import { readLocalApi } from "./localApi";
import { shellEnvironment, useDesktopAvailableEditors } from "./state/shell";
import { useAtomCommand } from "../state/use-atom-command";
import { useRemoteThreadMachine } from "./goat2/remote/RemoteSurfaceNotice";
import { useTimelineThreadId } from "./goat2/timeline/threadContext";

export type FileContextMenuAction =
  | "copy-relative"
  | "copy-full"
  | "reveal-in-folder"
  | "open"
  /** Submenu parent; never the activated id. */
  | "open-with"
  | `editor:${EditorId}`;

export interface FileContextMenuTarget {
  readonly environmentId: EnvironmentId | null;
  /** Repo- or workspace-relative file path, as shown in diffs. */
  readonly filePath: string;
  readonly workspaceRoot: string | undefined;
  readonly repositoryRoot?: string | undefined;
}

export function resolveFileContextMenuAbsolutePath(target: FileContextMenuTarget): string | null {
  const workspaceFilePath = resolveDiffPathForWorkspace({
    filePath: target.filePath,
    workspaceRoot: target.workspaceRoot,
    repositoryRoot: target.repositoryRoot,
  });
  if (workspaceFilePath === null) return null;
  if (target.workspaceRoot === undefined) {
    return workspaceFilePath.startsWith("/") || /^[a-zA-Z]:/.test(workspaceFilePath)
      ? workspaceFilePath
      : null;
  }
  return resolvePathLinkTarget(workspaceFilePath, target.workspaceRoot);
}

const EDITOR_LABEL_BY_ID = new Map(EDITORS.map((editor) => [editor.id, editor.label]));

export interface FileContextMenuCapabilities {
  readonly revealLabel: string | undefined;
  readonly canOpenDefault: boolean;
  readonly editorIds: ReadonlyArray<EditorId>;
}

/**
 * Menu items for a resolved file, offering only what the desktop environment advertises:
 * default-app open, reveal (with platform wording), and an "Open with" submenu of detected editors.
 * Copying does not require shell capabilities.
 */
export function buildFileContextMenuItems(input: {
  readonly hasAbsolutePath: boolean;
  readonly hasRelativePath: boolean;
  readonly hasFullPath: boolean;
  readonly capabilities: FileContextMenuCapabilities;
}): readonly ContextMenuItem<FileContextMenuAction>[] {
  const items: ContextMenuItem<FileContextMenuAction>[] = [];
  if (input.hasAbsolutePath && input.capabilities.canOpenDefault) {
    items.push({ id: "open", label: webT("inbox.open"), icon: "pencil" });
  }
  if (input.hasAbsolutePath && input.capabilities.revealLabel !== undefined) {
    items.push({
      id: "reveal-in-folder",
      label: input.capabilities.revealLabel,
      icon: "folder-tree",
    });
  }
  const editorIds = input.capabilities.editorIds.filter((id) => id !== "file-manager");
  if (input.hasAbsolutePath && editorIds.length > 0) {
    items.push({
      id: "open-with",
      label: webT("chat.openWith"),
      children: editorIds.map((editorId) => ({
        id: `editor:${editorId}` as FileContextMenuAction,
        label: EDITOR_LABEL_BY_ID.get(editorId) ?? editorId,
      })),
    });
  }
  if (input.hasRelativePath) items.push({ id: "copy-relative", label: webT("chat.copyRelativePath") });
  if (input.hasFullPath) items.push({ id: "copy-full", label: webT("chat.copyFullPath") });
  return items;
}

export function useFileContextMenu(environmentId: EnvironmentId | null) {
  const openInEditor = useAtomCommand(shellEnvironment.openInEditor, { reportFailure: false });
  const { editors: availableEditors, revealKind } = useDesktopAvailableEditors();
  const threadId = useTimelineThreadId();
  const isRemoteThread = useRemoteThreadMachine(threadId) !== null;

  const capabilities: FileContextMenuCapabilities = {
    revealLabel:
      !isRemoteThread &&
      environmentId !== null &&
      revealKind !== null &&
      availableEditors.includes("file-manager")
        ? webT(revealKind === "finder" ? "chat.revealFinder" : revealKind === "file-explorer" ? "chat.revealExplorer" : "chat.revealFiles")
        : undefined,
    canOpenDefault: !isRemoteThread && environmentId !== null && availableEditors.includes("file-manager"),
    editorIds: !isRemoteThread && environmentId !== null ? availableEditors : [],
  };

  const activate = async (
    action: FileContextMenuAction,
    target: FileContextMenuTarget,
  ): Promise<void> => {
    const copyPaths = resolveFilePathCopyTargets(target);
    if (action === "copy-relative" || action === "copy-full") {
      const path = action === "copy-relative" ? copyPaths.relativePath : copyPaths.fullPath;
      if (path !== null) {
        await copyFilePath(path, action === "copy-relative" ? "Relative path" : "Full path");
      }
      return;
    }
    const absolutePath = resolveFileContextMenuAbsolutePath(target);
    if (absolutePath === null || environmentId === null) return;

    const reveal = action === "reveal-in-folder";
    if (action === "open" && !capabilities.canOpenDefault) return;
    if (reveal && capabilities.revealLabel === undefined) return;
    const editor =
      action === "open" || reveal
        ? ("file-manager" as const)
        : (action.slice("editor:".length) as EditorId);
    if (action !== "open" && !reveal && !capabilities.editorIds.includes(editor)) return;

    const result = await openInEditor({
      environmentId,
      input: { cwd: absolutePath, editor, ...(reveal ? { reveal: true } : {}) },
    });
    if (result._tag !== "Failure") return;
    toastManager.add({
      type: "error",
      title:
        action === "open"
          ? webT("toast.openFileFailed")
          : reveal
            ? webT("toast.revealFileFailed")
            : webT("toast.openInFailed", { editor: EDITOR_LABEL_BY_ID.get(editor) ?? editor }),
      description: absolutePath,
    });
  };

  const buildItems = (target: FileContextMenuTarget) => {
    const copyPaths = resolveFilePathCopyTargets(target);
    return buildFileContextMenuItems({
      hasAbsolutePath: resolveFileContextMenuAbsolutePath(target) !== null,
      hasRelativePath: copyPaths.relativePath !== null,
      hasFullPath: copyPaths.fullPath !== null,
      capabilities,
    });
  };

  const show = async (
    target: FileContextMenuTarget,
    position?: { x: number; y: number },
  ): Promise<void> => {
    const api = readLocalApi();
    const items = buildItems(target);
    if (items.length === 0 || api === undefined) return;
    const clicked = await api.contextMenu.show(items, position);
    if (clicked === null) return;
    await activate(clicked as FileContextMenuAction, target);
  };

  return {
    buildItems,
    capabilities,
    activate,
    show,
  };
}

export function useFileContextMenuHandler(environmentId: EnvironmentId | null) {
  const contextMenu = useFileContextMenu(environmentId);
  return (target: FileContextMenuTarget, event?: { clientX: number; clientY: number }) => {
    void contextMenu.show(target, event ? { x: event.clientX, y: event.clientY } : undefined);
  };
}
