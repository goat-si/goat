// Seam for v1 apps/web/src/localApi.ts (goat 916b5ccc1b2): the browser branch of v1 createBrowserLocalApi
// (localApi.ts:15-40). GOAT 2 (Dev) opens links in the system browser through the Electron window-open handler.
import { isWebUrl } from "../browser/webUrl";
import { showContextMenuFallback } from "../contextMenuFallback";
import { showV1ContextMenu } from "./v1ContextMenu";

export interface Goat2LocalApi {
  readonly dialogs: {
    readonly confirm: (message: string, options?: { readonly variant?: "destructive" }) => Promise<boolean>;
  };
  readonly shell: { readonly openExternal: (url: string) => Promise<void> };
  readonly contextMenu: { readonly show: typeof showContextMenuFallback };
}

const api: Goat2LocalApi = {
  // v1's fallback menu, drawn inside the v1 portal root so v1's styles apply (v1ContextMenu.ts).
  contextMenu: { show: showV1ContextMenu },
  dialogs: {
    confirm: async (message) => window.confirm(message),
  },
  shell: {
    openExternal: async (url) => {
      if (!isWebUrl(url)) throw new Error("Unable to open link.");
      window.open(url, "_blank", "noopener,noreferrer");
    },
  },
};

export function ensureLocalApi(): Goat2LocalApi {
  return api;
}

/** wp7 (markdown links): GOAT 2 opens system-browser links with window.open (the Dev app hands them to the OS). */
export function readLocalApi(): Goat2LocalApi | undefined {
  return typeof window === "undefined" ? undefined : api;
}
