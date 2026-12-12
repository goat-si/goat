import { AuthFilesystemWriteScope, type EnvironmentId, type ProjectEntry } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { useState, type ReactNode } from "react";

import { NewFolderSheet } from "../../components/NewFolderSheet";
import { useSafeGT } from "../../i18n/safeGT";
import { newFolderErrorMessage, newFolderParents, newFolderStartPath } from "../../lib/newFolder";
import { createWorkspaceFolderCommand } from "../../state/newFolder";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";

/** The part of useFileTreeEntries the Files viewer's New folder reads and drives. */
export interface WorkspaceNewFolderTree {
  readonly entries: ReadonlyArray<Pick<ProjectEntry, "path" | "kind">>;
  readonly selectedPath: string | null;
  readonly refresh: () => Promise<unknown>;
  readonly setExpandedPaths: (update: (current: ReadonlySet<string>) => ReadonlySet<string>) => void;
  readonly selectPath: (path: string) => void;
}

/**
 * Files viewer New folder (#5382): `workspace_create_directory` in the thread's workspace, which the host resolves
 * from the thread (a remote thread's folder on its own machine). Offered only for a thread whose connection holds
 * `filesystem:write`. The field starts in the selected folder or the selected file's folder; once the folder exists
 * the tree is read again, its parents open and the new folder is selected.
 */
export function useWorkspaceNewFolder(input: {
  readonly environmentId: EnvironmentId | null;
  readonly cwd: string | null;
  readonly threadId: string | null;
  /** Where the folder goes, as the sheet names it (the project). */
  readonly location: string;
  readonly tree: WorkspaceNewFolderTree;
}): { readonly open: (() => void) | null; readonly sheet: ReactNode } {
  const gt = useSafeGT();
  const canWrite = useEnvironmentScope(input.environmentId, AuthFilesystemWriteScope);
  const create = useAtomCommand(createWorkspaceFolderCommand, { reportFailure: false });
  // An open sheet keeps the workspace it was opened for, so a reconnect that hides the action for a moment neither
  // closes it nor brings it back later on its own. Each opening has its own number, so an answer for a dismissed
  // sheet never closes a newer one. The sheet reads its starting path once, when it opens.
  const [sheet, setSheet] = useState<{
    readonly generation: number;
    readonly target: {
      readonly environmentId: EnvironmentId;
      readonly cwd: string;
      readonly threadId: string;
    } | null;
  }>({ generation: 0, target: null });
  const { environmentId, cwd, threadId, tree } = input;
  const open =
    canWrite && environmentId !== null && cwd !== null && threadId !== null
      ? () =>
          setSheet((current) => ({
            generation: current.generation + 1,
            target: { environmentId, cwd, threadId },
          }))
      : null;
  const { generation, target } = sheet;
  if (target === null) return { open, sheet: null };
  const submit = async (relativePath: string): Promise<string | null> => {
    const result = await create({
      environmentId: target.environmentId,
      input: { cwd: target.cwd, threadId: target.threadId, relativePath },
    });
    if (AsyncResult.isFailure(result)) return newFolderErrorMessage(Cause.squash(result.cause), gt);
    const made = result.value.relativePath;
    setSheet((current) => (current.generation === generation ? { ...current, target: null } : current));
    // A failed read shows in the tree itself; the folder exists either way.
    await tree.refresh().catch(() => undefined);
    const parents = newFolderParents(made);
    if (parents.length > 0) {
      tree.setExpandedPaths((current) =>
        parents.every((path) => current.has(path)) ? current : new Set([...current, ...parents]),
      );
    }
    tree.selectPath(made);
    return null;
  };
  return {
    open,
    sheet: (
      <NewFolderSheet
        location={input.location}
        initialName={newFolderStartPath(tree.selectedPath, tree.entries)}
        nested
        onSubmit={submit}
        onClose={() => setSheet((current) => ({ ...current, target: null }))}
      />
    ),
  };
}
