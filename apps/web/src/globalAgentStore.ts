// Seam (G20) for v1 apps/web/src/globalAgentStore.ts @916b5ccc1b2:
// GOAT 2 manages bots via HostState.bots rather than v1's globalAgentStore.
import type { EnvironmentId, ThreadId } from "@goat2/contracts";

export interface GlobalAgentRef {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}

export interface GlobalAgentStoreState {
  readonly ref: GlobalAgentRef | null;
}

const STATE: GlobalAgentStoreState = { ref: null };

export function useGlobalAgentStore<T>(selector: (state: GlobalAgentStoreState) => T): T {
  return selector(STATE);
}
