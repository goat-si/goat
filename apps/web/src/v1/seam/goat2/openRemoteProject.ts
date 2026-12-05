import { EnvironmentId, ProjectId } from "@goat/contracts";
import { scopeProjectRef } from "@goat/client-runtime/environment";
import type { MachineNewThreadOptions, MachineRef } from "@goat2/contracts-rs";
import { setRemoteNewThreadOptions, targetNewThread, targetNewThreadMachine } from "./newThreadDraft";
import { currentPalettePort } from "./palette/palettePort";

export function openRemoteProject(machine: MachineRef, projectId: string, options: MachineNewThreadOptions): void {
  targetNewThreadMachine(machine);
  setRemoteNewThreadOptions(machine, options.projects, options.providers, options.worktreeProjectIds);
  targetNewThread(scopeProjectRef(EnvironmentId.make(machine.nodeId), ProjectId.make(projectId)), null, true);
  currentPalettePort()?.openNewThread();
}
