import { webT } from "../../i18n/index.ts";
import type { EnvironmentId } from "@goat2/contracts";
import { splitFilePathPosition } from "@goat2/client/file-links";

import { type MarkdownFileLinkMeta } from "../../markdown-links";
import type { RemoteOpenMode } from "../../remoteOpen";

export function canUseMarkdownFileShellActions(
  environmentId: EnvironmentId | null,
  remoteOpenMode: RemoteOpenMode,
  isRemoteOpenResolved: boolean,
): boolean {
  return environmentId !== null && isRemoteOpenResolved && remoteOpenMode === "local-exec";
}
