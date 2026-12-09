// tab.route / tab.unroute (Browser 4.1, 2026-12-09): request interception on the agent tab's OWN debugger session
// (CDP Fetch, Request stage). Never session.webRequest, never another tab: the routes live on the agent tab record and
// die with its guest.
//
// Fail-open: a paused request is always let go. Any handler error continues it; a request whose host is an IdP or
// payment host (the passkey blocklist, hosts and subdomains) continues untouched; clear() continues every held request
// and then disables Fetch. clear() runs on unroute, at the cell end (host), when a person takes the tab, at the cell's
// deadline (a lost host clear never outlives the cell), and it is retried on every state event until it lands. A new
// guest, a closed tab, a debugger detach or DevTools drop the routes without rebinding them anywhere.
//
// No url is ever rewritten and every continued request passes the agent egress check again (private addresses, DNS
// rebinding and the SOCKS5 lookup rules stay in front of it); a denied one fails with BlockedByClient.
import type { AutomationCdpSession, AutomationTabSource } from "./AutomationPortsContract.ts";
import type { AutomationController } from "./AutomationPort.ts";
import { checkAgentEgressUrlWithDns, type AgentEgressOptions } from "./egressGuard.ts";

export const ROUTE_MAX_PER_TAB = 32;
/** A route never outlives this, whatever deadline it was given. */
export const ROUTE_MAX_LIFETIME_MS = 10 * 60_000;
/** Grace after the cell's deadline before the desktop drops the routes itself. */
export const ROUTE_DEADLINE_GRACE_MS = 1_000;
const MAX_HELD = 256;

export type RouteAction =
  | { readonly kind: "abort"; readonly errorReason?: string }
  | { readonly kind: "fulfill"; readonly status: number; readonly headers?: ReadonlyArray<{ readonly name: string; readonly value: string }>; readonly body?: string; readonly contentType?: string }
  | { readonly kind: "continue"; readonly setHeaders?: ReadonlyArray<{ readonly name: string; readonly value: string }>; readonly removeHeaders?: ReadonlyArray<string> }
  | { readonly kind: "delay"; readonly ms: number };

export interface RouteSpec {
  readonly pattern: string;
  readonly action: RouteAction;
  readonly times?: number;
}

interface ActiveRoute {
  readonly spec: RouteSpec;
  readonly match: RegExp;
  remaining: number | null;
}

/** The interception a tab carries; all of it goes away with the guest. */
export interface TabRoutes {
  readonly session: AutomationCdpSession;
  readonly webContentsId: number | null;
  routes: ActiveRoute[];
  /** Paused request ids this keeper still owes an answer (delays, egress checks in flight). */
  readonly held: Map<string, ReturnType<typeof setTimeout> | null>;
  readonly off: Array<() => void>;
  expiry: ReturnType<typeof setTimeout> | null;
  /** Set once a clear was asked for; retried on every state event until it lands. */
  mustClear: boolean;
  clearing: boolean;
}

export interface AgentRouteFields {
  routes?: TabRoutes | undefined;
}

interface RoutedTab extends AgentRouteFields {
  readonly webContentsId: number | null;
  readonly closed: boolean;
  readonly controller: AutomationController;
  readonly incidentalHumanGesture?: boolean;
  readonly authorizedLoopbackOrigin?: string | null;
}

const ERROR_REASONS: Readonly<Record<string, string>> = {
  failed: "Failed", aborted: "Aborted", timed_out: "TimedOut", access_denied: "AccessDenied",
  connection_closed: "ConnectionClosed", connection_reset: "ConnectionReset", connection_refused: "ConnectionRefused",
  connection_aborted: "ConnectionAborted", connection_failed: "ConnectionFailed", name_not_resolved: "NameNotResolved",
  internet_disconnected: "InternetDisconnected", address_unreachable: "AddressUnreachable",
  blocked_by_client: "BlockedByClient", blocked_by_response: "BlockedByResponse",
};

/** CDP urlPattern semantics: * spans anything, ? is one character, a backslash escapes the next one. */
export function routeGlob(pattern: string): RegExp {
  let source = "";
  for (let i = 0; i < pattern.length; i += 1) {
    const ch = pattern[i] as string;
    if (ch === "\\" && i + 1 < pattern.length) source += (pattern[++i] as string).replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
    else if (ch === "*") source += ".*";
    else if (ch === "?") source += ".";
    else source += ch.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
  }
  return new RegExp("^" + source + "$", "s");
}

/** The passkey blocklist module, loaded on first use (it stays out of the startup and subsystem chunks). */
let policyModule: Promise<typeof import("../../passkeys/policy.ts")> | undefined;

/** Whether a request url's host is an identity-provider or payment host (or under one): routes never touch it.
 *  Fails closed: an unparseable url, or a blocklist that cannot load, counts as untouchable. */
export async function isUntouchableHost(url: string): Promise<boolean> {
  let host: string;
  try { host = new URL(url).hostname.toLowerCase().replace(/\.$/, ""); } catch { return true; }
  if (host === "") return false;
  try {
    policyModule ??= import("../../passkeys/policy.ts");
    return (await policyModule).findBlockedPasskeyRule(host, false) !== null;
  } catch {
    policyModule = undefined;
    return true;
  }
}

/** The newest live route whose glob matches the url (Playwright order: the last route added wins). */
export function pickRoute(routes: ReadonlyArray<ActiveRoute>, url: string): ActiveRoute | null {
  for (let i = routes.length - 1; i >= 0; i -= 1) {
    const route = routes[i] as ActiveRoute;
    if (route.remaining !== 0 && route.match.test(url)) return route;
  }
  return null;
}

/** Request headers after a continue route: removals first, then the set headers replace any same-named header. */
export function mergeHeaders(original: Readonly<Record<string, unknown>>, action: Extract<RouteAction, { kind: "continue" }>): Array<{ name: string; value: string }> {
  const removed = new Set((action.removeHeaders ?? []).map((name) => name.toLowerCase()));
  const set = new Map((action.setHeaders ?? []).map((h) => [h.name.toLowerCase(), h] as const));
  const out: Array<{ name: string; value: string }> = [];
  for (const [name, value] of Object.entries(original)) {
    const lower = name.toLowerCase();
    if (removed.has(lower) || set.has(lower) || typeof value !== "string") continue;
    out.push({ name, value });
  }
  for (const header of set.values()) out.push({ name: header.name, value: header.value });
  return out;
}

const fetchPatterns = (routes: ReadonlyArray<ActiveRoute>) =>
  routes.filter((route) => route.remaining !== 0).map((route) => ({ urlPattern: route.spec.pattern, requestStage: "Request" }));

interface PausedRequest {
  readonly requestId: string;
  readonly request: { readonly url: string; readonly headers?: Readonly<Record<string, unknown>> };
}

/** Keeps every agent tab's routes from outliving the agent's hold (see the header). */
export function createAgentRouteKeeper(deps: {
  readonly tabs: Pick<AutomationTabSource, "cdp">;
  readonly tabOf: (runtimeTabId: string) => RoutedTab | undefined;
  readonly egress?: AgentEgressOptions | undefined;
  readonly clock?: () => number;
}) {
  const clock = deps.clock ?? (() => performance.now());

  const egressAllows = async (tab: RoutedTab, url: string): Promise<boolean> => {
    const loopback = tab.authorizedLoopbackOrigin ?? null;
    try {
      const verdict = await checkAgentEgressUrlWithDns(url, {
        allowLoopback: loopback !== null,
        allowedLoopbackOrigin: loopback,
        allowWebSocket: true,
        allowSafeSubresourceSchemes: true,
        failClosedOnDnsError: deps.egress?.failClosedOnDnsError ?? true,
        ...(deps.egress?.lookup ? { lookup: deps.egress.lookup } : {}),
      });
      return verdict.allowed;
    } catch {
      return false;
    }
  };

  const send = (state: TabRoutes, method: string, params: Record<string, unknown>) =>
    state.session.send(method, params).catch(() => undefined);

  /** Lets a paused request go: continue it after the egress check, or fail it when egress refuses. */
  const release = async (tab: RoutedTab, state: TabRoutes, paused: PausedRequest, headers?: Array<{ name: string; value: string }>) => {
    if (!(await egressAllows(tab, paused.request.url))) {
      await send(state, "Fetch.failRequest", { requestId: paused.requestId, errorReason: "BlockedByClient" });
      return;
    }
    await send(state, "Fetch.continueRequest", { requestId: paused.requestId, ...(headers ? { headers } : {}) });
  };

  const onPaused = async (tab: RoutedTab, state: TabRoutes, paused: PausedRequest): Promise<void> => {
    if (state.held.size >= MAX_HELD || (await isUntouchableHost(paused.request.url))) {
      await send(state, "Fetch.continueRequest", { requestId: paused.requestId });
      return;
    }
    state.held.set(paused.requestId, null);
    try {
      const route = tab.routes === state ? pickRoute(state.routes, paused.request.url) : null;
      if (route === null) return await release(tab, state, paused);
      if (route.remaining !== null) {
        route.remaining -= 1;
        if (route.remaining === 0) {
          state.routes = state.routes.filter((each) => each !== route);
          void (state.routes.length === 0 ? send(state, "Fetch.disable", {}) : send(state, "Fetch.enable", { patterns: fetchPatterns(state.routes) }));
        }
      }
      const action = route.spec.action;
      if (action.kind === "abort") {
        await send(state, "Fetch.failRequest", { requestId: paused.requestId, errorReason: ERROR_REASONS[action.errorReason ?? "failed"] ?? "Failed" });
      } else if (action.kind === "fulfill") {
        const headers = [...(action.headers ?? []).map((h) => ({ name: h.name, value: h.value }))];
        if (action.contentType !== undefined && !headers.some((h) => h.name.toLowerCase() === "content-type")) headers.push({ name: "Content-Type", value: action.contentType });
        await send(state, "Fetch.fulfillRequest", {
          requestId: paused.requestId,
          responseCode: action.status,
          responseHeaders: headers,
          ...(action.body !== undefined ? { body: Buffer.from(action.body, "utf8").toString("base64") } : {}),
        });
      } else if (action.kind === "continue") {
        await release(tab, state, paused, action.setHeaders || action.removeHeaders ? mergeHeaders(paused.request.headers ?? {}, action) : undefined);
      } else {
        let wake: (() => void) | undefined;
        await new Promise<void>((resolve) => {
          const timer = setTimeout(resolve, Math.max(0, Math.min(action.ms, 10_000)));
          state.held.set(paused.requestId, timer);
          // clear() and drop() wake a held delay early and continue the request themselves.
          wake = () => { clearTimeout(timer); resolve(); };
          state.off.push(wake);
        });
        const at = wake === undefined ? -1 : state.off.indexOf(wake);
        if (at >= 0) state.off.splice(at, 1);
        if (state.held.has(paused.requestId)) await release(tab, state, paused);
      }
    } catch {
      await send(state, "Fetch.continueRequest", { requestId: paused.requestId });
    } finally {
      state.held.delete(paused.requestId);
    }
  };

  /** Forget a guest's routes: timers and listeners go; held requests are let go on a session that is still there. */
  const drop = (tab: RoutedTab): void => {
    const state = tab.routes;
    if (!state) return;
    tab.routes = undefined;
    if (state.expiry) clearTimeout(state.expiry);
    const held = [...state.held.keys()];
    state.held.clear();
    for (const off of state.off.splice(0)) { try { off(); } catch { /* listener gone */ } }
    for (const requestId of held) void send(state, "Fetch.continueRequest", { requestId });
    void send(state, "Fetch.disable", {});
  };

  /** True when the tab has no routes left. Held requests are continued before Fetch is disabled. */
  const clear = async (runtimeTabId: string): Promise<boolean> => {
    const tab = deps.tabOf(runtimeTabId);
    const state = tab?.routes;
    if (!tab || !state) return true;
    state.mustClear = true;
    state.routes = [];
    if (state.clearing) return false;
    state.clearing = true;
    try {
      // Taken over before anything wakes: a woken delay finds its request no longer held and leaves it to this clear.
      const held = [...state.held.entries()];
      state.held.clear();
      for (const [, timer] of held) if (timer) clearTimeout(timer);
      for (const off of state.off.splice(0)) { try { off(); } catch { /* listener gone */ } }
      await Promise.all(held.map(([requestId]) => state.session.send("Fetch.continueRequest", { requestId }).catch(() => undefined)));
      await state.session.send("Fetch.disable", {});
      if (state.expiry) clearTimeout(state.expiry);
      if (tab.routes === state) tab.routes = undefined;
      return true;
    } catch {
      // The debugger is busy or gone. A detached debugger lets Chromium release paused requests itself; otherwise the
      // next state event retries.
      return false;
    } finally {
      state.clearing = false;
    }
  };

  const armExpiry = (runtimeTabId: string, state: TabRoutes, deadlineAt: number | undefined) => {
    if (state.expiry) clearTimeout(state.expiry);
    const untilDeadline = deadlineAt === undefined ? ROUTE_MAX_LIFETIME_MS : deadlineAt - clock() + ROUTE_DEADLINE_GRACE_MS;
    const ms = Math.max(0, Math.min(ROUTE_MAX_LIFETIME_MS, untilDeadline));
    state.expiry = setTimeout(() => { void clear(runtimeTabId); }, ms);
    // The expiry never keeps the process alive on its own (app quit, tests).
    (state.expiry as { unref?: () => void }).unref?.();
  };

  return {
    drop,
    clear,
    /** Every routed tab of a thread (a disposed port). */
    clearAll(runtimeTabIds: Iterable<string>): void {
      for (const id of runtimeTabIds) void clear(id);
    },
    /** After every state event: a real takeover, DevTools or a pending clear clears the routes. */
    afterState(runtimeTabId: string, tab: RoutedTab): void {
      const state = tab.routes;
      if (!state) return;
      if (tab.closed) return drop(tab);
      if (tab.webContentsId !== state.webContentsId) return drop(tab);
      if ((tab.controller === "human" && tab.incidentalHumanGesture !== true) || state.session.devtoolsOpen()) state.mustClear = true;
      if (state.mustClear) void clear(runtimeTabId);
    },
    /** Adds a route (newest wins), re-arming Fetch with the union of patterns and the expiry at the cell deadline. */
    async add(runtimeTabId: string, spec: RouteSpec, deadlineAt: number | undefined): Promise<"ok" | "devtools_open" | "unavailable" | "too_many"> {
      const tab = deps.tabOf(runtimeTabId);
      if (!tab || tab.closed) return "unavailable";
      const session = await deps.tabs.cdp(runtimeTabId);
      if (session === "devtools_open") return "devtools_open";
      if (session === null || session === "unavailable" || session.devtoolsOpen()) return session !== null && typeof session === "object" ? "devtools_open" : "unavailable";
      let state = tab.routes;
      if (state && (state.session !== session || state.mustClear)) { drop(tab); state = undefined; }
      if (state && state.routes.length >= ROUTE_MAX_PER_TAB) return "too_many";
      if (!state) {
        const fresh: TabRoutes = { session, webContentsId: tab.webContentsId, routes: [], held: new Map(), off: [], expiry: null, mustClear: false, clearing: false };
        fresh.off.push(session.onEvent((method, params) => {
          if (method !== "Fetch.requestPaused" || tab.routes !== fresh) return;
          const paused = params as PausedRequest;
          if (typeof paused?.requestId !== "string" || typeof paused.request?.url !== "string") return;
          void onPaused(tab, fresh, paused);
        }));
        fresh.off.push(session.onDetach(() => { if (tab.routes === fresh) { fresh.held.clear(); drop(tab); } }));
        tab.routes = fresh;
        state = fresh;
      }
      const route: ActiveRoute = { spec, match: routeGlob(spec.pattern), remaining: spec.times ?? null };
      state.routes = [...state.routes, route];
      try {
        await session.send("Fetch.enable", { patterns: fetchPatterns(state.routes) });
      } catch {
        state.routes = state.routes.filter((each) => each !== route);
        if (state.routes.length === 0) drop(tab);
        return "unavailable";
      }
      armExpiry(runtimeTabId, state, deadlineAt);
      return "ok";
    },
    /** Removes the routes with this pattern (all of them when none is given). */
    async remove(runtimeTabId: string, pattern: string | undefined): Promise<boolean> {
      const tab = deps.tabOf(runtimeTabId);
      const state = tab?.routes;
      if (!tab || !state) return true;
      if (pattern === undefined) return clear(runtimeTabId);
      state.routes = state.routes.filter((route) => route.spec.pattern !== pattern);
      if (state.routes.length === 0) return clear(runtimeTabId);
      await send(state, "Fetch.enable", { patterns: fetchPatterns(state.routes) });
      return true;
    },
    count(runtimeTabId: string): number {
      return deps.tabOf(runtimeTabId)?.routes?.routes.length ?? 0;
    },
  };
}

export type AgentRouteKeeper = ReturnType<typeof createAgentRouteKeeper>;
