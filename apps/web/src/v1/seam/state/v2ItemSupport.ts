// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/v2ItemSupport.ts @916b5cc. No provider session details in GOAT 2: no fork from a response.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ThreadId } from "@goat/contracts";

// P3-R 2b: the lifted V2ItemInspector also reads checkpoint / contextHandoff / contextTransfer, so the seam answers with
// v1's own empty support (client-runtime state/itemSupport.ts EMPTY_V2_ITEM_SUPPORT, lifted verbatim).
import { EMPTY_V2_ITEM_SUPPORT, type V2ItemSupport } from "../../packages/client-runtime/src/state/itemSupport";
type Goat2ItemSupport = V2ItemSupport;
const NO_SUPPORT: Goat2ItemSupport = EMPTY_V2_ITEM_SUPPORT;

export function useV2ItemSupport(_input: {
  readonly environmentId: EnvironmentId;
  readonly sourceThreadId: ThreadId;
  readonly sourceItemId: string;
}): Goat2ItemSupport {
  return NO_SUPPORT;
}
