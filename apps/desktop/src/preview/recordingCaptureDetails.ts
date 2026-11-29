// GOAT v1 apps/desktop/src/preview/recordingCaptureDetails.ts:1-10 @ 916b5ccc1b2, verbatim but for the import (the
// trigger name lives in previewContracts.ts, v1 @goat/contracts ipc.ts:1255).
import { DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER } from "./previewContracts.ts";

export const requestRecordingCaptureExpression = (tabId: string): string =>
  `globalThis[${JSON.stringify(DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER)}]?.(${JSON.stringify(tabId)}) === true`;

export const recordingFileExtension = (mimeType: string): string => {
  const subtype = mimeType.split(";", 1)[0]?.trim().toLowerCase().split("/")[1] ?? "";
  const extension = subtype.replace(/^x-/, "").replace(/[^a-z0-9]/g, "");
  return extension || "video";
};
