import { EDITORS, type EditorId } from "@goat2/contracts";

import { getLocalFileManagerName } from "~/lib/utils";
import type { useWebT } from "~/i18n/index";

const editorLabels = new Map<EditorId, string>(EDITORS.map((editor) => [editor.id, editor.label]));

export function editorLabelForPlatform(editorId: EditorId, platform: string): string {
  if (editorId === "file-manager") {
    return getLocalFileManagerName(platform);
  }

  return editorLabels.get(editorId) ?? "Editor";
}

export function openInEditorMenuLabel(editorId: EditorId | null, t: ReturnType<typeof useWebT>): string {
  return editorId === null || editorId === "file-manager"
    ? t("chat.openIn.editor")
    : t("chat.openIn.app", { editor: editorLabels.get(editorId) ?? "Editor" });
}
