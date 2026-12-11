import type { ScopedThreadRef } from "@goat2/contracts";

import { previewRuntimeTabId } from "../../../browser/previewRuntimeTabId";

/** Stable desktop guest id shared by the eager right panel and lazy browser host. */
export function goat2RuntimeTabId(threadRef: ScopedThreadRef, tabId: string): string {
  return previewRuntimeTabId(threadRef, null, tabId);
}
