// Seam (lane F) for v1 apps/web/src/components/sidebar/usePaletteVisibility.ts @916b5ccc1b2: v1 hides the global agent's
// and bots' parent threads from its palette lists. GOAT 2's thread shells for v1 (seam state/entities useThreadShells)
// list none, so nothing is hidden and no thread is listed.
import { useThreadShells } from "../../state/entities";

export function usePaletteHiddenParentKeys(): ReadonlySet<string> {
  return new Set();
}

export function useProjectOpenThreadShells() {
  return useThreadShells();
}
