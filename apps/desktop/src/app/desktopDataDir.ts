import { mkdirSync, statSync } from "node:fs";

/**
 * Create the desktop data root before logs, Electron user data or the compile cache can create it
 * with the launcher's umask. The mode applies only to directories this call creates; an existing
 * data root is left for the host's ownership/write-bit rules.
 */
export function prepareDesktopDataDir(dataDir: string): void {
  try {
    // Windows drive roots exist but cannot be created even recursively; an existing directory is
    // already prepared, so never ask the filesystem to create it again.
    if (statSync(dataDir).isDirectory()) return;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
  mkdirSync(dataDir, { recursive: true, mode: 0o700 });
}
