import { compactFrame, type StartupCrashRecord } from "./crash-log-model";

/** The device file holding the JavaScript errors that closed the app (Paths.document). */
export const FATAL_ERROR_LOG_FILE = "fatal-js-errors.json";
/** Same window as the expo-updates log the Diagnostics screen reads beside it. */
export const FATAL_ERROR_LOG_WINDOW_MS = 7 * 24 * 60 * 60 * 1000;
const MAX_RECORDS = 5;
const MAX_MESSAGE_CHARS = 1_000;
const MAX_STACK_CHARS = 6_000;

export interface FatalErrorLogFile {
  readonly read: () => string | null;
  readonly write: (text: string) => void;
}

export interface RecordedFatalError {
  readonly timestamp: number;
  readonly message: string;
  readonly stack: string;
}

/** React Native's ExceptionsManager: every fatal JavaScript error is reported through it. */
export interface ExceptionReporter {
  handleException: (error: unknown, isFatal: boolean) => void;
}

// "=", "&" and "#" at any percent-encoding depth: a pairing link nests URLs inside query values.
const EQUALS = "(?:=|%(?:25)*3D)";
const PARAM_END = "%(?:25)*(?:26|23)";
const CREDENTIAL_KEYS =
  "token|access_token|refresh_token|id_token|code|api_?key|key|secret|password|auth|pen|sig|signature";
const SECRET_PATTERNS: ReadonlyArray<readonly [RegExp, string]> = [
  // A wrapped hub pairing link: everything nested in it goes.
  [new RegExp("(\\bpairingUrl" + EQUALS + ")[^&\\s\"'\x60]+", "gi"), "$1***"],
  [
    new RegExp(
      "(\\b(?:" + CREDENTIAL_KEYS + ")" + EQUALS + ")(?:(?!" + PARAM_END + ")[^&#\\s\"'\x60])+",
      "gi",
    ),
    "$1***",
  ],
  [/\b(Bearer|Basic)\s+[\w.~+/=-]+/g, "$1 ***"],
];

/**
 * Masks pairing links, tokens, keys and bearer credentials an error message may quote from a URL or
 * header, including percent-encoded links nested in another link's query.
 */
export function redactFatalErrorText(text: string): string {
  return SECRET_PATTERNS.reduce((result, [pattern, mask]) => result.replace(pattern, mask), text);
}

function bounded(text: string, max: number): string {
  return text.length <= max ? text : `${text.slice(0, max)}… (${text.length - max} more characters)`;
}

function describe(error: unknown): { readonly message: string; readonly stack: string } {
  if (error instanceof Error) {
    return {
      message: `${error.name}: ${error.message}`,
      stack: typeof error.stack === "string" ? error.stack : "",
    };
  }
  try {
    return { message: String(error), stack: "" };
  } catch {
    return { message: "A value that is not an Error was thrown.", stack: "" };
  }
}

function isRecordedFatalError(value: unknown): value is RecordedFatalError {
  if (typeof value !== "object" || value === null) return false;
  const entry = value as Record<string, unknown>;
  return (
    typeof entry.timestamp === "number" &&
    typeof entry.message === "string" &&
    typeof entry.stack === "string"
  );
}

/** The recorded errors from the last seven days, oldest first; null when the log cannot be read. */
export function readRecordedFatalErrors(
  file: FatalErrorLogFile,
  now: number,
): ReadonlyArray<RecordedFatalError> | null {
  let parsed: unknown;
  try {
    const text = file.read();
    if (text === null) return [];
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  if (!Array.isArray(parsed)) return null;
  return parsed.filter(
    (entry): entry is RecordedFatalError =>
      isRecordedFatalError(entry) && now - entry.timestamp <= FATAL_ERROR_LOG_WINDOW_MS,
  );
}

/** Appends one bounded, redacted record and keeps the newest five. */
export function recordFatalError(file: FatalErrorLogFile, error: unknown, now: number): void {
  const { message, stack } = describe(error);
  const entry: RecordedFatalError = {
    timestamp: now,
    message: bounded(redactFatalErrorText(message), MAX_MESSAGE_CHARS),
    stack: bounded(redactFatalErrorText(stack), MAX_STACK_CHARS),
  };
  // A damaged log is replaced: the new record matters more than unreadable old ones.
  const next = [...(readRecordedFatalErrors(file, now) ?? []), entry].slice(-MAX_RECORDS);
  file.write(JSON.stringify(next));
}

/** Drops expired records from the device, so the log does not outlive its seven days. */
export function pruneRecordedFatalErrors(file: FatalErrorLogFile, now: number): void {
  const text = file.read();
  if (text === null) return;
  const kept = readRecordedFatalErrors(file, now);
  // An unreadable log stays as it is, so Diagnostics can say it could not be read.
  if (kept === null) return;
  const next = JSON.stringify(kept);
  if (next !== text) file.write(next);
}

/**
 * Release builds turn a fatal JavaScript error into an Objective-C exception (RCTFatal) whose
 * reason iOS no longer keeps in the crash report, and expo-updates logs only the ones raised during
 * launch. Both fatal paths meet in ExceptionsManager.handleException, looked up at call time: the
 * ErrorUtils global handler (an uncaught throw) and the renderer's onUncaughtError (a render or
 * effect error no boundary caught). This writes every fatal error to the device file first,
 * synchronously because the app aborts right after, then calls the method it replaced, so the app
 * reports and stops as before.
 */
export function installFatalErrorRecorder(
  reporter: ExceptionReporter,
  file: FatalErrorLogFile,
  now: () => number = Date.now,
): void {
  const previous = reporter.handleException;
  reporter.handleException = (error, isFatal) => {
    try {
      if (isFatal) recordFatalError(file, error, now());
    } catch (cause) {
      console.warn("[diagnostics] could not record a fatal JavaScript error", cause);
    } finally {
      // Whatever the recording did, the app reports and stops as it did before.
      previous.call(reporter, error, isFatal);
    }
  };
}

/** A crash row with its text redacted, for the screen and the copied report. */
export function redactCrashRecord(record: StartupCrashRecord): StartupCrashRecord {
  return {
    timestamp: record.timestamp,
    description: redactFatalErrorText(record.description),
    frames: record.frames.map(redactFatalErrorText),
    detail: redactFatalErrorText(record.detail),
  };
}

/** Recorded errors as Diagnostics crash rows, newest first. */
export function fatalErrorCrashRecords(
  entries: ReadonlyArray<RecordedFatalError>,
): ReadonlyArray<StartupCrashRecord> {
  return entries
    .map((entry) => ({
      timestamp: entry.timestamp,
      description: entry.message,
      frames: entry.stack
        .split("\n")
        .map((line) => line.trim())
        .filter((line) => line.startsWith("at "))
        .map(compactFrame),
      detail: `Description: ${entry.message}\n${entry.stack}`.trim(),
    }))
    .sort((left, right) => right.timestamp - left.timestamp);
}

