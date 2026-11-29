// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/v2ItemSupport.ts @916b5cc. No provider session details in GOAT 2: no fork from a response.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ThreadId } from "@goat/contracts";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Goat2ItemSupport = { readonly providerSession?: { readonly capabilities?: any } | undefined };
const NO_SUPPORT: Goat2ItemSupport = { providerSession: undefined };

export function useV2ItemSupport(_input: {
  readonly environmentId: EnvironmentId;
  readonly sourceThreadId: ThreadId;
  readonly sourceItemId: string;
}): Goat2ItemSupport {
  return NO_SUPPORT;
}
