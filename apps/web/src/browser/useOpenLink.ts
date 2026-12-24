// Seam (updated for P3-B built-in browser): replaces v1 apps/web/src/browser/useOpenLink.ts @916b5cc.
// Opens web links in GOAT 2's built-in desktop Browser tab when preference is "app" and desktop preview is active,
// falling back to the system browser otherwise.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { getClientSettings } from "../hooks/useSettings";
import { readLocalApi } from "../localApi";
import { canOpenLinksInApp, isWebUrl, resolveLinkTarget } from "./browserLinkTarget";
import { usePanelThreadRef } from "../rightPanel/panelThreadContext.ts";
import { openUrlInPreview } from "./openFileInPreview";

const NO_EVENT = { metaKey: false, ctrlKey: false } as const;

interface OpenLinkOptions {
  readonly event?: { readonly metaKey: boolean; readonly ctrlKey: boolean; readonly button?: number | undefined };
  readonly threadRef?: ScopedThreadRef | undefined;
}

/** Opens a link of this thread in the right panel around the caller (a Side Chat's is its main thread's). */
export function useOpenLink(threadRef: ScopedThreadRef | null | undefined): (
  url: string,
  options?: OpenLinkOptions,
) => Promise<void> {
  const panelRef = usePanelThreadRef(threadRef);
  return (url, options) => openLinkFor(panelRef, url, options);
}

/** useOpenLink's open, for code outside a component render (the document viewer's link reports). */
export async function openLinkFor(
  threadRef: ScopedThreadRef | null | undefined,
  url: string,
  options?: OpenLinkOptions,
): Promise<void> {
  const targetRef = options?.threadRef ?? threadRef;
  const target = resolveLinkTarget({
    url,
    event: options?.event ?? NO_EVENT,
    preference: getClientSettings().browserLinkTarget,
    canOpenInApp: canOpenLinksInApp(targetRef),
  });
  if (target === "app" && targetRef) {
    const result = await openUrlInPreview({ threadRef: targetRef, url });
    if (AsyncResult.isSuccess(result)) return;
  }
  const localApi = readLocalApi();
  if (localApi) {
    await localApi.shell.openExternal(url);
    return;
  }
  if (!isWebUrl(url)) return;
  window.open(url, "_blank", "noopener,noreferrer");
}
