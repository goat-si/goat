// Browser and Artifact tabs can consume a zoom request before it reaches the window.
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
