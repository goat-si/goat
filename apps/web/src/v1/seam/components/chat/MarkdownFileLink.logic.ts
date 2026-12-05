import { webT } from "../../../../i18n/index.ts";
// Seam (lane F, wp7 / Wave 3-3): ported from v1 apps/web/src/components/chat/MarkdownFileLink.logic.ts @916b5cc.
// Enables real desktop file shell actions (open in editor, reveal in Finder/Explorer) when a local environment resolves.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";
import { splitFilePathPosition } from "@goat/shared/fileLinks";

import {
  shouldOpenMarkdownFileLinkInBrowserByDefault,
  type MarkdownFileLinkMeta,
} from "../../../markdown-links";
import type { RemoteOpenMode } from "../../remoteOpen";

export function canUseMarkdownFileShellActions(
  environmentId: EnvironmentId | null,
  remoteOpenMode: RemoteOpenMode,
  isRemoteOpenResolved: boolean,
): boolean {
  return environmentId !== null && isRemoteOpenResolved && remoteOpenMode === "local-exec";
}

export function hasMarkdownFilePrimaryAction(input: {
  readonly canOpenInEditor: boolean;
  readonly canOpenInBrowser: boolean;
  readonly canOpenInPanel: boolean;
  readonly canOpenMedia?: boolean;
}): boolean {
  return (
    input.canOpenInEditor ||
    input.canOpenInBrowser ||
    input.canOpenInPanel ||
    input.canOpenMedia === true
  );
}

export function markdownFileCopyMenuItems({
  targetPath,
  workspaceRelativePath,
}: Pick<MarkdownFileLinkMeta, "targetPath" | "workspaceRelativePath">) {
  const items = [
    {
      id: "copy-full",
      label: webT("chat.copyFullPath"),
      value: splitFilePathPosition(targetPath).path,
      title: webT("chat.fullPath"),
    },
  ];
  if (workspaceRelativePath !== null) {
    items.unshift({
      id: "copy-relative",
      label: webT("chat.copyRelativePath"),
      value: workspaceRelativePath,
      title: webT("chat.relativePath"),
    });
  }
  return items;
}

export function shouldUseMarkdownFileBrowserPrimaryAction(input: {
  readonly iconPath: string;
  readonly canOpenInEditor: boolean;
  readonly canOpenInBrowser: boolean;
  readonly canOpenInPanel: boolean;
}): boolean {
  return (
    input.canOpenInBrowser &&
    (shouldOpenMarkdownFileLinkInBrowserByDefault(input.iconPath) ||
      (!input.canOpenInEditor && !input.canOpenInPanel))
  );
}
