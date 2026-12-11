// Seam (Wave 3-3): ported from v1 apps/web/src/components/preview/openTerminalLinkInPreview.ts @916b5cc.
// Routes HTTP(S) terminal links into GOAT 2's built-in desktop browser preview when available and preferred,
// falling back cleanly to the external browser otherwise (or when forceBrowser / non-web scheme).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat2/contracts";

import { isWebUrl, resolveBrowserLinkTargetPreference } from "../../browser/browserLinkTarget";
import { openUrlInPreview } from "../../browser/openFileInPreview";
import { isPreviewAvailableFor } from "../../browser/previewRuntime";
import { recordVisitForThread } from "../../../browserHistoryStore";

export interface OpenTerminalLinkInPreviewInput {
  readonly url: string;
  readonly threadRef: ScopedThreadRef;
  readonly openPreview?: unknown;
  readonly fallbackToBrowser: () => void;
  readonly forceBrowser: boolean;
}

export async function openTerminalLinkInPreview(
  input: OpenTerminalLinkInPreviewInput,
): Promise<void> {
  const supportsPreview =
    !input.forceBrowser &&
    isWebUrl(input.url) &&
    isPreviewAvailableFor(input.threadRef.environmentId) &&
    input.threadRef.threadId.length > 0 &&
    (await resolveBrowserLinkTargetPreference()) === "app";

  if (!supportsPreview) {
    input.fallbackToBrowser();
    return;
  }

  const result = await openUrlInPreview({
    threadRef: input.threadRef,
    url: input.url,
  });
  if (result._tag === "Failure") {
    input.fallbackToBrowser();
    return;
  }
  recordVisitForThread(input.threadRef, input.url);
}
