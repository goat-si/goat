// Seam (lane P3-F): replaces v1 apps/web/src/components/chat/OpenInPicker.logic.ts @916b5cc for the file viewer's
// `useFileOpenInTarget`. GOAT 2 has no "Open in editor" yet, so no file offers it (the viewer hides the action).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export function useFileOpenInTarget(
  _environmentId: EnvironmentId,
  _primaryEnvironmentId: EnvironmentId | null,
): boolean {
  return false;
}
