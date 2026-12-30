// Per-tab CDP Fetch request interception (never session.webRequest).
// Fail-open on errors/untouchable hosts/takeover/expiry; every continued request re-runs agent egress checks.
import type { AutomationCdpSession, AutomationTabSource } from "./AutomationPortsContract.ts";
import type { AutomationController, AutomationRefusal } from "./AutomationPort.ts";
import { liveOriginOf, type DocIdentityReader, type SecretFence } from "./AutomationSecretFence.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { checkAgentEgressUrlWithDns, type AgentEgressOptions } from "./egressGuard.ts";

export const ROUTE_MAX_PER_TAB = 32;
export const ROUTE_MAX_LIFETIME_MS = 10 * 60_000;
export const ROUTE_DEADLINE_GRACE_MS = 1_000;
const MAX_HELD = 256;
const CLEAR_SETTLE_MS = 2_000;
const CLEAR_RETRY_MS = 500;
const CLEAR_MAX_RETRIES = 40;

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

export class EffectRefusedError extends Error {
  readonly refusal: AutomationRefusal;
  constructor(refused: AutomationRefusal) {
    super(refused.message);
    this.refusal = refused;
  }
}

interface ActiveRoute {
  readonly spec: RouteSpec;
  readonly match: RegExp;
  remaining: number | null;
}

interface HeldRequest {
  readonly url: string;
  timer: ReturnType<typeof setTimeout> | null;
  wake: (() => void) | null;
  claimed: boolean;
}

export interface TabRoutes {
  readonly runtimeTabId: string;
  readonly session: AutomationCdpSession;
  readonly webContentsId: number | null;
  routes: ActiveRoute[];
  readonly held: Map<string, HeldRequest>;
  /** Listener removers run only after Fetch.disable succeeds so paused requests are still answered. */
  readonly off: Array<() => void>;
  expiry: ReturnType<typeof setTimeout> | null;
  mustClear: boolean;
  clearing: boolean;
  clearRetries: number;
}

export interface AgentRouteFields {
  routes?: TabRoutes | undefined;
  /** True once a fulfill route answered this tab (could inject script): blocks future secret fills on it. */
  routeServed?: boolean;
}

interface RoutedTab extends AgentRouteFields {
  readonly threadKey: string;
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

/** Taints origins/tabs with active or previously fulfilled routes so secret fills are refused where routes could intercept or inject script. */
export function fenceWithRoutes(
  fence: SecretFence,
  agentTabs: () => Iterable<readonly [string, AgentRouteFields & { readonly threadKey: string; readonly closed: boolean; readonly url: string | null }]>,
  stateOf: AutomationTabSource["state"],
): SecretFence {
  return {
    ...fence,
    async isOriginTainted(runtimeTabId, threadKey, origin, readDoc, historyWired) {
      for (const [id, tab] of agentTabs()) {
        if (tab.closed || (tab.routeServed !== true && (tab.routes?.routes.length ?? 0) === 0)) continue;
        if (id === runtimeTabId) return true;
        const state = stateOf(id);
        // A tab whose address is not known now counts as being on the origin.
        const live = state && liveOriginOf(state, tab.url);
        if (tab.threadKey === threadKey && (live === null || live === origin)) return true;
      }
      return fence.isOriginTainted(runtimeTabId, threadKey, origin, readDoc, historyWired);
    },
  };
}

export function maskAgentUrl(sessions: Pick<ReturnType<typeof createDeliverySessions>, "masking">, threadKey: string | undefined, url: string): string | null {
  const masking = threadKey === undefined ? null : sessions.masking(threadKey);
  return masking === null || "kind" in masking ? null : masking.redactText(masking.maskDynamic(url));
}

export function routeGlob(pattern: string): RegExp {
  const source: string[] = [];
  for (let i = 0; i < pattern.length; i += 1) {
    const ch = pattern[i] as string;
    if (ch === "\\" && i + 1 < pattern.length) source.push((pattern[++i] as string).replace(/[.*+?^${}()|[\]\\/]/g, "\\$&"));
    else if (ch === "*") source.push(".*");
    else if (ch === "?") source.push(".");
    else source.push(ch.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&"));
  }
  return new RegExp("^" + source.join("") + "$", "s");
}

let policyModule: Promise<typeof import("../../passkeys/policy.ts")> | undefined;

/** Fails closed: IdP/payment hosts, unparseable URLs, or blocklist load failures are never intercepted by routes. */
export async function isUntouchableHost(url: string): Promise<boolean> {
  let host: string;
  try { host = new URL(url).hostname.toLowerCase().replace(/\.$/, ""); } catch { return true; }
  if (host === "") return false;
  try {
    policyModule ??= import("../../passkeys/policy.ts");
    // Match parent domains too so wildcard routes never reach auth/payment subdomains.
    return (await policyModule).findBlockedPasskeyRule(host, true) !== null;
  } catch {
    policyModule = undefined;
    return true;
  }
}

export function pickRoute(routes: ReadonlyArray<ActiveRoute>, url: string): ActiveRoute | null {
  for (let i = routes.length - 1; i >= 0; i -= 1) {
    const route = routes[i] as ActiveRoute;
    if (route.remaining !== 0 && route.match.test(url)) return route;
  }
  return null;
}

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

export interface RoutePrivacy {
  readonly fence: SecretFence;
  readonly readDoc: DocIdentityReader;
  readonly maskUrl: (runtimeTabId: string, url: string) => string | null;
}

export function createAgentRouteKeeper(deps: RoutePrivacy & {
  readonly tabs: Pick<AutomationTabSource, "cdp" | "state">;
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

  const sendOk = async (state: TabRoutes, method: string, params: Record<string, unknown>): Promise<boolean> => {
    try {
      await state.session.send(method, params);
      return true;
    } catch {
      return false;
    }
  };

  const claim = (state: TabRoutes, requestId: string): boolean => {
    const entry = state.held.get(requestId);
    if (!entry || entry.claimed) return false;
    entry.claimed = true;
    if (entry.timer) clearTimeout(entry.timer);
    return true;
  };

  const settle = (state: TabRoutes, requestId: string, answered: boolean): boolean => {
    if (answered) state.held.delete(requestId);
    else {
      const entry = state.held.get(requestId);
      if (entry) entry.claimed = false;
    }
    return answered;
  };

  const releaseClaimed = async (tab: RoutedTab, state: TabRoutes, requestId: string, headers?: Array<{ name: string; value: string }>): Promise<boolean> => {
    const entry = state.held.get(requestId);
    if (!entry) return true;
    const answered = (await egressAllows(tab, entry.url))
      ? await sendOk(state, "Fetch.continueRequest", { requestId, ...(headers ? { headers } : {}) })
      : await sendOk(state, "Fetch.failRequest", { requestId, errorReason: "BlockedByClient" });
    return settle(state, requestId, answered);
  };

  const rearm = (state: TabRoutes) => sendOk(state, "Fetch.enable", { patterns: fetchPatterns(state.routes) });

  // A route can outlive the page it was added on. Check both the current document
  // and the request destination before matching or consuming a one-shot route.
  const visibleUrl = async (tab: RoutedTab, id: string, url: string): Promise<string | null> => {
    const live = () => {
      const state = deps.tabs.state(id);
      return state && liveOriginOf(state, null);
    };
    const page = live();
    if (!page || await isUntouchableHost(url)) return null;
    const destination = new URL(url).origin;
    // An evaluation may itself be waiting on this request. Never queue behind
    // its gate. The fence also covers fills while they hold their origin gates.
    for (const origin of new Set([page, destination])) {
      if (await deps.fence.isFenced(id, tab.threadKey, origin, deps.readDoc)) return null;
    }
    return live() === page ? deps.maskUrl(id, url) : null;
  };

  const onPaused = async (tab: RoutedTab, state: TabRoutes, paused: PausedRequest): Promise<void> => {
    const requestId = paused.requestId;
    if (state.held.has(requestId)) return;
    state.held.set(requestId, { url: paused.request.url, timer: null, wake: null, claimed: false });
    let answered = true;
    try {
      const shown = state.held.size > MAX_HELD ? null : await visibleUrl(tab, state.runtimeTabId, paused.request.url);
      const route = shown === null || state.mustClear || tab.routes !== state
        ? null
        : pickRoute(state.routes, shown);
      if (!claim(state, requestId)) return; // a clear took it and answers it
      if (route === null) {
        answered = await releaseClaimed(tab, state, requestId);
        return;
      }
      if (route.remaining !== null) {
        route.remaining -= 1;
        if (route.remaining === 0) {
          state.routes = state.routes.filter((each) => each !== route);
          if (state.routes.length === 0) void clear(state.runtimeTabId);
          else void rearm(state);
        }
      }
      const action = route.spec.action;
      if (action.kind === "abort") {
        answered = settle(state, requestId, await sendOk(state, "Fetch.failRequest", { requestId, errorReason: ERROR_REASONS[action.errorReason ?? "failed"] ?? "Failed" }));
      } else if (action.kind === "fulfill") {
        tab.routeServed = true;
        const headers = [...(action.headers ?? []).map((h) => ({ name: h.name, value: h.value }))];
        if (action.contentType !== undefined && !headers.some((h) => h.name.toLowerCase() === "content-type")) headers.push({ name: "Content-Type", value: action.contentType });
        answered = settle(state, requestId, await sendOk(state, "Fetch.fulfillRequest", {
          requestId,
          responseCode: action.status,
          responseHeaders: headers,
          ...(action.body !== undefined ? { body: Buffer.from(action.body, "utf8").toString("base64") } : {}),
        }));
      } else if (action.kind === "continue") {
        answered = await releaseClaimed(tab, state, requestId, action.setHeaders || action.removeHeaders ? mergeHeaders(paused.request.headers ?? {}, action) : undefined);
      } else {
        // The delay holds the request unclaimed, so a clear can take it at any moment and release it itself.
        const entry = state.held.get(requestId);
        if (!entry) return;
        entry.claimed = false;
        await new Promise<void>((resolve) => {
          entry.timer = setTimeout(resolve, Math.max(0, Math.min(action.ms, 10_000)));
          entry.wake = () => { if (entry.timer) clearTimeout(entry.timer); resolve(); };
        });
        entry.wake = null;
        entry.timer = null;
        if (!claim(state, requestId)) return;
        answered = await releaseClaimed(tab, state, requestId);
      }
    } catch {
      const entry = state.held.get(requestId);
      if (entry) entry.claimed = false;
      answered = claim(state, requestId) ? await releaseClaimed(tab, state, requestId) : true;
    } finally {
      // Fail-open: an answer that did not land drops every route and lets every request go (retried until it lands).
      if (!answered) void clear(state.runtimeTabId);
    }
  };

  const drain = async (tab: RoutedTab, state: TabRoutes): Promise<boolean> => {
    for (const entry of state.held.values()) entry.wake?.();
    const until = clock() + CLEAR_SETTLE_MS;
    while (state.held.size > 0) {
      if (clock() >= until) return false;
      const mine = [...state.held.keys()].filter((requestId) => claim(state, requestId));
      if (mine.length > 0) await Promise.all(mine.map((requestId) => releaseClaimed(tab, state, requestId)));
      else await new Promise((resolve) => setTimeout(resolve, 10));
    }
    return true;
  };

  const scheduleRetry = (runtimeTabId: string, state: TabRoutes) => {
    if (state.clearRetries >= CLEAR_MAX_RETRIES) return;
    state.clearRetries += 1;
    const timer = setTimeout(() => { void clear(runtimeTabId); }, CLEAR_RETRY_MS);
    (timer as { unref?: () => void }).unref?.();
  };

  async function clear(runtimeTabId: string): Promise<boolean> {
    const tab = deps.tabOf(runtimeTabId);
    const state = tab?.routes;
    if (!tab || !state) return true;
    state.mustClear = true;
    state.routes = [];
    if (state.clearing) return false;
    state.clearing = true;
    try {
      if (!(await drain(tab, state)) || !(await sendOk(state, "Fetch.disable", {}))) {
        scheduleRetry(runtimeTabId, state);
        return false;
      }
      if (state.expiry) clearTimeout(state.expiry);
      for (const off of state.off.splice(0)) { try { off(); } catch { /* listener gone */ } }
      if (tab.routes === state) tab.routes = undefined;
      return true;
    } finally {
      state.clearing = false;
    }
  }

  const drop = (tab: RoutedTab): void => {
    const state = tab.routes;
    if (!state) return;
    tab.routes = undefined;
    state.mustClear = true;
    state.routes = [];
    if (state.expiry) clearTimeout(state.expiry);
    void drain(tab, state)
      .then((drained) => (drained ? sendOk(state, "Fetch.disable", {}) : false))
      .finally(() => { for (const off of state.off.splice(0)) { try { off(); } catch { /* listener gone */ } } });
  };

  const armExpiry = (runtimeTabId: string, state: TabRoutes, deadlineAt: number | undefined) => {
    if (state.expiry) clearTimeout(state.expiry);
    const untilDeadline = deadlineAt === undefined ? ROUTE_MAX_LIFETIME_MS : deadlineAt - clock() + ROUTE_DEADLINE_GRACE_MS;
    const ms = Math.max(0, Math.min(ROUTE_MAX_LIFETIME_MS, untilDeadline));
    state.expiry = setTimeout(() => { void clear(runtimeTabId); }, ms);
    (state.expiry as { unref?: () => void }).unref?.();
  };

  return {
    drop,
    clear,
    clearAll(runtimeTabIds: Iterable<string>): void {
      for (const id of runtimeTabIds) void clear(id);
    },
    afterState(runtimeTabId: string, tab: RoutedTab): void {
      const state = tab.routes;
      if (!state) return;
      if (tab.closed) return drop(tab);
      if (tab.webContentsId !== state.webContentsId) return drop(tab);
      if ((tab.controller === "human" && tab.incidentalHumanGesture !== true) || state.session.devtoolsOpen()) state.mustClear = true;
      if (state.mustClear) void clear(runtimeTabId);
    },
    async add(runtimeTabId: string, spec: RouteSpec, deadlineAt: number | undefined): Promise<"ok" | "devtools_open" | "unavailable" | "too_many"> {
      const tab = deps.tabOf(runtimeTabId);
      if (!tab || tab.closed) return "unavailable";
      const session = await deps.tabs.cdp(runtimeTabId);
      if (session === "devtools_open") return "devtools_open";
      if (session === null || session === "unavailable") return "unavailable";
      if (session.devtoolsOpen()) return "devtools_open";
      // Drain a pending clear on the same session before adding new routes so held requests are answered first.
      if (tab.routes?.mustClear && tab.routes.session === session && !(await clear(runtimeTabId))) return "unavailable";
      let state = tab.routes;
      if (state && state.session !== session) { drop(tab); state = undefined; }
      if (state && state.routes.length >= ROUTE_MAX_PER_TAB) return "too_many";
      if (!state) {
        const fresh: TabRoutes = { runtimeTabId, session, webContentsId: tab.webContentsId, routes: [], held: new Map(), off: [], expiry: null, mustClear: false, clearing: false, clearRetries: 0 };
        fresh.off.push(session.onEvent((method, params) => {
          if (method !== "Fetch.requestPaused") return;
          const paused = params as PausedRequest;
          if (typeof paused?.requestId !== "string" || typeof paused.request?.url !== "string") return;
          void onPaused(tab, fresh, paused);
        }));
        fresh.off.push(session.onDetach(() => { if (tab.routes === fresh) drop(tab); }));
        tab.routes = fresh;
        state = fresh;
      }
      const route: ActiveRoute = { spec, match: routeGlob(spec.pattern), remaining: spec.times ?? null };
      state.routes = [...state.routes, route];
      if (!(await rearm(state))) {
        state.routes = state.routes.filter((each) => each !== route);
        if (state.routes.length === 0) void clear(runtimeTabId);
        return "unavailable";
      }
      armExpiry(runtimeTabId, state, deadlineAt);
      return "ok";
    },
    async remove(runtimeTabId: string, pattern: string | undefined): Promise<boolean> {
      const tab = deps.tabOf(runtimeTabId);
      const state = tab?.routes;
      if (!tab || !state) return true;
      if (pattern === undefined) return clear(runtimeTabId);
      state.routes = state.routes.filter((route) => route.spec.pattern !== pattern);
      if (state.routes.length === 0) return clear(runtimeTabId);
      return rearm(state);
    },
    count(runtimeTabId: string): number {
      return deps.tabOf(runtimeTabId)?.routes?.routes.length ?? 0;
    },
  };
}

export type AgentRouteKeeper = ReturnType<typeof createAgentRouteKeeper>;
