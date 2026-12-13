// The Files panel document viewer's preload bridge (security/docViewerIsolation.ts on the main side), bundled into
// preload.cjs and given only to a page main trusts (preload.cts spreads it into goat2Desktop with trustedDesktopApi).
type IpcRendererLike = Pick<Electron.IpcRenderer, "invoke" | "on" | "removeListener">;

export function docViewerBridge(ipcRenderer: IpcRendererLike) {
  return Object.freeze({
    open: (document: string): Promise<string | null> =>
      typeof document === "string" ? ipcRenderer.invoke("goat2:doc-viewer-open", document) : Promise.resolve(null),
    close: (url: string): Promise<void> => ipcRenderer.invoke("goat2:doc-viewer-close", String(url)),
    onEvent: (listener: (event: { url: string; message: unknown }) => void): (() => void) => {
      const wrapped = (_event: Electron.IpcRendererEvent, payload: unknown) => {
        if (typeof payload !== "object" || payload === null) return;
        const { url, message } = payload as { url?: unknown; message?: unknown };
        if (typeof url === "string") listener({ url, message });
      };
      ipcRenderer.on("goat2:doc-viewer-event", wrapped);
      return () => ipcRenderer.removeListener("goat2:doc-viewer-event", wrapped);
    },
  });
}
