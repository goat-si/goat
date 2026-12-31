// What the host may ask of an attached tab, and which of the tab's events it gets back.
// The broker checks the same list of names (crates/goat2-host-screen/src/chrome_bridge/broker_allowlist.rs).

import attachedCdpMethods from "@goat2/browser-core/shared/attachedCdpMethods.json" with { type: "json" };
import type { AttachedTabRuntime, TabDebuggerState } from "./debuggerPolicy.ts";
import { isRecord } from "./protocol.ts";
import { classifySensitivePageUrl } from "./sensitiveSurface.ts";

const ALLOWED_METHODS: ReadonlySet<string> = new Set(attachedCdpMethods);

/** A drag carrying files or a URI list drops local files or links on the page (the desktop's lease schema refuses both). */
function dragCarriesFilesOrLinks(params?: Record<string, unknown>): boolean {
  const data = params?.["data"];
  if (!data || typeof data !== "object") return false;
  const record = data as { readonly files?: unknown; readonly items?: unknown };
  if (record.files !== undefined) return true;
  return (
    Array.isArray(record.items) &&
    record.items.some((item: unknown) => {
      const mime = item && typeof item === "object" ? (item as { readonly mimeType?: unknown }).mimeType : undefined;
      return typeof mime === "string" && mime.toLowerCase() === "text/uri-list";
    })
  );
}

/** Whether the host may send this command. Anything not on the list is refused, also methods Chrome adds later. */
export function isAllowedCdpMethod(method: string, params?: Record<string, unknown>): boolean {
  if (!ALLOWED_METHODS.has(method)) return false;
  switch (method) {
    case "Page.createIsolatedWorld":
      // Chrome reads the misspelled name, and later versions may read the other.
      return params?.["grantUniveralAccess"] !== true && params?.["grantUniversalAccess"] !== true;
    case "Input.dispatchDragEvent":
      return !dragCarriesFilesOrLinks(params);
    case "Network.enable":
      return params?.["enableDurableMessages"] !== true;
    default:
      return true;
  }
}

/** Holds a tab's live frames back while its address is that of a payment or authorization page. */
export function trackFrameHold(runtime: AttachedTabRuntime, sessionId: string | undefined, method: string, params: Record<string, unknown>): void {
  if (sessionId !== undefined) return;
  const frame = method === "Page.frameNavigated" && isRecord(params["frame"]) && params["frame"]["parentId"] === undefined ? params["frame"] : null;
  const isSamePage = method === "Page.navigatedWithinDocument" && params["frameId"] === runtime.mainFrameId;
  const url = frame ? frame["url"] : isSamePage ? params["url"] : undefined;
  if (typeof url === "string") runtime.holdsLiveFrames = classifySensitivePageUrl(url) !== null;
}

/** A live frame shows whatever the person does, so none leaves once they have the tab. Log entries hold unmasked text. */
export function mayForwardEvent(method: string, runtime: AttachedTabRuntime | undefined, state: TabDebuggerState): boolean {
  if (method === "Log.entryAdded") return false;
  return method !== "Page.screencastFrame" || (runtime !== undefined && state === "attached" && !runtime.holdsLiveFrames);
}
