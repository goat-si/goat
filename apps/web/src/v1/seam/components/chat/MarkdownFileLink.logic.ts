// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/MarkdownFileLink.logic.ts @916b5cc. GOAT 2 has no file shell actions (open in editor, reveal) yet.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export function canUseMarkdownFileShellActions(_environmentId: EnvironmentId | null, _remoteOpenMode: string, _isRemoteOpenResolved: boolean): boolean {
  return false;
}
