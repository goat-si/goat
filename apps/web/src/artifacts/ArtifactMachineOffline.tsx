// The same outage can yield remote_unreachable for commands, not_available
// for renders or feeds, and no_answer or disconnected in the shell.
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
