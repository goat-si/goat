// GOAT Artifacts P1-D: the right panel's artifact tab (rightPanelStore kind "artifact"): the viewer with the
// artifact's live record from the feed, for this machine or the machine that owns it. The panel is already inside the
// [data-v1] boundary, so Markdown draws with the bot chat's renderer directly.
import type { MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { ArtifactViewer } from "../../../../artifacts/ArtifactViewer.tsx";
import { findArtifact } from "../../../../artifacts/artifactGroups.ts";
import { useArtifactScopes } from "../../../../artifacts/useArtifacts.ts";
import { V1BotMarkdown } from "../BotMarkdown.tsx";

export function ArtifactPanelSurface(props: { readonly artifactId: string; readonly machine: MachineRef | null }) {
  const client = useOptionalHostClient();
  const feed = useArtifactScopes(client, [props.machine]);
  if (!client) return null;
  return (
    <div data-right-panel="artifact" className="relative flex min-h-0 min-w-0 flex-1 flex-col">
      <ArtifactViewer
        client={client}
        artifact={{ artifactId: props.artifactId, machine: props.machine }}
        record={findArtifact(feed, props.machine, props.artifactId)}
        machineLabel={props.machine ? props.machine.name || props.machine.nodeId : null}
        placement="panel"
        renderMarkdown={(text) => <V1BotMarkdown text={text} />}
      />
    </div>
  );
}
