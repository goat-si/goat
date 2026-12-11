// Seam (updated for P3-B built-in browser): replaces v1 apps/web/src/browser/previewRuntime.ts @916b5cc.
// In GOAT 2 Desktop (Electron), window.goat2Desktop.preview hosts built-in Browser tabs (Goat2BrowserHost); in plain
// web mode without the desktop preview bridge, preview is unavailable and links fall back to the system browser.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat2/contracts";
import { readGoat2PreviewBridge } from "../components/preview/previewBridge";

export function isPreviewAvailableFor(_environmentId: EnvironmentId): boolean {
  return readGoat2PreviewBridge() !== null;
}

export function usePreviewAvailable(_environmentId: EnvironmentId | null): boolean {
  return readGoat2PreviewBridge() !== null;
}
