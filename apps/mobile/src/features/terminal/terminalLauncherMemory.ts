// Per-machine folders are session-only. All three launchers share the persisted last machine.
const folderByMachine = new Map<string, string>();

export function lastTerminalFolder(machineId: string): string | null {
  return folderByMachine.get(machineId) ?? null;
}

export function rememberTerminalLaunch(machineId: string, folder: string): void {
  folderByMachine.set(machineId, folder);
}

export function resetTerminalLauncherMemoryForTests(): void {
  folderByMachine.clear();
}
