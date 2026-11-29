// GOAT v1 apps/desktop/src/preview/captureErrors.ts:1-38 @ 916b5ccc1b2, adapted: returns v1's encoded
// PreviewCaptureFailure (the plain object v1's Schema encoded for IPC) instead of the Schema class, and checks
// GOAT 2's CapturePageTimeoutError for v1's Cause.isTimeoutError. GOAT 2 addition: a refused redaction
// (PreviewCaptureRedactionError) answers "redaction-refused" (screenshots, and recordings since slice 2b).
import type { PreviewManagerError } from "./ManagerErrors.ts";
import type { PreviewCaptureFailureEncoded, PreviewCaptureFailureReason } from "./previewContracts.ts";

const isTimeoutError = (cause: unknown): boolean =>
  typeof cause === "object" && cause !== null && (cause as { _tag?: unknown })._tag === "TimeoutError";

/** Classify before Electron replaces a rejected IPC Error with its message. */
export function normalizeCaptureFailure(
  error: PreviewManagerError | Error,
  stage: PreviewCaptureFailureEncoded["stage"],
): PreviewCaptureFailureEncoded {
  let reason: PreviewCaptureFailureReason = "capture-failed";
  switch ((error as { _tag?: string })._tag) {
    case "PreviewTabNotFoundError":
    case "PreviewWebContentsNotFoundError":
    case "PreviewMainWindowClosedError":
      reason = "renderer-unavailable";
      break;
    case "PreviewWebviewNotInitializedError":
    case "PreviewRecordingCaptureUnavailableError":
      reason = "capture-unavailable";
      break;
    case "PreviewRecordingArmConflictError":
      reason = "recording-conflict";
      break;
    case "PreviewCaptureRedactionError":
      reason = "redaction-refused";
      break;
    case "PreviewOperationError": {
      const operationError = error as Extract<PreviewManagerError, { _tag: "PreviewOperationError" }>;
      if (operationError.operation === "captureScreenshot.capturePage") {
        stage = "capture-page";
        if (
          operationError.cause instanceof Error &&
          operationError.cause.message === "Current display surface not available for capture"
        ) {
          reason = "capture-unavailable";
        }
      }
      if (isTimeoutError(operationError.cause)) reason = "capture-timeout";
      break;
    }
  }
  return { _tag: "PreviewCaptureFailure", reason, stage };
}
