import { useThreadShells } from "../../state/entities";

export function usePaletteHiddenParentKeys(): ReadonlySet<string> {
  return new Set();
}

export function useProjectOpenThreadShells() {
  return useThreadShells();
}
