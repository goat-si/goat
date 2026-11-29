// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/fileContextMenu.ts @916b5cc. No native file context menu in GOAT 2.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export function useFileContextMenuHandler(_environmentId: EnvironmentId | null) {
  return (_target: unknown, _event?: { clientX: number; clientY: number }) => {};
}
