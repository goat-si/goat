/**
 * Pure structured crash classifier mirroring `crates/goat2-host-diagnostics/src/crash_class.rs`.
 * Zero Node or Electron runtime imports so it stays safe and tiny in the desktop boot chunk.
 */

export type DesktopCrashClass =
  | "process_oom"
  | "watchdog"
  | "v8_abort"
  | "v8_check"
  | "node_fatal"
  | "node_check"
  | "panic"
  | "signal"
  | "ipc_disconnect";

export type DesktopCrashCategory =
  | "oom"
  | "watchdog"
  | "panic"
  | "signal"
  | "ipc_disconnect"
  | "runtime_fatal";

export interface ProcessExitSignalInput {
  readonly reason?: string | null;
  readonly exitCode?: number | null;
  readonly signal?: number | null;
}

const FATAL_CRASH_SIGNALS = new Set([4, 5, 6, 7, 8, 10, 11]);
const FATAL_SIGNAL_NAMES = ["sigsegv", "sigabrt", "sigbus", "sigill", "sigfpe", "sigtrap"] as const;

export function crashCategoryOf(cls: DesktopCrashClass): DesktopCrashCategory {
  switch (cls) {
    case "process_oom":
      return "oom";
    case "watchdog":
      return "watchdog";
    case "panic":
      return "panic";
    case "signal":
      return "signal";
    case "ipc_disconnect":
      return "ipc_disconnect";
    case "v8_abort":
    case "v8_check":
    case "node_fatal":
    case "node_check":
      return "runtime_fatal";
  }
}

/**
 * Classifies an Electron `render-process-gone` / `child-process-gone` or child exit record.
 * Deliberately returns `null` for `"clean-exit"`, `"killed"`, and bare cancellation signals
 * (SIGKILL=9, SIGTERM=15, SIGINT=2, SIGHUP=1).
 */
export function classifyProcessExit(input: ProcessExitSignalInput): DesktopCrashClass | null {
  const reason = typeof input.reason === "string" ? input.reason.trim().toLowerCase() : "";
  if (reason.length > 0) {
    switch (reason) {
      case "oom":
      case "out-of-memory":
      case "out_of_memory":
        return "process_oom";
      case "unresponsive":
      case "watchdog":
      case "watchdog-timeout":
      case "watchdog_timeout":
        return "watchdog";
      case "ipc-disconnected":
      case "ipc_disconnected":
      case "ipc-channel-closed":
        return "ipc_disconnect";
      case "panic":
        return "panic";
      case "crashed":
      case "abnormal-exit":
      case "launch-failed":
      case "integrity-failure":
        return "signal";
      case "clean-exit":
      case "killed":
        return null;
      default:
        break;
    }
  }

  if (typeof input.signal === "number" && Number.isInteger(input.signal)) {
    return FATAL_CRASH_SIGNALS.has(input.signal) ? "signal" : null;
  }

  if (input.exitCode === 101) {
    return "panic";
  }

  return null;
}

function parseCrashClassToken(token: string): DesktopCrashClass | null {
  switch (token) {
    case "process_oom":
    case "watchdog":
    case "v8_abort":
    case "v8_check":
    case "node_fatal":
    case "node_check":
    case "panic":
    case "signal":
    case "ipc_disconnect":
      return token;
    default:
      return null;
  }
}

/**
 * Classifies free-form diagnostic text using the same anchored precedence as Rust `crash_class.rs`.
 */
export function classifyCrashText(text: string): DesktopCrashClass | null {
  const lower = text.toLowerCase();
  const classIdx = lower.indexOf("crashclass=");
  if (classIdx !== -1) {
    const token = lower.slice(classIdx + "crashclass=".length).split(/[\s,;)]/)[0] ?? "";
    const parsed = parseCrashClassToken(token);
    if (parsed !== null) return parsed;
  }
  const goneIdx = lower.indexOf("render process gone:");
  if (goneIdx !== -1) {
    const reason = lower.slice(goneIdx + "render process gone:".length).trimStart().split(/[\s,;]/)[0] ?? "";
    if (reason.length > 0) {
      return classifyProcessExit({ reason });
    }
  }
  if (
    lower.includes("javascript heap out of memory") ||
    lower.includes("reached heap limit") ||
    lower.includes("fatal process out of memory") ||
    lower.includes("fatal javascript out of memory") ||
    lower.includes("ineffective mark-compacts near heap limit")
  ) {
    return "process_oom";
  }
  if (
    lower.includes("watchdog timeout") ||
    lower.includes("watchdog kill") ||
    lower.includes("killed by watchdog") ||
    lower.includes("hang watchdog") ||
    lower.includes("event-loop stall watchdog") ||
    lower.includes("reason=unresponsive") ||
    lower.includes("render process gone: unresponsive")
  ) {
    return "watchdog";
  }
  if (text.includes("Check failed:") || text.includes("Debug check failed:")) {
    return "v8_check";
  }
  if (text.includes("# Fatal error in")) {
    return "v8_abort";
  }
  if (
    text.includes("# Assertion failed:") ||
    (text.includes("node[") && text.includes("Assertion `") && text.includes("failed"))
  ) {
    return "node_check";
  }
  if (text.includes("FATAL ERROR:")) {
    return "node_fatal";
  }
  if (
    (lower.includes("thread '") && lower.includes("panicked at ")) ||
    lower.includes("fatal runtime error:") ||
    lower.includes("panic: runtime error:")
  ) {
    return "panic";
  }
  if (
    lower.includes("segmentation fault") ||
    lower.includes("illegal instruction") ||
    lower.includes("abort trap") ||
    lower.includes("bus error") ||
    FATAL_SIGNAL_NAMES.some(
      (sig) =>
        lower.includes(`terminated by signal ${sig}`) ||
        lower.includes(`killed by signal ${sig}`) ||
        lower.includes(`fatal signal ${sig}`),
    )
  ) {
    return "signal";
  }
  if (
    lower.includes("err_ipc_channel_closed") ||
    lower.includes("ipc channel closed") ||
    lower.includes("ipc disconnected") ||
    lower.includes("messageport closed")
  ) {
    return "ipc_disconnect";
  }
  return null;
}

export interface DesktopCrashCounts {
  readonly total: number;
  readonly latest: DesktopCrashClass | null;
  readonly counts: Partial<Record<DesktopCrashClass, number>>;
}

export interface DesktopCrashRecorder {
  record(cls: DesktopCrashClass | null): void;
  summary(): DesktopCrashCounts;
}

export function createDesktopCrashRecorder(): DesktopCrashRecorder {
  const counts: Partial<Record<DesktopCrashClass, number>> = {};
  let total = 0;
  let latest: DesktopCrashClass | null = null;
  return {
    record(cls) {
      if (cls === null) return;
      counts[cls] = (counts[cls] ?? 0) + 1;
      total += 1;
      latest = cls;
    },
    summary() {
      return { total, latest, counts: { ...counts } };
    },
  };
}
