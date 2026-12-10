// Loaded by index.ts before App, so a fatal error raised while the app's modules load is recorded too.
import { installAppFatalErrorRecorder } from "./fatal-error-log-file";

installAppFatalErrorRecorder();

