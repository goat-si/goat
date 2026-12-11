// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): the types of v1 previewMiniPlayerStore.ts @916b5ccc1b2 that the
// lifted card layout reads (threadDetailsCardLayout -> chatCanvasLayout / previewMiniPlayerLayout). GOAT 2 has no preview
// mini player, so there is no store; the shapes are v1's (previewMiniPlayerStore.ts:5-30).
import type { DevicePlatform } from "@goat2/contracts";

export interface PreviewMiniPlayerPosition {
  readonly x: number;
  readonly y: number;
}
export interface PreviewMiniPlayerSize {
  readonly width: number;
  readonly height: number;
}
export type PreviewMiniPlayerSource =
  | { readonly kind: "browser"; readonly tabId: string }
  | { readonly kind: "device"; readonly hostId: string; readonly deviceId: string; readonly platform: DevicePlatform; readonly name: string };
export interface PreviewMiniPlayerState {
  readonly source: PreviewMiniPlayerSource;
  readonly position: PreviewMiniPlayerPosition | null;
  readonly width: number | null;
  readonly lastInteraction: "drag" | "resize";
}
