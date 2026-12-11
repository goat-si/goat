// Moved to @goat2/client (Cut 3E): opencodex-compat; v1 callers keep this path.
export * from "@goat2/client/opencodex-compat";
import type { OpenCodexInventorySnapshot, OpenCodexProtocolEvidence } from "@goat2/contracts";
import type { homeLocalFallback, openCodexPairVerdict } from "@goat2/client/opencodex-compat";
type Assert<T extends true> = T;
export type OpenCodexSnapshotFitsClient = Assert<
  OpenCodexInventorySnapshot extends Parameters<typeof homeLocalFallback>[0] ? true : false
>;
export type OpenCodexEvidenceFitsClient = Assert<
  OpenCodexProtocolEvidence extends Parameters<typeof openCodexPairVerdict>[0] ? true : false
>;
