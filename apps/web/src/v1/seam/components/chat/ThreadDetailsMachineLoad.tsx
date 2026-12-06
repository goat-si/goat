// CPU, memory and disk on the machine the thread runs on (upstream t3code 9f887c5a39 #44714
// ThreadDetailsMachineLoad.tsx, MIT, adapted: GOAT 2 reads the machine's HostSample from the fleet feed
// (hostLoad.ts) and renders the compact Option D 3-ring capsule + hover breakdown popover).
import { useWebT } from "../../../../i18n/index.ts";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { MachineLoadCapsule, useMachineLoadMetrics } from "./ThreadDetailsTelemetry";

/** `nodeId`: the thread card's machine (a remote thread); null for a thread on this machine. */
export function ThreadDetailsMachineLoad({ nodeId }: { readonly nodeId: string | null }) {
  const t = useWebT();
  const metrics = useMachineLoadMetrics(nodeId, true);
  if (metrics === null || metrics.length === 0) return null;
  return (
    <ThreadDetailsSection
      headingId="thread-details-machine-load-heading"
      title={t("thread.machineLoad.title")}
      showHeading={false}
    >
      <div className="flex items-center justify-end px-2.5 py-1 text-xs">
        <MachineLoadCapsule nodeId={nodeId} metrics={metrics} />
      </div>
    </ThreadDetailsSection>
  );
}
