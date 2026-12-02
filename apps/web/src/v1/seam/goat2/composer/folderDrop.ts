import { getDesktopPathForFile } from "../../../../desktop/useDesktopBridges.ts";
import { createMentionChipAttrs, type ComposerChipInsertion } from "./composerChipNodes.tsx";

/** GOAT 1 folderDrop.ts:53-59: an unavailable native path must not become a guessed name. */
export function droppedFolderChip(folder: File): ComposerChipInsertion | null {
  const path = getDesktopPathForFile(folder);
  return path === null ? null : { type: "composer-mention", attrs: createMentionChipAttrs(path, "directory") };
}
