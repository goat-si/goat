// Whether a tab's network is idle (tab.waitFor({ load: "networkIdle" })), fed by the log collector's debugger events.
// The rules match Core CDP's (crates/goat2-host-screen/src/direct_cdp/network_record.rs): the page is idle when no page
// load or data request of the main frame or the page's own origin has started, ended or been open for half a second.
// Holds request ids and counts only; URLs are read to compare origins and never kept.

/** How long no counted request may start, end or be open. */
export const NETWORK_QUIET_MS = 500;
const MAX_TRACKED = 512;
/** Streams, media, beacons and preflights do not hold a page back. */
const NOISE: ReadonlySet<string> = new Set(["EventSource", "WebSocket", "Media", "Ping", "Preflight", "CSPViolationReport"]);

interface OpenRequest {
  readonly frameId: string;
  readonly loaderId: string;
}

export interface NetworkIdleTracker {
  feed(method: string, params: unknown, now: number): void;
  /** The main frame as the page tree names it, for a tracker that started after the document did. */
  seed(frame: { readonly id: string; readonly url: string }): void;
  /**
   * "quiet" or "busy"; "incomplete" when requests may have been open before the tracker started, until the next document.
   */
  state(now: number): "quiet" | "busy" | "incomplete";
}

const originOf = (url: unknown): string | null => {
  if (typeof url !== "string" || !/^https?:/i.test(url)) return null;
  try {
    return new URL(url).origin;
  } catch {
    return null;
  }
};
const textOf = (value: unknown): string => (typeof value === "string" ? value : "");

/** complete: the tracker runs since the tab's guest attached, so it saw every request of the page. */
export function createNetworkIdleTracker(startedAt: number, complete: boolean): NetworkIdleTracker {
  const open = new Map<string, OpenRequest>();
  let lastActivity = startedAt;
  let mainFrameId = "";
  let pageOrigin: string | null = null;
  let sawDocument = complete;
  const forget = (matches: (request: OpenRequest) => boolean): void => {
    for (const [id, request] of open) if (matches(request)) open.delete(id);
  };
  return {
    seed(frame) {
      if (mainFrameId !== "") return;
      mainFrameId = frame.id;
      pageOrigin = originOf(frame.url);
    },
    feed(method, params, now) {
      const p = (params ?? {}) as Record<string, unknown>;
      const id = textOf(p["requestId"]);
      if (method === "Network.requestWillBeSent") {
        const origin = originOf((p["request"] as { url?: unknown } | undefined)?.url);
        const frameId = textOf(p["frameId"]);
        // Workers name no frame. Until the main frame is known every frame's requests count.
        const counts =
          origin !== null && frameId !== "" && !NOISE.has(textOf(p["type"])) &&
          (mainFrameId === "" || frameId === mainFrameId || origin === pageOrigin);
        if (!counts) {
          if (open.delete(id)) lastActivity = now; // a redirect left the counted origins
          return;
        }
        if (open.size >= MAX_TRACKED) {
          const oldest = open.keys().next().value;
          if (oldest !== undefined) open.delete(oldest);
        }
        open.set(id, { frameId, loaderId: textOf(p["loaderId"]) });
        lastActivity = now;
      } else if (method === "Network.loadingFinished" || method === "Network.loadingFailed") {
        if (open.delete(id)) lastActivity = now;
      } else if (method === "Page.frameNavigated") {
        const frame = (p["frame"] ?? {}) as Record<string, unknown>;
        if (textOf(frame["parentId"]) !== "") return;
        mainFrameId = textOf(frame["id"]);
        pageOrigin = originOf(frame["url"]);
        const loaderId = textOf(frame["loaderId"]);
        // Requests of the previous document may end without an event.
        forget((request) => request.loaderId !== loaderId);
        sawDocument = true;
        lastActivity = now;
      } else if (method === "Page.frameDetached") {
        // Gone, or moved to a process of its own: this session never hears how its requests end.
        const frameId = textOf(p["frameId"]);
        forget((request) => request.frameId === frameId);
      }
    },
    state(now) {
      if (!sawDocument) return "incomplete";
      return open.size === 0 && now - lastActivity >= NETWORK_QUIET_MS ? "quiet" : "busy";
    },
  };
}
