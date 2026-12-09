// The fleet snapshot and this machine's node id live with the GOAT 2 fleet code (fleet/fleetSnapshot.ts), so the GOAT 2
// lists outside the seam (Threads, Bot Home) read the same subscription; the seam keeps importing them from here.
export { readFleetSnapshot, readLocalNodeId, useLocalNodeId, watchFleetSnapshot, type FleetWatchable } from "../../../fleet/fleetSnapshot.ts";
