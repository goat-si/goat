// GOAT Artifacts P1-D: the right panel's artifact tab (rightPanelStore kind "artifact"): the viewer with the
// artifact's own live record, from this machine or the machine that owns it. The panel is already inside the
// [data-v1] boundary, so Markdown draws with the bot chat's renderer directly. ART-UX: a timeline chip opens the version
// it names; another machine the fleet lists as not online shows as offline at once (ArtifactMachineOffline).
import type { MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { ArtifactViewer } from "../artifacts/ArtifactViewer.tsx";
import { ArtifactCloseIcon } from "../artifacts/ArtifactIcons.tsx";
import { useArtifactMachineOffline } from "../artifacts/artifactMachines.ts";
import { useArtifactRecord } from "../artifacts/useArtifacts.ts";
import { V1BotMarkdown } from "../BotMarkdown.tsx";
import { useWebT } from "../i18n/index.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";

export function ArtifactPanelSurface(props: {
  /** The panel this tab is in, by its thread. */
  readonly panelId?: string | undefined;
  readonly artifactId: string;
  readonly machine: MachineRef | null;
  readonly version?: number | null | undefined;
  /** When the tab was last opened: opening it again (a chip clicked again) shows its version again. */
  readonly openedAt?: number | undefined;
  readonly onClose?: (() => void) | undefined;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const { record, deleted } = useArtifactRecord(client, props.machine, props.artifactId);
  const offline = useArtifactMachineOffline(props.machine);
  if (!client) return null;
  return (
    <div data-right-panel="artifact" className="relative flex min-h-0 min-w-0 flex-1 flex-col">
      <ArtifactViewer
        key={String(props.version ?? "latest") + ":" + String(props.openedAt ?? 0)}
        client={client}
        artifact={{ artifactId: props.artifactId, machine: props.machine }}
        record={record}
        deleted={deleted}
        machineLabel={props.machine ? props.machine.name || props.machine.nodeId : null}
        placement={props.onClose ? "well" : "panel"}
        panelId={props.panelId}
        confirmDelete={confirmWithDialogFallback}
        actions={props.onClose ? <button type="button" className="artifact-action artifact-icon-action" aria-label={t("artifacts.viewer.close")} data-tooltip={t("artifacts.viewer.close")} onClick={props.onClose}><ArtifactCloseIcon /></button> : null}
        initialVersion={props.version ?? null}
        machineOffline={offline}
        renderMarkdown={(text) => <V1BotMarkdown text={text} />}
      />
    </div>
  );
}
