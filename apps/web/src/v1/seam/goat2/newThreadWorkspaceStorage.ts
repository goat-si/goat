// Store local draft grants with the project they belonged to. A path selection must never
// silently follow a different project when the host list is empty during reconnection.
import { setUpdateDraftBlocker } from "../../../desktop/updateDraftGuard";
import { isAbsolutePath } from "@goat/shared/path";
import type { NewThreadWorkspace } from "./newThreadDraft";

import { isFolderWorkspace, type FolderWorkspace } from "./folderWorkspaces";

const STORAGE_KEY = "goat2:new-thread-workspace:v1";
interface SavedWorkspace {
  readonly namedWorkspace?: FolderWorkspace;
  readonly projectId: string;
  readonly projectRoot: string;
  readonly workspace: NewThreadWorkspace;
  readonly explicit: boolean;
  readonly roots: readonly string[];
}

export function readSavedWorkspace(): SavedWorkspace | null {
  try {
    const value = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    const workspace = value?.workspace;
    if (!workspace || (value.namedWorkspace !== undefined && !isFolderWorkspace(value.namedWorkspace)) || typeof value.projectId !== "string" || typeof value.projectRoot !== "string" ||
        typeof value.explicit !== "boolean" || !Array.isArray(value.roots) ||
        !value.roots.every((root: unknown) => typeof root === "string" && isAbsolutePath(root)) ||
        !["local", "worktree"].includes(workspace.envMode) ||
        !(workspace.branch === null || typeof workspace.branch === "string") ||
        !(workspace.worktreePath === null || (typeof workspace.worktreePath === "string" && isAbsolutePath(workspace.worktreePath))) ||
        typeof workspace.startFromOrigin !== "boolean") return null;
    return value;
  } catch { return null; }
}

export function saveWorkspace(value: SavedWorkspace | null): void {
  try {
    if (value) localStorage.setItem(STORAGE_KEY, JSON.stringify(value));
    else localStorage.removeItem(STORAGE_KEY);
    setUpdateDraftBlocker("workspace-storage", false);
  } catch { setUpdateDraftBlocker("workspace-storage", true); }
}
