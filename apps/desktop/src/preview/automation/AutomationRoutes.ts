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
import type { AutomationController, AutomationRefusal } from "./AutomationPort.ts";
import { liveOriginOf, type DocIdentityReader, type SecretFence } from "./AutomationSecretFence.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { checkAgentEgressUrlWithDns, type AgentEgressOptions } from "./egressGuard.ts";

export const ROUTE_MAX_PER_TAB = 32;
/** A route never outlives this, whatever deadline it was given. */
export const ROUTE_MAX_LIFETIME_MS = 10 * 60_000;
/** Grace after the cell's deadline before the desktop drops the routes itself. */
export const ROUTE_DEADLINE_GRACE_MS = 1_000;
const MAX_HELD = 256;
/** How long a clear waits for answers already in flight, how often and how many times a failed clear is retried. */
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

/** Thrown inside an effect that was refused before anything reached the page: its receipt is this refusal, not unknown. */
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

/** A paused request this keeper still owes an answer; exactly one claimant answers it. */
interface HeldRequest {
  readonly url: string;
  timer: ReturnType<typeof setTimeout> | null;
  wake: (() => void) | null;
  claimed: boolean;
}

/** The interception a tab carries; all of it goes away with the guest. */
export interface TabRoutes {
  readonly runtimeTabId: string;
  readonly session: AutomationCdpSession;
  readonly webContentsId: number | null;
  routes: ActiveRoute[];
  readonly held: Map<string, HeldRequest>;
  /** Event listener removers; they run only once Fetch is disabled, so a request paused meanwhile is still answered. */
  readonly off: Array<() => void>;
  expiry: ReturnType<typeof setTimeout> | null;
  /** Set once a clear was asked for; retried until it lands. */
  mustClear: boolean;
  clearing: boolean;
  clearRetries: number;
}

export interface AgentRouteFields {
  routes?: TabRoutes | undefined;
  /** A route may have answered this tab with content of the agent's, which can be a script: no secret is filled here again. */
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

/**
 * The fence, which also refuses a fill the agent's routes could reach: on a tab with a route or on another of the thread's
 * tabs on the secret's origin (a route could answer with a script, or test an address for the secret), and until the tab
 * closes once a route may have answered it with the agent's own content. The counterpart, no route on a page that may hold
 * a filled secret, is routeTab's (AutomationLeapfrogActions.ts). Both run under the origin's gate, so neither slips between.
 */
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

/** A url as the thread's agent may see it, or null when the thread's masking memory is lost. */
export function maskAgentUrl(sessions: Pick<ReturnType<typeof createDeliverySessions>, "masking">, threadKey: string | undefined, url: string): string | null {
  const masking = threadKey === undefined ? null : sessions.masking(threadKey);
  return masking === null || "kind" in masking ? null : masking.redactText(masking.maskDynamic(url));
}

/** CDP urlPattern semantics: * spans anything, ? is one character, a backslash escapes the next one. */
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
    // Parent domains too (google.com above accounts.google.com): a wildcard route never reaches them.
    return (await policyModule).findBlockedPasskeyRule(host, true) !== null;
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

export interface RoutePrivacy {
  readonly fence: SecretFence;
  readonly readDoc: DocIdentityReader;
  readonly maskUrl: (runtimeTabId: string, url: string) => string | null;
}

/** Keeps every agent tab's routes from outliving the agent's hold (see the header). */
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

  /** Claims a held request for its answer; false when it is gone or another answer owns it. */
  const claim = (state: TabRoutes, requestId: string): boolean => {
    const entry = state.held.get(requestId);
    if (!entry || entry.claimed) return false;
    entry.claimed = true;
    if (entry.timer) clearTimeout(entry.timer);
    return true;
  };

  /** After the claimant answered: an answered request is forgotten; a failed answer is unclaimed for the retry. */
  const settle = (state: TabRoutes, requestId: string, answered: boolean): boolean => {
    if (answered) state.held.delete(requestId);
    else {
      const entry = state.held.get(requestId);
      if (entry) entry.claimed = false;
    }
    return answered;
  };

  /** The one way a claimed request goes on: the egress check, then continue (or fail it with BlockedByClient). */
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

  /** Lets every held request go (each through the egress check); true when none is left unanswered. */
  const drain = async (tab: RoutedTab, state: TabRoutes): Promise<boolean> => {
    for (const entry of state.held.values()) entry.wake?.();
    const until = clock() + CLEAR_SETTLE_MS;
    while (state.held.size > 0) {
      if (clock() >= until) return false;
      const mine = [...state.held.keys()].filter((requestId) => claim(state, requestId));
      if (mine.length > 0) await Promise.all(mine.map((requestId) => releaseClaimed(tab, state, requestId)));
      else await new Promise((resolve) => setTimeout(resolve, 10)); // an answer already in flight settles first
    }
    return true;
  };

  const scheduleRetry = (runtimeTabId: string, state: TabRoutes) => {
    if (state.clearRetries >= CLEAR_MAX_RETRIES) return;
    state.clearRetries += 1;
    const timer = setTimeout(() => { void clear(runtimeTabId); }, CLEAR_RETRY_MS);
    (timer as { unref?: () => void }).unref?.();
  };

  /** True when the tab has no routes left: every held request answered, then Fetch disabled. Otherwise retried. */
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
        // The debugger is busy or gone (a detached debugger lets Chromium release paused requests itself).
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

  /** Forget a guest's routes (closed, replaced, detached): held requests are still let go through egress, best effort. */
  const drop = (tab: RoutedTab): void => {
    const state = tab.routes;
    if (!state) return;
    tab.routes = undefined;
    state.mustClear = true;
    state.routes = [];
    if (state.expiry) clearTimeout(state.expiry);
    // Disabled only once every held request was answered (as in clear); a guest that is gone released them itself.
    void drain(tab, state)
      .then((drained) => (drained ? sendOk(state, "Fetch.disable", {}) : false))
      .finally(() => { for (const off of state.off.splice(0)) { try { off(); } catch { /* listener gone */ } } });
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
      if (session === null || session === "unavailable") return "unavailable";
      if (session.devtoolsOpen()) return "devtools_open";
      // A pending clear finishes first on the same session (its held requests are answered there), never dropped.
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
    /** Removes the routes with this pattern (all of them when none is given). */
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
