import type { AutoStageState } from "./autoStage.ts";

export function autoStageBridge(ipc: Pick<Electron.IpcRenderer, "invoke">) {
  return {
    getAutoStage: (): Promise<AutoStageState> => ipc.invoke("goat2:auto-stage-get"),
    setAutoStage: (enabled: boolean): Promise<AutoStageState> => ipc.invoke("goat2:auto-stage-set", enabled),
  };
}
