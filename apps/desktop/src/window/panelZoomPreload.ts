// The page's side of View > Zoom In, Zoom Out and Actual Size (window/appWindowLifecycle.ts requestAppZoom): the page may
// take the zoom for its right panel's Browser or Artifact tab (apps/web/src/ui-state/panelZoom.ts); anything else, a
// page without a listener or one whose listener throws included, zooms the window as before.
import type { MainWindowZoomDirection } from "./DesktopApplicationMenu.ts";

type IpcRendererLike = Pick<Electron.IpcRenderer, "on" | "send">;

export function panelZoomBridge(ipc: IpcRendererLike) {
  let listener: ((direction: MainWindowZoomDirection) => boolean) | null = null;
  ipc.on("goat2:zoom-request", (_event: Electron.IpcRendererEvent, direction: unknown) => {
    if (direction !== "in" && direction !== "out" && direction !== "reset") return;
    let taken = false;
    try {
      taken = listener?.(direction) === true;
    } catch {
      // A failing page listener leaves the zoom to the window.
    }
    if (!taken) ipc.send("goat2:zoom-window", direction);
  });
  return {
    onZoomRequest: (next: (direction: MainWindowZoomDirection) => boolean): (() => void) => {
      if (typeof next !== "function") return () => undefined;
      listener = next;
      return () => {
        if (listener === next) listener = null;
      };
    },
  };
}
