// Seam (lane F, gap G6) for v1 packages/client-runtime/src/state/connections.ts @916b5ccc1b2: v1's connection registry and
// supervisor are not carried (GOAT 2 has one local host). Lifted code reads only the catalog state type (connections.ts:24-27).
import type { EnvironmentId } from "@goat2/contracts";
import type { ConnectionCatalogEntry } from "./environmentConnection.ts";

export interface EnvironmentCatalogState {
  readonly isReady: boolean;
  readonly entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>;
}
