import { File, Paths } from "expo-file-system";

import { FATAL_ERROR_LOG_FILE, type FatalErrorLogFile } from "./fatal-error-log";

/**
 * The app's fatal error log, in the cache folder (never backed up), read and written synchronously:
 * the fatal handler cannot await, and expo-file-system's write() only queues the write.
 */
export function appFatalErrorLogFile(): FatalErrorLogFile {
  const file = () => new File(Paths.cache, FATAL_ERROR_LOG_FILE);
  return {
    read: () => {
      const log = file();
      return log.exists ? log.textSync() : null;
    },
    write: (text) => file().writeSync(text),
  };
}

