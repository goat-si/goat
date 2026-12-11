/**
 * The terminal launcher's memory for this app session: the machine a terminal was last opened on and the folder used
 * on each machine. Recency across launches also comes from the machines' own thread activity, so a fresh app start
 * still pins the machines in use.
 */
let lastMachineId: string | null = null;
const folderByMachine = new Map<string, string>();

export function lastTerminalMachineId(): string | null {
  return lastMachineId;
}

export function lastTerminalFolder(machineId: string): string | null {
  return folderByMachine.get(machineId) ?? null;
}

export function rememberTerminalLaunch(machineId: string, folder: string): void {
  lastMachineId = machineId;
  folderByMachine.set(machineId, folder);
}

export function resetTerminalLauncherMemoryForTests(): void {
  lastMachineId = null;
  folderByMachine.clear();
}

