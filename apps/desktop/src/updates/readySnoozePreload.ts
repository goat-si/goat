import type { UpdateMenuNotice } from "./menuUpdateCheck.ts";
import type { ReadySnooze } from "./readySnooze.ts";
type IpcRendererLike = Pick<Electron.IpcRenderer, "invoke" | "on" | "removeListener">;

export function readySnoozeBridge(ipc: IpcRendererLike) {
  return {
    onUpdateMenu: (listener: (result: UpdateMenuNotice & { readonly deadline: number; acknowledge(stage: "claim" | "shown"): Promise<boolean> }) => void) => {
      const receive = (_event: Electron.IpcRendererEvent, { id, notice, deadline }: { id: number; notice: UpdateMenuNotice; deadline: number }) => {
        if (Date.now() >= deadline) return;
        listener({ ...notice, deadline, acknowledge: async (stage) => {
          const accepted = await ipc.invoke("goat2:update-menu-shown", id, stage);
          return accepted === true && (stage === "shown" || Date.now() < deadline);
        } });
      };
      ipc.on("goat2:update-menu", receive);
      return () => ipc.removeListener("goat2:update-menu", receive);
    },
    getUpdateReadySnooze: (): Promise<ReadySnooze | null> => ipc.invoke("goat2:update-ready-snooze-get"),
    snoozeUpdateReady: (version: string): Promise<ReadySnooze | null> => ipc.invoke("goat2:update-ready-snooze", version),
    onUpdateReadySnooze: (listener: (state: ReadySnooze | null) => void): (() => void) => {
      const handler = (_event: Electron.IpcRendererEvent, value: ReadySnooze | null) => listener(value);
      ipc.on("goat2:update-ready-snooze-state", handler);
      return () => ipc.removeListener("goat2:update-ready-snooze-state", handler);
    },
  };
}
