// Defer Runtime.enable until someone asks for console logs because pages can detect it.
// V8 replays recent messages before the command returns.
import type { AgentTab } from "./AutomationAgentTab.ts";
import { createNetworkIdleTracker } from "./AutomationNetworkIdle.ts";
import { createNetworkRecorder } from "./AutomationNetworkRecorder.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import { DEFAULT_LOGS_LIMITS, HTTP_METHODS, LOG_BUFFER, MASK_LOOKAHEAD, type LogEntry, type LogKind } from "./Observation.ts";

const MAX_TRACKED_REQUESTS = 512;
const CONSOLE_KINDS: Readonly<Record<string, LogKind>> = {
  log: "console.log", info: "console.info", warning: "console.warn", warn: "console.warn", error: "console.error",
  debug: "console.debug", assert: "console.error", trace: "console.debug",
};

export interface LogCollector {
  readonly entries: LogEntry[];
  dropped: number;
  seq: number;
  /** The protocol time of the newest console event kept, so a replay after a reattach adds nothing twice. */
  consoleSeenAt: number;
  /** Set once a reader asked for the console; a reattached collector turns it on again by itself. */
  consoleWanted: boolean;
  /** The site the console was last read on, "null" for a page that has none. */
  origin: string;
  enableConsole: () => Promise<void>;
  stop: () => void;
}

/** Longest logs() or analyze() waits for Runtime.enable (a renderer paused on a dialog answers late). */
const CONSOLE_ENABLE_TIMEOUT_MS = 2_000;

// Keep enough lookahead for masking to catch secrets that cross the entry limit.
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

/** The address of the page's main frame, or undefined for a frame inside it. */
function mainFrameUrl(value: unknown): string | undefined {
  const frame = value as { parentId?: unknown; url?: unknown } | undefined;
  return frame?.parentId ? undefined : String(frame?.url);
}

/** Turns the console of one debugger session on for a reader, and off when the tab shows another site, which would see it too. */
function createConsoleSwitch(session: { send(method: string, params: object): Promise<unknown> }, collector: LogCollector) {
  let enabling: Promise<void> | undefined;
  let leaving: Promise<unknown> | undefined;
  let replayedUntil = collector.consoleSeenAt;
  let isStopped = false;
  // On only after off: then V8 repeats all the page logged, and what arrived before is known.
  const turnOn = async (): Promise<void> => {
    await leaving;
    if (!collector.consoleWanted) return;
    replayedUntil = collector.consoleSeenAt;
    await session.send("Runtime.enable", {});
  };
  const read = async (isAwaited: () => boolean) => {
    // Twice, because the tab may go to another site meanwhile, and the reader wants what that page logged.
    for (let tries = 0; !isStopped && (tries === 0 || (tries < 2 && isAwaited())); tries += 1) {
      collector.consoleWanted = true;
      const asked = (enabling ??= turnOn());
      // A failed enable is asked again by the next reader.
      await asked.catch(() => { if (enabling === asked) enabling = undefined; });
      if (collector.consoleWanted) return;
    }
  };
  const enable = () => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let isAwaited = true;
    const late = new Promise<void>((resolve) => { timer = setTimeout(resolve, CONSOLE_ENABLE_TIMEOUT_MS); });
    return Promise.race([read(() => isAwaited), late]).finally(() => { isAwaited = false; clearTimeout(timer); });
  };
  const turnOff = () => {
    collector.consoleWanted = false;
    if (enabling) leaving = session.send("Runtime.disable", {}).catch(() => undefined);
    enabling = undefined;
  };
  /** For good, also for a reader who still waits. */
  const stop = () => { isStopped = true; turnOff(); };
  const originOf = (url: string) => (URL.canParse(url) ? new URL(url).origin : "null");
  const showsPage = (url: string) => {
    const origin = originOf(url);
    const isSameSite = origin !== "null" && origin === collector.origin;
    collector.origin = origin;
    if (!collector.consoleWanted) return;
    if (isSameSite) void read(() => false);
    else turnOff();
  };
  /** The page a session begins with. A reader who was faster asked about this one. */
  const startsAt = (url: string) => {
    if (enabling) collector.origin = originOf(url);
    else showsPage(url);
  };
  return { enable, stop, showsPage, startsAt, isReplay: (loggedAt: number) => loggedAt <= replayedUntil };
}

export const LOG_TIMESTAMP_THRESHOLD_MS = 1_000_000_000_000;

export function createLogCollectors(deps: {
  readonly tabs: Pick<AutomationTabSource, "cdp">;
  readonly now: () => number;
  readonly isDestroyed: () => boolean;
  readonly onDocument: (runtimeTabId: string) => void;
}) {
  const { now } = deps;
  /** Collectors whose debugger detached, kept until the next start resumes them. */
  const pending = new Map<string, LogCollector>();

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
    const earlier = pending.get(runtimeTabId);
    pending.delete(runtimeTabId);
    const collector: LogCollector = {
      entries: [...(earlier?.entries ?? [])],
      dropped: earlier?.dropped ?? 0,
      seq: earlier?.seq ?? 0,
      consoleSeenAt: earlier?.consoleSeenAt ?? 0,
      consoleWanted: earlier?.consoleWanted ?? false,
      origin: earlier?.origin ?? "null",
      enableConsole: () => page.enable(),
      stop: () => undefined,
    };
    const page = createConsoleSwitch(session, collector);
    let hasNavigated = false;
    const requests = new Map<string, { url: string; method: string }>();
    const add = (kind: LogKind, text: string, timestamp: number, network?: LogEntry["network"]) => {
      collector.seq += 1;
      collector.entries.push({ seq: collector.seq, timestamp, kind, text, ...(network ? { network } : {}) });
      if (collector.entries.length > LOG_BUFFER) {
        collector.entries.shift();
        collector.dropped += 1;
      }
    };
    const addConsole = (kind: LogKind, text: string, loggedAt: unknown) => {
      if (typeof loggedAt !== "number" || !(loggedAt > 0)) return add(kind, text, now());
      if (page.isReplay(loggedAt)) return;
      collector.consoleSeenAt = Math.max(collector.consoleSeenAt, loggedAt);
      add(kind, text, Math.min(Math.ceil(loggedAt), now()));
    };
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
        const url = mainFrameUrl(p["frame"]);
        if (url === undefined) return;
        hasNavigated = true;
        page.showsPage(url);
        deps.onDocument(runtimeTabId);
      }
    });
    const offDetach = session.onDetach(() => {
      offEvent();
      offDetach();
      tab.logs = undefined;
      if (tab.networkIdle === idle) tab.networkIdle = undefined;
      pending.set(runtimeTabId, collector);
    });
    collector.stop = () => {
      offEvent();
      offDetach();
      // A tab given back to the person keeps its session.
      page.stop();
    };
    tab.logs = collector;
    void session.send("Page.enable", {}).catch(() => undefined);
    void session.send("Page.getFrameTree", {}).then((tree) => {
      const frame = (tree as { frameTree?: { frame?: { id?: unknown; url?: unknown } } } | null)?.frameTree?.frame;
      if (typeof frame?.id !== "string" || typeof frame.url !== "string") return;
      idle.seed({ id: frame.id, url: frame.url });
      // After DevTools held the debugger, the console comes back only if the tab still shows the same site.
      if (!hasNavigated) page.startsAt(frame.url);
    }).catch(() => undefined);
    // No response-body buffers: logs() never reads bodies (review P2 on a2706b1).
    void session.send("Network.enable", { maxTotalBufferSize: 0, maxResourceBufferSize: 0, maxPostDataSize: 0 }).catch(() => undefined);
    return true;
  };
  return { start, pending };
}
