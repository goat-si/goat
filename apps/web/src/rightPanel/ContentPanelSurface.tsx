// The panel's view of a saved item: an artifact, a generated media item or an installed GOAT App.
import { appsOffered } from "../goat-apps/deferredApps.ts";
import { GoatAppDockSurface } from "../goat-apps/GoatAppDockSurface.tsx";
import { MediaPanelSurface } from "../media-gen/MediaPanelSurface.tsx";
import { isContentKind, type ContentSurface } from "../rightPanelContentTabs.ts";
import type { RightPanelSurface } from "../rightPanelStore.ts";
import { ArtifactPanelSurface } from "./ArtifactPanelSurface.tsx";
import { closeThreadRightPanelTab } from "./rightPanelControls.ts";

export const isContentSurface = (surface: RightPanelSurface): surface is ContentSurface => isContentKind(surface.kind);

export function ContentPanelSurface({ surface, panelId, threadId, visible, closesPane }: {
  readonly surface: ContentSurface;
  readonly panelId: string;
  readonly threadId: string | null;
  readonly visible: boolean;
  /** The panel is the whole pane and this is its only tab, so the artifact offers to close it. */
  readonly closesPane: boolean;
}) {
  if (surface.kind === "media") return <MediaPanelSurface threadId={surface.threadId} attachmentId={surface.attachmentId} />;
  if (surface.kind === "goat-app") return appsOffered() && <GoatAppDockSurface appId={surface.appId} title={surface.title} panelId={panelId} visible={visible} />;
  return <ArtifactPanelSurface panelId={panelId} artifactId={surface.artifactId} machine={surface.machine} version={surface.version} openedAt={surface.openedAt}
    onClose={closesPane ? () => { closeThreadRightPanelTab(threadId); } : undefined} />;
}
