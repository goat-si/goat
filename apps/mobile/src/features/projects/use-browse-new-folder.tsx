import { AuthFilesystemWriteScope, type EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { useState, type ReactNode } from "react";

import { NewFolderSheet } from "../../components/NewFolderSheet";
import { useSafeGT } from "../../i18n/safeGT";
import { newFolderErrorMessage } from "../../lib/newFolder";
import { createBrowsedFolderCommand } from "../../state/newFolder";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";

/**
 * Add project's folder browser New folder (#5382): `create_directory` in the folder being browsed on the paired host,
 * then the browser moves into the new folder (a clone destination keeps its repository name under it). Offered once
 * the folder is listed and the connection holds `filesystem:write`. The field starts with the typed last segment
 * when no folder there has that name, as the web palette offers `New folder “name”`.
 */
export function useBrowseNewFolder(input: {
  readonly environmentId: EnvironmentId;
  readonly browseDirectoryPath: string;
  readonly typedName: string;
  readonly existingNames: ReadonlyArray<string>;
  readonly caseInsensitive: boolean;
  readonly enabled: boolean;
  readonly navigateToBrowsePath: (target: {
    readonly browseDirectoryPath: string;
    readonly selectedDirectoryName?: string;
  }) => Promise<boolean>;
}): { readonly open: (() => void) | null; readonly sheet: ReactNode } {
  const gt = useSafeGT();
  const canWrite = useEnvironmentScope(input.environmentId, AuthFilesystemWriteScope);
  const create = useAtomCommand(createBrowsedFolderCommand, { reportFailure: false });
  // Each opening has its own number, so an answer for a dismissed sheet never closes a newer one.
  const [draft, setDraft] = useState<{
    readonly initialName: string;
    readonly parentPath: string;
    readonly generation: number;
  } | null>(null);
  const [openings, setOpenings] = useState(0);
  if (!canWrite || !input.enabled || input.browseDirectoryPath.length === 0) {
    return { open: null, sheet: null };
  }
  const typed = input.typedName.trim();
  const taken = input.existingNames.some((name) =>
    input.caseInsensitive ? name.toLowerCase() === typed.toLowerCase() : name === typed,
  );
  const initialName = typed.length > 0 && !taken ? typed : "";
  const parentPath = draft?.parentPath ?? input.browseDirectoryPath;
  const generation = draft?.generation ?? openings;
  const submit = async (name: string): Promise<string | null> => {
    const result = await create({ environmentId: input.environmentId, input: { parentPath, name } });
    if (AsyncResult.isFailure(result)) return newFolderErrorMessage(Cause.squash(result.cause), gt);
    setDraft((current) => (current?.generation === generation ? null : current));
    await input.navigateToBrowsePath({
      browseDirectoryPath: parentPath,
      selectedDirectoryName: result.value.name,
    });
    return null;
  };
  return {
    open: () => {
      setOpenings(openings + 1);
      setDraft({ initialName, parentPath: input.browseDirectoryPath, generation: openings + 1 });
    },
    sheet:
      draft === null ? null : (
        <NewFolderSheet
          location={draft.parentPath}
          initialName={draft.initialName}
          nested={false}
          onSubmit={submit}
          onClose={() => setDraft(null)}
        />
      ),
  };
}
