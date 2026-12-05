import { webT } from "../../../../i18n/index.ts";
import { getDesktopPathForFile } from "../../../../desktop/useDesktopBridges.ts";
import { createMentionChipAttrs, type ComposerChipInsertion } from "./composerChipNodes.tsx";
import { toastManager } from "../../../components/ui/toast";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";

/** GOAT 1 folderDrop.ts:53-59: an unavailable native path must not become a guessed name. */
export function droppedFolderChip(folder: File): ComposerChipInsertion | null {
  const path = getDesktopPathForFile(folder);
  return path === null ? null : { type: "composer-mention", attrs: createMentionChipAttrs(path, "directory") };
}

export function notifyFileAttachmentsUnavailable(reason?: string | null): void {
  toastManager.add({ type: "error", title: reason || webT("composer.attachmentsUnsupported") });
}

export function addComposerFolders({ folders, editor, remote }: {
  folders: ReadonlyArray<File>;
  editor: Pick<ComposerEditorHandle, "focusAtEnd" | "insertChips"> | null | undefined;
  remote?: boolean | undefined;
}): void {
  if (folders.length === 0) return;
  if (remote) {
    toastManager.add({ type: "error", title: webT("composer.foldersLocalOnly") });
    return;
  }
  for (const folder of folders) {
    const chip = droppedFolderChip(folder);
    if (!chip) {
      toastManager.add({ type: "error", title: webT("composer.folderPathFailed", { name: folder.name }), description: webT("composer.folderPathHint") });
    } else if (!editor) {
      toastManager.add({ type: "error", title: webT("composer.folderAddFailed"), description: webT("composer.folderBusy") });
      return;
    } else {
      editor.focusAtEnd();
      editor.insertChips([chip]);
    }
  }
}
