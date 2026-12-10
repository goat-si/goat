export interface UpdatesLogEntryLike {
  readonly timestamp: number;
  readonly message: string;
  readonly code: string;
  readonly level: string;
}

export interface StartupCrashRecord {
  readonly timestamp: number;
  readonly description: string;
  readonly frames: ReadonlyArray<string>;
  readonly detail: string;
}

const FATAL_PREFIX = "ErrorRecovery fatal exception: ";
const DESCRIPTION_PREFIX = "Description: ";
const UNHANDLED_PREFIX = "Unhandled JS Exception: ";

export function parseStartupCrashRecords(
  entries: ReadonlyArray<UpdatesLogEntryLike>,
): ReadonlyArray<StartupCrashRecord> {
  const records: StartupCrashRecord[] = [];
  for (const entry of entries) {
    if (entry.code !== "JSRuntimeError" || !entry.message.startsWith(FATAL_PREFIX)) continue;
    const body = entry.message.slice(FATAL_PREFIX.length);
    const lines = body.split("\n");
    const descriptionLine = lines.find((line) => line.startsWith(DESCRIPTION_PREFIX));
    if (descriptionLine === undefined) continue;
    let description = descriptionLine.slice(DESCRIPTION_PREFIX.length).trim();
    if (description.startsWith(UNHANDLED_PREFIX)) {
      description = description.slice(UNHANDLED_PREFIX.length);
    }
    const frames = lines
      .map((line) => line.trim())
      .filter((line) => line.startsWith("at "))
      .map(compactFrame);
    records.push({ timestamp: entry.timestamp, description, frames, detail: body.trim() });
  }
  return records.sort((left, right) => right.timestamp - left.timestamp);
}

export function compactFrame(line: string): string {
  const match = /^at (.+?) \((.*)\)$/.exec(line);
  if (!match) return line.slice("at ".length);
  const [, name = "", location = ""] = match;
  const file = location.slice(location.lastIndexOf("/") + 1);
  return location === "<anonymous>" ? name : `${name} (${file})`;
}

const SAME_CRASH_WINDOW_MS = 60_000;

/**
 * Startup crashes from expo-updates and the fatal errors the app recorded itself, newest first. A
 * launch crash reaches both logs; the expo-updates record, which carries more detail, stays.
 */
export function mergeCrashRecords(
  startup: ReadonlyArray<StartupCrashRecord>,
  recorded: ReadonlyArray<StartupCrashRecord>,
): ReadonlyArray<StartupCrashRecord> {
  const unique = recorded.filter(
    (record) =>
      !startup.some(
        (known) =>
          Math.abs(known.timestamp - record.timestamp) <= SAME_CRASH_WINDOW_MS &&
          (record.description === known.description ||
            record.description.endsWith(`: ${known.description}`)),
      ),
  );
  return [...startup, ...unique].sort((left, right) => right.timestamp - left.timestamp);
}

export function formatStartupCrashReport(
  records: ReadonlyArray<StartupCrashRecord>,
  app: { readonly version: string; readonly build: string },
): string {
  const header = `GOAT ${app.version} (${app.build})`;
  if (records.length === 0) return `${header}\nNo startup crashes recorded.`;
  return [
    header,
    ...records.map(
      (record) => `\n--- ${new Date(record.timestamp).toISOString()} ---\n${record.detail}`,
    ),
  ].join("\n");
}
