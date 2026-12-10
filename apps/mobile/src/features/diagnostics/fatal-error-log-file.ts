import { File, Paths } from "expo-file-system";

import {
  FATAL_ERROR_LOG_FILE,
  installFatalErrorRecorder,
  type ErrorUtilsLike,
  type FatalErrorLogFile,
} from "./fatal-error-log";

/** The app's fatal error log, read and written synchronously: the fatal handler cannot await. */
export function appFatalErrorLogFile(): FatalErrorLogFile {
  const file = () => new File(Paths.document, FATAL_ERROR_LOG_FILE);
  return {
    read: () => {
      const log = file();
      return log.exists ? log.textSync() : null;
    },
    write: (text) => file().write(text),
  };
}

let installed = false;

/** Records every fatal JavaScript error for Settings > Diagnostics; call once at startup. */
export function installAppFatalErrorRecorder(): void {
  const errorUtils = (globalThis as { ErrorUtils?: ErrorUtilsLike }).ErrorUtils;
  if (installed || errorUtils === undefined) return;
  installed = true;
  installFatalErrorRecorder(errorUtils, appFatalErrorLogFile());
}

