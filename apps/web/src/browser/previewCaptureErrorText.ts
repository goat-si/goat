// The fixed messages of a failed preview capture (contracts PreviewCaptureFailure and the desktop's "redaction-refused",
// components/preview/previewBridge.ts) in the interface language, chosen by reason and stage.
import "../i18n/groups/surfaceView.ts";
import { webT } from "../i18n/index.ts";

/** The message for a PreviewCaptureFailure, or null for any other error. */
export function previewCaptureErrorText(error: unknown): string | null {
  if (!(error instanceof Error) || error.name !== "PreviewCaptureFailure") return null;
  const { reason, stage } = error as Error & { readonly reason?: unknown; readonly stage?: unknown };
  if (typeof reason !== "string" || typeof stage !== "string") return null;
  switch (reason) {
    case "redaction-refused":
      return webT(stage === "recording-start" ? "surfaceView.recordingRedaction" : "surfaceView.screenshotRedaction");
    case "renderer-unavailable":
      return webT("surfaceView.captureRenderer");
    case "capture-unavailable":
      return webT("surfaceView.captureSurface");
    case "capture-timeout":
      return webT("surfaceView.captureTimeout", { stage });
    case "recording-conflict":
      return webT("surfaceView.captureConflict");
    default:
      return webT("surfaceView.captureFailed", { stage });
  }
}
