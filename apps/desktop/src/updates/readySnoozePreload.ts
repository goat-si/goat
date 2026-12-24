import type { ReadySnooze } from "./readySnooze.ts";
type IpcRendererLike = Pick<Electron.IpcRenderer, "invoke" | "on" | "removeListener">;

export function readySnoozeBridge(ipc: IpcRendererLike) {
  return {
    getUpdateReadySnooze: (): Promise<ReadySnooze | null> => ipc.invoke("goat2:update-ready-snooze-get"),
    snoozeUpdateReady: (version: string): Promise<ReadySnooze | null> => ipc.invoke("goat2:update-ready-snooze", version),
    onUpdateReadySnooze: (listener: (state: ReadySnooze | null) => void): (() => void) => {
      const handler = (_event: Electron.IpcRendererEvent, value: ReadySnooze | null) => listener(value);
      ipc.on("goat2:update-ready-snooze-state", handler);
      return () => ipc.removeListener("goat2:update-ready-snooze-state", handler);
    },
  };
}
