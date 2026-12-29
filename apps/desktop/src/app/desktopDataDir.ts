import { mkdirSync, statSync } from "node:fs";
import { desktopText } from "../i18n/desktopText.ts";
import { dataDirProblemOf, type DataDirProblem } from "./dataDirBootstrap.ts";
import { isSensitiveCredentialPath } from "./sensitivePath.ts";

// Set private permissions before Chromium or logging can create the root with the launcher's umask.
// The host checks existing directories. Return startup errors so the app can still show a dialog.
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
