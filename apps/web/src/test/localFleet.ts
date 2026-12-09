// Tests whose cards name this machine by a node id (a remote thread's launchedBy.environmentId when this machine launched
// it): the client's fleet names that node as this machine (fleet/fleetSnapshot.ts useLocalNodeId), as the host's fleet
// does once it answers. Without it the client does not know its own node id, and such a launcher stays unplaced
// (threadIdentity resolveLauncherOwnerNode: an unknown machine is never taken for this one).
import type { FleetSnapshot } from "@goat2/contracts-rs";
import type { FleetFeed } from "../host/client.ts";

export function knowLocalNode(client: { watchFleet: (cb: (feed: FleetFeed) => void) => () => void }, nodeId: string): void {
  const snapshot = { localNodeId: nodeId, machines: [{ status: { machine: { nodeId, name: "This machine" }, state: "online", version: "0.0.0+test" } }] } as unknown as FleetSnapshot;
  client.watchFleet = (cb) => {
    cb({ snapshot, unavailable: null });
    return () => {};
  };
}
