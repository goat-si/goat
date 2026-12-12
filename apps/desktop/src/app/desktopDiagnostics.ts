// Help › Copy Diagnostics (#5631): what a first-day bug report needs, and nothing secret. Versions, the build, the
// operating system, the host's state and the redacted tail of desktop.log, all passed through
// @goat2/secret-redaction's diagnostic profile; pairing links (whose ?pen= value is a bearer secret) are removed too,
// the home folder shows as ~, and the host endpoint (its token) is never read.
import { redactDiagnosticText } from "@goat2/secret-redaction";
import { closeSync, openSync, readdirSync, readSync, statSync } from "node:fs";

export interface DesktopDiagnosticsInput {
  readonly displayName: string;
  readonly versionLabel: string;
  readonly channel: string;
  readonly commit: string;
  readonly platform: string;
  readonly osRelease: string;
  readonly arch: string;
  readonly versions: { readonly electron?: string | undefined; readonly chrome?: string | undefined; readonly node?: string | undefined };
  readonly dataDir: string;
  readonly homeDir: string;
  readonly hostPhase: string;
  readonly hostLastError: string | null;
  readonly endpointStatus: string;
  readonly crashReports: number | null;
  readonly logTail: string | null;
}

const PAIRING_LINK = /\b[a-z][a-z0-9+.-]*:\/\/pair\?\S*/gi;
const PEN_PARAM = /([?&]pen=)[^&\s"']+/gi;
// What may follow the home folder for it to be the whole folder: a separator, a delimiter or the end.
const HOME_END = String.raw`(?=$|[\s\\/"':;,()[\]{}<>])`;

/** The home folder as ~ in every spelling a log may hold (as is, JSON-escaped, with forward slashes), whole folder names
 * only: home /home/al leaves /home/alice alone. */
function maskHome(text: string, homeDir: string): string {
  const spellings = [...new Set([homeDir, homeDir.replaceAll("\\", "\\\\"), homeDir.replaceAll("\\", "/")])]
    .sort((a, b) => b.length - a.length)
    .map((spelling) => spelling.replace(/[\\^$.*+?()[\]{}|]/g, "\\$&"));
  return text.replace(new RegExp("(?:" + spellings.join("|") + ")" + HOME_END, "g"), "~");
}

/** Removes what must never leave the machine in a report: secrets, pairing links, the home folder's name. */
export function redactForDiagnostics(text: string, homeDir: string): string {
  let out = text.replace(PAIRING_LINK, "[pairing link removed]").replace(PEN_PARAM, "$1[removed]");
  out = redactDiagnosticText(out);
  if (homeDir.length > 1) out = maskHome(out, homeDir);
  return out;
}

export function buildDesktopDiagnostics(input: DesktopDiagnosticsInput): string {
  const lines = [
    input.displayName + " " + input.versionLabel + " (" + input.channel + ", " + input.commit + ")",
    "OS: " + input.platform + " " + input.osRelease + " " + input.arch,
    "Electron " + (input.versions.electron ?? "?") + ", Chrome " + (input.versions.chrome ?? "?") + ", Node " + (input.versions.node ?? "?"),
    "Data folder: " + input.dataDir,
    "Host: " + input.hostPhase + (input.hostLastError ? " (" + input.hostLastError + ")" : ""),
    "Host endpoint: " + input.endpointStatus,
    "Crash reports: " + (input.crashReports === null ? "unknown" : String(input.crashReports)),
    "",
    "desktop.log (last lines):",
    input.logTail ?? "(not readable)",
  ];
  return redactForDiagnostics(lines.join("\n"), input.homeDir);
}

/** The last lines of a log file, reading at most maxBytes from its end; null when it cannot be read. */
export function readLogTail(
  read: (start: number, length: number) => string | null,
  size: number | null,
  limits: { readonly maxBytes: number; readonly maxLines: number } = { maxBytes: 64 * 1024, maxLines: 40 },
): string | null {
  if (size === null) return null;
  const start = Math.max(0, size - limits.maxBytes);
  const text = read(start, size - start);
  if (text === null) return null;
  const lines = text.split("\n");
  if (start > 0) lines.shift(); // the first line read from the middle of the file is partial
  while (lines.length > 0 && lines.at(-1) === "") lines.pop();
  return lines.slice(-limits.maxLines).join("\n");
}

/** readLogTail over a file on disk (null when it is missing or unreadable). */
export function readLogFileTail(path: string): string | null {
  let size: number | null;
  try {
    size = statSync(path).size;
  } catch {
    size = null;
  }
  return readLogTail((start, length) => {
    try {
      const fd = openSync(path, "r");
      try {
        const buffer = Buffer.alloc(length);
        const read = readSync(fd, buffer, 0, length, start);
        return buffer.subarray(0, read).toString("utf8");
      } finally {
        closeSync(fd);
      }
    } catch {
      return null;
    }
  }, size);
}

/** Minidumps in the crash folder and its Crashpad subfolders (completed, pending, new); null when it cannot be read. */
export function countCrashReports(dir: string): number | null {
  try {
    return readdirSync(dir, { recursive: true, encoding: "utf8" }).filter((name) => name.endsWith(".dmp")).length;
  } catch {
    return null;
  }
}
