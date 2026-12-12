import { mkdirSync } from "node:fs";

/**
 * Create the desktop data root before logs, Electron user data or the compile cache can create it
 * with the launcher's umask. The mode applies only to directories this call creates; an existing
 * data root is left for the host's ownership/write-bit rules.
 */
export function prepareDesktopDataDir(dataDir: string): void {
  mkdirSync(dataDir, { recursive: true, mode: 0o700 });
}
