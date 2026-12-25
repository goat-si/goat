// Apart from workspaceParts.tsx, which the entry loads for the boot screen: these rows belong to the workspace alone.
import type { DesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import { UpdateReadyBanner } from "../desktop/RestartCoordinators.tsx";
import { V1Boundary } from "../surfaces.shell.ts";
import { WorkspaceStatusBannerFallback } from "./workspaceParts.tsx";

/**
 * The rows between the top bar and the page. A ready update comes first: a connection lost after it then moves the page
 * and not its Restart button. status is false where the thread or the bot chat shows the host's state itself.
 */
export function WorkspaceBannerRows({ status, updates }: { readonly status: boolean; readonly updates?: DesktopUpdatesStore | undefined }) {
  return (
    <>
      <V1Boundary style={{ display: "contents" }}><UpdateReadyBanner {...(updates ? { store: updates } : {})} /></V1Boundary>
      {status ? <WorkspaceStatusBannerFallback /> : null}
    </>
  );
}
