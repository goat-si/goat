// An agent tab's log collection: its limits, console text conversion and the collector on its debugger (I3b).
//
// The network record runs from attach. Console events do not: Runtime.enable is visible to page scripts, so it is sent
// only when logs() or analyze() asks for the console. V8 keeps the document's latest messages meanwhile and replays them
// before it answers Runtime.enable, so the first read still holds what the page logged earlier.
import type { AgentTab } from "./AutomationAgentTab.ts";
import { createNetworkIdleTracker } from "./AutomationNetworkIdle.ts";
import { createNetworkRecorder } from "./AutomationNetworkRecorder.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import { DEFAULT_LOGS_LIMITS, HTTP_METHODS, LOG_BUFFER, MASK_LOOKAHEAD, type LogEntry, type LogKind } from "./Observation.ts";

/** Requests remembered per tab to name a failed one (url, method) (bounded). */
const MAX_TRACKED_REQUESTS = 512;
const CONSOLE_KINDS: Readonly<Record<string, LogKind>> = {
  log: "console.log", info: "console.info", warning: "console.warn", warn: "console.warn", error: "console.error",
  debug: "console.debug", assert: "console.error", trace: "console.debug",
};

/** One agent tab's logs: a ring of LOG_BUFFER entries fed by its debugger (I3b). */
export interface LogCollector {
  readonly entries: LogEntry[];
  dropped: number;
  seq: number;
  /** The protocol time of the newest console event kept, so a replay after a reattach adds nothing twice. */
  consoleSeenAt: number;
  /** Set once a reader asked for the console; a reattached collector turns it on again by itself. */
  consoleWanted: boolean;
  /** Turns console events on (once) and waits, bounded, until the page's earlier messages are in. */
  enableConsole: () => Promise<void>;
  stop: () => void;
}

/** Longest logs() or analyze() waits for Runtime.enable (a renderer paused on a dialog answers late). */
const CONSOLE_ENABLE_TIMEOUT_MS = 2_000;

/**
 * Text kept per entry: what finalizeLogs reads before masking (its cap plus the mask lookahead), so a cut here never
 * splits a value the full text would have masked; a page cannot make the main process hold more (review P1 on
 * a2706b1). URLs longer than the logs URL cap are not kept (scrubLogUrl would drop them anyway).
 */
const MAX_STORED_TEXT = DEFAULT_LOGS_LIMITS.maxEntryChars + MASK_LOOKAHEAD;
const cut = (text: string) => (text.length > MAX_STORED_TEXT ? text.slice(0, MAX_STORED_TEXT) : text);

/** Console arguments as text: primitives only (objects are their CDP description, never expanded), each cut. */
function consoleText(params: unknown): string {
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

export function createLogCollectors(deps: {
  readonly tabs: Pick<AutomationTabSource, "cdp">;
  readonly now: () => number;
  readonly isDestroyed: () => boolean;
  /** The tab's main frame shows another document, or moved within it. */
  readonly onDocument: (runtimeTabId: string) => void;
}) {
  const { now } = deps;
  /** Collectors whose debugger detached, kept until the next start resumes them. */
  const pending = new Map<string, LogCollector>();

  /** Starts (or keeps) an agent tab's log collector on its debugger; otherwise why it could not. */
  const start = async (runtimeTabId: string, tab: AgentTab): Promise<true | "devtools_open" | "unavailable"> => {
    if (tab.logs) return true;
    const generation = tab.generation;
    const webContentsId = tab.webContentsId;
    const session = await deps.tabs.cdp(runtimeTabId);
    if (session === "devtools_open") return "devtools_open";
    // A guest replaced, the tab closed or the ports destroyed during the await: nothing is attached (review P2).
    if (session === null || session === "unavailable" || tab.closed || deps.isDestroyed() || tab.generation !== generation || tab.webContentsId !== webContentsId)
      return "unavailable";
    if (tab.logs) return true;
    // An earlier collector's entries go on after a detach.
    const earlier = pending.get(runtimeTabId);
    pending.delete(runtimeTabId);
    let enabling: Promise<void> | undefined;
    const collector: LogCollector = {
      entries: [...(earlier?.entries ?? [])],
      dropped: earlier?.dropped ?? 0,
      seq: earlier?.seq ?? 0,
      consoleSeenAt: earlier?.consoleSeenAt ?? 0,
      consoleWanted: earlier?.consoleWanted ?? false,
      enableConsole: () => {
        collector.consoleWanted = true;
        // A failed enable is asked again by the next reader.
        enabling ??= session.send("Runtime.enable", {}).then(() => undefined, () => { enabling = undefined; });
        let timer: ReturnType<typeof setTimeout> | undefined;
        const late = new Promise<void>((resolve) => { timer = setTimeout(resolve, CONSOLE_ENABLE_TIMEOUT_MS); });
        return Promise.race([enabling, late]).finally(() => clearTimeout(timer));
      },
      stop: () => undefined,
    };
    const requests = new Map<string, { url: string; method: string }>();
    const add = (kind: LogKind, text: string, timestamp: number, network?: LogEntry["network"]) => {
      collector.seq += 1;
      collector.entries.push({ seq: collector.seq, timestamp, kind, text, ...(network ? { network } : {}) });
      if (collector.entries.length > LOG_BUFFER) {
        collector.entries.shift();
        collector.dropped += 1;
      }
    };
    /** Keeps a console event with the time the page logged it: a replayed one is older than its arrival. */
    const addConsole = (kind: LogKind, text: string, loggedAt: unknown) => {
      if (typeof loggedAt !== "number" || !(loggedAt > 0)) return add(kind, text, now());
      if (loggedAt <= replayedUntil) return;
      collector.consoleSeenAt = Math.max(collector.consoleSeenAt, loggedAt);
      add(kind, text, Math.min(Math.ceil(loggedAt), now()));
    };
    /** What an earlier collector already kept; a reattached debugger replays it. */
    const replayedUntil = collector.consoleSeenAt;
    const recorder = tab.network ?? (tab.network = createNetworkRecorder());
    // Every start is a fresh tracker. Only a tab the agent opened is followed from its first request: a person's tab, a
    // popup and a collector that resumes after DevTools held the debugger may have requests open nobody saw.
    const idle = createNetworkIdleTracker(now(), tab.origin === "agent" && tab.isPopup !== true && earlier === undefined);
    tab.networkIdle = idle;
    const offEvent = session.onEvent((method, params) => {
      const p = (params ?? {}) as Record<string, unknown>;
      recorder.feed(method, p, now());
      idle.feed(method, p, now());
      if (method === "Runtime.consoleAPICalled") addConsole(CONSOLE_KINDS[String(p["type"])] ?? "console.log", consoleText(p), p["timestamp"]);
      else if (method === "Runtime.exceptionThrown") {
        const details = (p["exceptionDetails"] ?? {}) as { text?: string; exception?: { description?: string } };
        addConsole("exception", cut([cut(details.text ?? ""), cut(details.exception?.description ?? "")].filter(Boolean).join(" ")), p["timestamp"]);
      } else if (method === "Network.requestWillBeSent") {
        const request = (p["request"] ?? {}) as { url?: string; method?: string };
        if (typeof p["requestId"] === "string" && typeof request.url === "string" && request.url.length <= DEFAULT_LOGS_LIMITS.maxUrlChars) {
          requests.set(p["requestId"], { url: request.url, method: HTTP_METHODS.has((request.method ?? "GET").toUpperCase()) ? (request.method ?? "GET") : "OTHER" });
          if (requests.size > MAX_TRACKED_REQUESTS) requests.delete(requests.keys().next().value as string);
        }
      } else if (method === "Network.responseReceived") {
        const status = ((p["response"] ?? {}) as { status?: number }).status;
        const request = requests.get(String(p["requestId"]));
        if (request && typeof status === "number" && status >= 400) add("network_failed", `HTTP ${status}`, now(), { method: request.method, status, url: request.url });
      } else if (method === "Network.loadingFailed") {
        const request = requests.get(String(p["requestId"]));
        requests.delete(String(p["requestId"]));
        if (request && p["canceled"] !== true) add("network_failed", cut(String(p["errorText"] ?? "failed")), now(), { method: request.method, url: request.url });
      } else if (method === "Network.loadingFinished") requests.delete(String(p["requestId"]));
      else if (method === "Page.navigatedWithinDocument") deps.onDocument(runtimeTabId);
      else if (method === "Page.frameNavigated") {
        const frame = p["frame"] as { parentId?: unknown } | undefined;
        if (!frame || frame.parentId === undefined || frame.parentId === null || frame.parentId === "") deps.onDocument(runtimeTabId);
      }
    });
    const offDetach = session.onDetach(() => {
      // DevTools or a crash took the debugger: the next logs() starts a new collector; entries so far are kept.
      offEvent();
      offDetach();
      tab.logs = undefined;
      if (tab.networkIdle === idle) tab.networkIdle = undefined;
      pending.set(runtimeTabId, collector);
    });
    collector.stop = () => {
      offEvent();
      offDetach();
    };
    tab.logs = collector;
    if (collector.consoleWanted) void collector.enableConsole();
    void session.send("Page.enable", {}).catch(() => undefined);
    void session.send("Page.getFrameTree", {}).then((tree) => {
      const frame = (tree as { frameTree?: { frame?: { id?: unknown; url?: unknown } } } | null)?.frameTree?.frame;
      if (typeof frame?.id === "string" && typeof frame.url === "string") idle.seed({ id: frame.id, url: frame.url });
    }).catch(() => undefined);
    // No response-body buffers: logs() never reads bodies (review P2 on a2706b1).
    void session.send("Network.enable", { maxTotalBufferSize: 0, maxResourceBufferSize: 0, maxPostDataSize: 0 }).catch(() => undefined);
    return true;
  };
  return { start, pending };
}
