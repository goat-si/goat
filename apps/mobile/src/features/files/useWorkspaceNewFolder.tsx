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
  // The sheet reads its starting path once, when it opens; `open` keeps one identity for native header buttons.
  // Each opening has its own number, so an answer for a dismissed sheet never closes a newer one.
  const [sheet, setSheet] = useState({ open: false, generation: 0 });
  const { environmentId, cwd, threadId, tree } = input;
  if (!canWrite || environmentId === null || cwd === null || threadId === null) {
    return { open: null, sheet: null };
  }
  const { generation } = sheet;
  const submit = async (relativePath: string): Promise<string | null> => {
    const result = await create({ environmentId, input: { cwd, threadId, relativePath } });
    if (AsyncResult.isFailure(result)) return newFolderErrorMessage(Cause.squash(result.cause), gt);
    const made = result.value.relativePath;
    setSheet((current) => (current.generation === generation ? { ...current, open: false } : current));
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
    open: () => setSheet((current) => ({ open: true, generation: current.generation + 1 })),
    sheet: sheet.open ? (
      <NewFolderSheet
        location={input.location}
        initialName={newFolderStartPath(tree.selectedPath, tree.entries)}
        nested
        onSubmit={submit}
        onClose={() => setSheet((current) => ({ ...current, open: false }))}
      />
    ) : null,
  };
}
