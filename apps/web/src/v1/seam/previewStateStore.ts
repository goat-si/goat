// Seam (P3-W tab frame): replaces v1 apps/web/src/previewStateStore.ts @916b5ccc1b2. The tab frame imports only the
// DesktopPreviewOverlay type (copied verbatim from v1 previewStateStore.ts:16-29); the store itself (preview sessions over
// the v1 RPC atom registry) arrives with P3-B, which replaces this seam. docs/PROVENANCE.md bridge table.
import type { DesktopPreviewColorScheme, DesktopPreviewFavicon, PreviewSessionSnapshot } from "@goat/contracts";

export interface DesktopPreviewOverlay {
  hasWebContents: boolean;
  navStatus: PreviewSessionSnapshot["navStatus"];
  canGoBack: boolean;
  canGoForward: boolean;
  loading: boolean;
  zoomFactor: number;
  pictureInPicture: boolean;
  colorScheme: DesktopPreviewColorScheme;
  audioMuted: boolean;
  audible: boolean;
  controller: "human" | "agent" | "none";
  favicon: DesktopPreviewFavicon | null;
}
