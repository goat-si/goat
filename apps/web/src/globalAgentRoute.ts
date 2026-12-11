// Seam (G20) for v1 apps/web/src/globalAgentRoute.ts @916b5ccc1b2:
// GOAT 2 routes bots separately from user threads; no legacy v1 global-agent thread ref.
import type { EnvironmentId, ThreadId } from "@goat2/contracts";

export function isGlobalAgentThread(
  _thread: { readonly environmentId: EnvironmentId; readonly id: ThreadId },
  _globalAgentRef: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | null,
): boolean {
  return false;
}
