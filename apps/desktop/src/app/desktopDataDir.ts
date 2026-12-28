import { mkdirSync, statSync } from "node:fs";
import { desktopText } from "../i18n/desktopText.ts";
import { dataDirProblemOf, type DataDirProblem } from "./dataDirBootstrap.ts";
import { isSensitiveCredentialPath } from "./sensitivePath.ts";

/**
 * Create the desktop data root before logs, Electron user data or the compile cache can create it
 * with the launcher's umask. The mode applies only to directories this call creates; an existing
 * data root is left for the host's ownership/write-bit rules.
 *
 * Null when the folder is there, else why it is not. main.ts calls this while it is evaluated, where a throw would stop it
 * before it can show the startup error, so it never throws. A refused path is not created, and its problem does not name it.
 */
export function prepareDesktopDataDir(dataDir: string): DataDirProblem | null {
  if (isSensitiveCredentialPath(dataDir)) {
    return { kind: "refused", path: null, code: null, message: desktopText("dataDirRefusedHelp") };
  }
  try {
    // Windows drive roots exist but cannot be created even recursively; an existing directory is
    // already prepared, so never ask the filesystem to create it again.
    if (statSync(dataDir).isDirectory()) return null;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") return dataDirProblemOf(error, dataDir);
  }
  try {
    mkdirSync(dataDir, { recursive: true, mode: 0o700 });
    return null;
  } catch (error) {
    return dataDirProblemOf(error, dataDir);
  }
}
