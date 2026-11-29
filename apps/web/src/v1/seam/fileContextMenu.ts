// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/fileContextMenu.ts @916b5cc. No native file context menu in GOAT 2.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export function useFileContextMenuHandler(_environmentId: EnvironmentId | null) {
  return (_target: unknown, _event?: { clientX: number; clientY: number }) => {};
}

// Lane P3-F: the lifted Files tree (FileBrowserPanel, useFileTreeActions) reads v1's menu model. GOAT 2's host offers no
// shell actions (open in the default app, reveal, open with an editor) yet, so v1's capability rules leave every one
// of them out (v1 fileContextMenu.ts:76-108 offers only what the environment advertises): no items, no reveal label,
// and the tree's own copy and mention items stay. Types copied from v1 :24-39, :65-69.
export type FileContextMenuAction =
  | "copy-relative"
  | "copy-full"
  | "reveal-in-folder"
  | "open"
  /** Submenu parent; never the activated id. */
  | "open-with"
  | `editor:${string}`;

export interface FileContextMenuTarget {
  readonly environmentId: EnvironmentId | null;
  /** Repo- or workspace-relative file path, as shown in diffs. */
  readonly filePath: string;
  readonly workspaceRoot: string | undefined;
  readonly repositoryRoot?: string | undefined;
}

export interface FileContextMenuCapabilities {
  readonly revealLabel: string | undefined;
  readonly canOpenDefault: boolean;
  readonly editorIds: ReadonlyArray<string>;
}

const NO_SHELL: FileContextMenuCapabilities = { revealLabel: undefined, canOpenDefault: false, editorIds: [] };

export function useFileContextMenu(_environmentId: EnvironmentId | null) {
  return {
    buildItems: (_target: FileContextMenuTarget): Array<{ id: string; label: string }> => [],
    capabilities: NO_SHELL,
    activate: async (_action: FileContextMenuAction, _target: FileContextMenuTarget): Promise<void> => {},
    show: async (_target: FileContextMenuTarget, _position?: { x: number; y: number }): Promise<void> => {},
  };
}
