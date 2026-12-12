// Seam (lane F, gap G6) for v1 packages/client-runtime/src/connection/presentation.ts @916b5ccc1b2: lifted code reads only the
// presentation type (presentation.ts:61-67); GOAT 2's one host is presented by seam goat2/inbox/source.ts.
import type { ConnectionCatalogEntry, EnvironmentConnectionPresentation } from "./environmentConnection.ts";
// Lifted fleetConnection.ts (lane R-E) & operations/projects.ts (G20) import these types from here.
export type { EnvironmentConnectionPhase, EnvironmentConnectionPresentation } from "./environmentConnection.ts";

export interface EnvironmentPresentation {
  readonly entry: ConnectionCatalogEntry;
  readonly connection: EnvironmentConnectionPresentation;
  readonly serverConfig: unknown;
  readonly refusedRouteIds: ReadonlyArray<string>;
}
