import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import type {
  FleetCloudAgentGroup as ClientFleetCloudAgentGroup,
  FleetCloudRun as ClientFleetCloudRun,
  FleetCloudRunSource as ClientFleetCloudRunSource,
} from "@goat2/client/fleet-cloud-agents";

// Moved to @goat2/client (Cut 3C). Its types are generic over the ids; v1 callers keep this path and
// these branded forms.
export {
  groupCloudAgentRuns,
  nextCloudRunExpiry,
  type CloudAgentProvider,
  type FleetCloudRunState,
} from "@goat2/client/fleet-cloud-agents";

export type FleetCloudRun = ClientFleetCloudRun<EnvironmentId, ThreadId>;
export type FleetCloudAgentGroup = ClientFleetCloudAgentGroup<EnvironmentId, ThreadId>;
export type FleetCloudRunSource = ClientFleetCloudRunSource<EnvironmentId, ThreadId>;
