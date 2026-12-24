// One artifact on a page of its own (/popout/thread/<artifact id>?surface=artifact): where an artifact link opens when no
// right panel is on screen. The viewer is the right panel's, so an HTML artifact stays in its sandboxed frame here too.
import { findArtifact } from "../artifacts/artifactGroups.ts";
import { internMachine } from "../artifacts/artifactMachines.ts";
import { useArtifactScopes } from "../artifacts/useArtifacts.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useClient, useHostSelector, useMachineInterest } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { ArtifactPanelSurface } from "../rightPanel/ArtifactPanelSurface.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { PopoutWindowFrame } from "./SurfacePopoutChrome.tsx";
import type { ArtifactPopoutRef } from "./threadPopoutLocation.ts";

export function ArtifactPopoutView({ popout }: { readonly popout: ArtifactPopoutRef }) {
  const t = useWebT();
  const client = useClient();
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
  const listed = useFleetFeed().snapshot?.machines.find((m) => m.status.machine.nodeId === popout.machineId)?.status.machine;
  const machine = popout.machineId === null ? null : internMachine({ nodeId: popout.machineId, name: listed?.name ?? popout.machineId });
  useMachineInterest(machine, "focus", { open: true });
  const feed = useArtifactScopes(client, [machine]);
  const title = findArtifact(feed, machine, popout.artifactId)?.title ?? t("artifacts.chip.untitled");
  return (
    <PopoutWindowFrame
      header={
        <>
          <title>{title}</title>
          <span style={{ fontSize: 13, fontWeight: 600, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{title}</span>
        </>
      }
    >
      {refused ? (
        <p role="status" style={{ color: "var(--fg-muted)", margin: "auto", padding: 24 }}>{t("popout.refused")}</p>
      ) : (
        <V1Boundary data-artifact-popout={popout.artifactId} style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}>
          <ArtifactPanelSurface artifactId={popout.artifactId} machine={machine} version={popout.version} standalone />
        </V1Boundary>
      )}
    </PopoutWindowFrame>
  );
}
