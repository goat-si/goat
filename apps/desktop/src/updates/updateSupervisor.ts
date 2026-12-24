import { constants } from "node:fs";
import { dirname, join } from "node:path";
import { rawFs } from "./rawFs.ts";

/** The helper is shipped next to goat2-host inside the running app's Resources/bin. */
export async function findUpdateSupervisor(execPath: string): Promise<string | null> {
  const path = join(dirname(execPath), "..", "Resources", "bin", "goat2-update-supervisor");
  try {
    const stat = await rawFs.lstat(path);
    if (!stat.isFile() || (stat.mode & 0o022) !== 0) return null;
    await rawFs.access(path, constants.X_OK);
    return path;
  } catch { return null; }
}
