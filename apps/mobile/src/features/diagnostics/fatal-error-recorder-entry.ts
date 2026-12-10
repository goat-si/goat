// Loaded once by index.ts before App, so a fatal error raised while the app's modules load is recorded too.
import ExceptionsManager from "react-native/Libraries/Core/ExceptionsManager";

import { installFatalErrorRecorder, pruneRecordedFatalErrors } from "./fatal-error-log";
import { appFatalErrorLogFile } from "./fatal-error-log-file";

const file = appFatalErrorLogFile();
try {
  pruneRecordedFatalErrors(file, Date.now());
} catch (error) {
  console.warn("[diagnostics] could not prune the fatal error log", error);
}
installFatalErrorRecorder(ExceptionsManager, file);

