// An agent tab's log collection limits and console text conversion (I3b; split out of ./AutomationPorts.ts).
import { DEFAULT_LOGS_LIMITS, MASK_LOOKAHEAD, type LogEntry, type LogKind } from "./Observation.ts";

/** Requests remembered per tab to name a failed one (url, method) (bounded). */
export const MAX_TRACKED_REQUESTS = 512;
export const CONSOLE_KINDS: Readonly<Record<string, LogKind>> = {
  log: "console.log", info: "console.info", warning: "console.warn", warn: "console.warn", error: "console.error",
  debug: "console.debug", assert: "console.error", trace: "console.debug",
};

/** One agent tab's logs: a ring of LOG_BUFFER entries fed by its debugger (I3b). */
export interface LogCollector {
  readonly entries: LogEntry[];
  dropped: number;
  seq: number;
  stop: () => void;
}

/**
 * Text kept per entry: what finalizeLogs reads before masking (its cap plus the mask lookahead), so a cut here never
 * splits a value the full text would have masked; a page cannot make the main process hold more (review P1 on
 * a2706b1). URLs longer than the logs URL cap are not kept (scrubLogUrl would drop them anyway).
 */
const MAX_STORED_TEXT = DEFAULT_LOGS_LIMITS.maxEntryChars + MASK_LOOKAHEAD;
export const cut = (text: string) => (text.length > MAX_STORED_TEXT ? text.slice(0, MAX_STORED_TEXT) : text);

/** Console arguments as text: primitives only (objects are their CDP description, never expanded), each cut. */
export function consoleText(params: unknown): string {
  const args = (params as { args?: Array<{ type?: string; value?: unknown; description?: string }> })?.args ?? [];
  return cut(
    args
      .slice(0, 16)
      .map((arg) =>
        cut(
          arg.type === "string" || arg.type === "number" || arg.type === "boolean"
            ? String(arg.value)
            : typeof arg.description === "string"
              ? arg.description
              : (arg.type ?? ""),
        ),
      )
      .join(" "),
  );
}

export const LOG_TIMESTAMP_THRESHOLD_MS = 1_000_000_000_000;
