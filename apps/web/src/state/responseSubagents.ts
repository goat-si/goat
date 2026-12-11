// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/responseSubagents.ts @916b5cc. GOAT 2 responses list no subagent threads yet.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef, ThreadId } from "@goat2/contracts";

export function readResponseSubagents(_ref: ScopedThreadRef, _itemId: string): ReadonlyArray<{ readonly threadId: ThreadId; readonly title: string }> {
  return [];
}
