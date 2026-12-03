// GOAT 1 previewSessions useDesktopSessionFrame contract @916b5ccc1b2.
import type { PreviewSessionFrameEvent } from "@goat/contracts";

/** A future host-backed implementation subscribes only while the session card is visible. */
export interface LivePictureSource {
  subscribe(environmentId: string, sessionId: string, onEvent: (event: PreviewSessionFrameEvent) => void): () => void;
}
