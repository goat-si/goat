import type { FileTree } from "@pierre/trees";

import { toastManager } from "~/components/ui/toast";
import { copyFilePath, resolveFilePathCopyTargets } from "~/filePathCopy";
import "../../i18n/groups/fileView.ts";
import { webT } from "../../i18n/index.ts";

export type FilePathCopyCommand = "files.copyPath" | "files.copyRelativePath";

/** Multi-selection wins. Otherwise prefer focus because toggling a folder by keyboard
 * keeps focus but can clear selection. */
export function fileTreeCopyPaths(
  model: Pick<FileTree, "getFocusedPath" | "getSelectedPaths">,
): string[] {
  const selected = model.getSelectedPaths();
  const focused = model.getFocusedPath();
  const paths = selected.length > 1 ? selected : focused !== null ? [focused] : selected;
  return paths.map((path) => path.replace(/\/$/, ""));
}

/** Copy the whole selection or nothing. Paths outside the thread's workspace root
 * have no relative form. */
export async function copyFilePathsForCommand(
  command: FilePathCopyCommand,
  filePaths: readonly string[],
  workspaceRoot: string,
): Promise<void> {
  if (filePaths.length === 0) return;
  const full = command === "files.copyPath";
  const paths = filePaths.map((filePath) => {
    const targets = resolveFilePathCopyTargets({ filePath, workspaceRoot });
    return full ? targets.fullPath : targets.relativePath;
  });
  const missing = paths.filter((path) => path === null).length;
  if (missing > 0) {
    toastManager.add({
      type: "error",
      title: full ? webT("fileView.copy.noFullPath") : webT("fileView.copy.noRelativePath"),
      description: full
        ? filePaths.join("\n")
        : filePaths.length === 1
          ? webT("fileView.copy.outsideOne", { root: workspaceRoot })
          : webT("fileView.copy.outsideOther", { missing, total: filePaths.length, root: workspaceRoot }),
    });
    return;
  }
  await copyFilePath(
    paths.filter((path) => path !== null),
    full ? "Full path" : "Relative path",
  );
}

export function hasRelativeCopyPaths(filePaths: readonly string[], workspaceRoot: string) {
  return filePaths.every(
    (filePath) => resolveFilePathCopyTargets({ filePath, workspaceRoot }).relativePath !== null,
  );
}
