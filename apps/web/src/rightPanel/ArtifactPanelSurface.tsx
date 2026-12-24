// GOAT Artifacts P1-D: the right panel's artifact tab (rightPanelStore kind "artifact"): the viewer with the
// artifact's live record from the feed, for this machine or the machine that owns it. The panel is already inside the
// [data-v1] boundary, so Markdown draws with the bot chat's renderer directly. ART-UX: a timeline chip opens the version
// it names; another machine the fleet lists as not online shows as offline at once (ArtifactMachineOffline).
import type { MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { ArtifactViewer } from "../artifacts/ArtifactViewer.tsx";
import { ArtifactCloseIcon } from "../artifacts/ArtifactIcons.tsx";
import { findArtifact } from "../artifacts/artifactGroups.ts";
import { useArtifactMachineOffline } from "../artifacts/artifactMachines.ts";
import { useArtifactScopes } from "../artifacts/useArtifacts.ts";
import { artifactsScopeKey } from "../host/artifacts.ts";
import { V1BotMarkdown } from "../BotMarkdown.tsx";
import { useWebT } from "../i18n/index.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";

export function ArtifactPanelSurface(props: {
  readonly artifactId: string;
  readonly machine: MachineRef | null;
  readonly version?: number | null | undefined;
  /** When the tab was last opened: opening it again (a chip clicked again) shows its version again. */
  readonly openedAt?: number | undefined;
  readonly onClose?: (() => void) | undefined;
  /** On a page of its own, without the app around it. */
  readonly standalone?: boolean | undefined;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const feed = useArtifactScopes(client, [props.machine]);
  const offline = useArtifactMachineOffline(props.machine);
  if (!client) return null;
  return (
    <div data-right-panel="artifact" className="relative flex min-h-0 min-w-0 flex-1 flex-col">
      <ArtifactViewer
        key={String(props.version ?? "latest") + ":" + String(props.openedAt ?? 0)}
        client={client}
        artifact={{ artifactId: props.artifactId, machine: props.machine }}
        record={findArtifact(feed, props.machine, props.artifactId)}
        deleted={feed.scopes[artifactsScopeKey(props.machine)]?.deletedArtifactIds.includes(props.artifactId) ?? false}
        machineLabel={props.machine ? props.machine.name || props.machine.nodeId : null}
        placement={props.onClose ? "well" : "panel"}
        confirmDelete={confirmWithDialogFallback}
        actions={props.onClose ? <button type="button" className="artifact-action artifact-icon-action" aria-label={t("artifacts.viewer.close")} data-tooltip={t("artifacts.viewer.close")} onClick={props.onClose}><ArtifactCloseIcon /></button> : null}
        standalone={props.standalone}
        initialVersion={props.version ?? null}
        machineOffline={offline}
        renderMarkdown={(text) => <V1BotMarkdown text={text} />}
      />
    </div>
  );
}
