// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/state/terminalSessions.ts @916b5cc. No terminal sessions in GOAT 2 yet: no running terminal ids (v1's empty answer).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ThreadId } from "@goat/contracts";

const NONE: ReadonlyArray<string> = [];

export function useThreadRunningTerminalIds(_input: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
}): ReadonlyArray<string> {
  return NONE;
}
