// GOAT 2 (ART-UX, owner 2026-12-08): an artifact on another machine that cannot be reached right now gets one clear
// "machine offline" state wherever it is shown (right panel, Artifacts page, frame), never a blank panel or a raw
// transport error. The connected host answers a forwarded artifact command for a machine it cannot reach with
// remote_unreachable (ui_panel.rs), a render or feed with not_available (remote_dispatch_artifacts.rs,
// remote_artifacts.rs), and the shell's own transport with no_answer or disconnected.
import { useWebT } from "../i18n/index.ts";
import { EmptyState } from "../components/ui/empty.tsx";
import { ArtifactsIcon } from "./ArtifactIcons.tsx";

const OFFLINE_REASONS = new Set(["remote_unreachable", "peer_unreachable", "not_available", "no_answer", "disconnected", "identity_changed"]);

/** Whether an artifact command for another machine failed because that machine is out of reach. */
export function isMachineOfflineReason(reason: string | null | undefined): boolean {
  return reason != null && OFFLINE_REASONS.has(reason);
}

export function ArtifactMachineOffline(props: { readonly machineLabel: string; readonly onRetry?: (() => void) | undefined }) {
  const webT = useWebT();
  return (
    <div className="artifact-viewer-offline" data-artifact-offline="" role="status">
      <EmptyState
        icon={<ArtifactsIcon size={24} />}
        title={webT("artifacts.offline.title", { machine: props.machineLabel })}
        description={webT("artifacts.offline.body", { machine: props.machineLabel })}
      >
        {props.onRetry ? (
          <button type="button" className="artifact-restore" data-artifact-offline-retry="" onClick={props.onRetry}>
            {webT("artifacts.offline.retry")}
          </button>
        ) : null}
      </EmptyState>
    </div>
  );
}
