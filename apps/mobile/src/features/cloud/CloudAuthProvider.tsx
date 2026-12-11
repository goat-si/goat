import { setManagedRelaySession } from "@goat2/client-runtime/relay";
import type { ReactNode } from "react";

import { appAtomRegistry } from "../../state/atom-registry";
import { releaseAgentAwarenessRelayTokenProvider } from "../agent-awareness/remoteRegistration";

export function installCloudAccountService(): () => void {
  // GOAT Connect is not shipped on mobile; detach any in-memory relay session at startup.
  releaseAgentAwarenessRelayTokenProvider();
  setManagedRelaySession(appAtomRegistry, null);
  return () => {};
}

// Clear any in-memory session at module load so no relay token can be read before install runs.
releaseAgentAwarenessRelayTokenProvider();
setManagedRelaySession(appAtomRegistry, null);

export function CloudAuthProvider(props: { readonly children: ReactNode }) {
  return props.children;
}
