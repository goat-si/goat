// Moved to @goat2/client (Cut 3E): preview-viewport; v1 callers keep this path.
export * from "@goat2/client/preview-viewport";

import type { PreviewAutomationResizeInput, PreviewViewportSetting } from "@goat2/contracts";
import { resolvePreviewViewport as resolveClientPreviewViewport } from "@goat2/client/preview-viewport";

/** v1 callers keep the contract types; the assignment checks the client function accepts and returns them. */
export const resolvePreviewViewport: (input: PreviewAutomationResizeInput) => PreviewViewportSetting =
  resolveClientPreviewViewport;

