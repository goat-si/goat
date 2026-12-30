// Apart from workspaceParts.tsx, which the entry loads for the boot screen: these rows belong to the workspace alone.
import type { DesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import { UpdateReadyBanner } from "../desktop/RestartCoordinators.tsx";
import { V1Boundary } from "../surfaces.shell.ts";
import { WorkspaceStatusBannerFallback } from "./workspaceParts.tsx";

/** Keep Restart above connection notices so a disconnect cannot move it under the pointer.
 * Chats may show host status themselves. */
export function WorkspaceBannerRows({ status, updates }: { readonly status: boolean; readonly updates?: DesktopUpdatesStore | undefined }) {
  return (
    <>
      <V1Boundary style={{ display: "contents" }}><UpdateReadyBanner {...(updates ? { store: updates } : {})} /></V1Boundary>
      {status ? <WorkspaceStatusBannerFallback /> : null}
    </>
  );
}
