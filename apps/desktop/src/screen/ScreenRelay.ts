// The desktop half of the host <-> desktop tab relay (lane P3-S slice 2a stage 3). Host half:
// crates/goat2-host/src/screen/relay.rs; frames: crates/goat2-contracts/src/screen_relay.rs (desktop_screen_attach,
// screen_tab_request / screen_tab_reply / screen_tab_event, all live only).
//
// Electron main opens its own WebSocket to the host it is paired with (UI token), attaches with the relay credential
// the host wrote to host.json, and serves each tab request through P3-B's automation port: portFor(threadKey) for the
// thread the host names, one port per thread per connection (disposed when the connection ends). Request ids are the
// host's "<epoch>.host<attachSeq>:<seq>"; the port's ledger makes a repeated id answer its receipt, never act twice.
//
// Deadlines (review round 2 P1 on 05a7a2cd, round 1 P1 on df50d014): a request carries budgetMs, the time its screen
// cell had left when the host wrote it, and deadlineAtMs, that moment on the host's wall clock. The deadline runs on
// this process's monotonic clock (deadlineClock) from arrival: arrival + the smaller of budgetMs and the wall-clock
// time left to deadlineAtMs, so a frame read late by a busy main loop never gets a fresh budget and a wall-clock step
// after arrival changes nothing. A wall clock that disagrees with the host by more than the budget (time left greater
// than budgetMs) fails closed. The deadline is checked before dispatch and carried down: navigation re-checks it right
// before the browser acts, and open / close carry it to the renderer (Manager.ts stamps, preload.cts checks). Past it
// the answer is refused "expired" (nothing sent), and an expired id stays expired, also after the remembered set is
// trimmed (a floor per host start).
//
// Only a refusal says nothing was sent. A port call that throws after dispatch began answers unknown (possibly landed);
// a read that throws or does not fit answers refused (a read changes nothing).
//
// Adapted from GOAT v1 @ 916b5ccc1b2: the cell-budget rule of apps/server/src/screenCode/PreviewTargetHost.ts:763-773
// (input operations carry the cell's remaining budget to the browser broker). No Electron imports: runs under
// node --test.
import { servedOp } from "../appPages/appPageRelay.ts";
import { cancelRelayRequest, deadlineClock, relayRequestSeq, settleRelayRequest, type AgentTabRef, type AutomationEvent, type AutomationPort, type AutomationReceipt, type AutomationRefusal } from "../preview/automation/AutomationPort.ts";
import { diffObservations, scopeObservation, type Observation } from "../preview/automation/Observation.ts";
import type { ScreenTabOutcome } from "./ScreenTabOps.ts";
import { installAgentBrowserPolicy, parseAgentBrowserPolicy, resetAgentBrowserPolicyFloor } from "../preview/automation/browserPolicy.ts";
import { heldBack, withChallenge } from "./ScreenTabChallenge.ts";
import { closeDisallowedAgentTabs } from "./relayBrowserPolicy.ts";

// The tab operations and their verification are loaded on the first relayed request, so app startup does not load
// them (docs/design/devlog/2026-12-08-desktop-preload-startup-opt.md). A failed load is retried on the next request.
type ScreenTabModules = readonly [typeof import("./ScreenTabOps.ts"), typeof import("./ScreenTabVerify.ts")];
let screenTabModules: Promise<ScreenTabModules> | undefined;
function loadScreenTabModules(): Promise<ScreenTabModules> {
  screenTabModules ??= Promise.all([import("./ScreenTabOps.ts"), import("./ScreenTabVerify.ts")] as const).catch((cause: unknown) => {
    screenTabModules = undefined;
    throw cause;
  });
  return screenTabModules;
}

const LOG_TIMESTAMP_THRESHOLD_MS = 1_000_000_000_000;
const ISO_8601_DATE_PATTERN = /^\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?$/i;

function parseLogsSince(
  request: Record<string, unknown>,
): number | { readonly since?: number; readonly sinceTimestampMs?: number } | null {
  const rawSince = request["since"];
  const rawTs = request["sinceTimestampMs"];
  let sinceSeq: number | undefined;
  let sinceTimestampMs: number | undefined;
  if (rawTs !== undefined) {
    if (!Number.isSafeInteger(rawTs) || (rawTs as number) < 0) return null;
    sinceTimestampMs = rawTs as number;
  }
  if (rawSince !== undefined) {
    if (typeof rawSince === "number") {
      if (!Number.isSafeInteger(rawSince) || rawSince < 0) return null;
      if (rawSince >= LOG_TIMESTAMP_THRESHOLD_MS) {
        sinceTimestampMs = sinceTimestampMs !== undefined ? Math.max(sinceTimestampMs, rawSince) : rawSince;
      } else {
        sinceSeq = rawSince;
      }
    } else if (typeof rawSince === "string") {
      const trimmed = rawSince.trim();
      if (!ISO_8601_DATE_PATTERN.test(trimmed)) return null;
      const parsed = Date.parse(trimmed);
      if (!Number.isFinite(parsed) || parsed < 0) return null;
      sinceTimestampMs = sinceTimestampMs !== undefined ? Math.max(sinceTimestampMs, parsed) : parsed;
    } else {
      return null;
    }
  }
  if (sinceTimestampMs !== undefined) {
    return { ...(sinceSeq !== undefined ? { since: sinceSeq } : {}), sinceTimestampMs };
  }
  return sinceSeq ?? 0;
}

// C5-44 guide frames; v1 MacPermissions.ts:31-43 and ipc/methods/cua.ts @ 916b5ccc1b2.
type GuideResult = { shown: true } | { already_granted: true } | { refused: true; reason: "unsupported" | "not_authorized" | "unavailable" | "expired" };
type GuideOutcome = { kind: "shown" | "already_granted" } | { kind: "refused"; reason: string; nothingSent: true };

/** The relay protocol version this desktop speaks (SCREEN_RELAY_VERSION). */
export const SCREEN_RELAY_VERSION = 2;
/** Refusal reasons the host gives an attach (only these are logged). */
const ATTACH_REFUSALS = new Set(["not_available", "not_authorized", "version_unsupported"]);
/** The subscription id of the relay connection's host_status (the screenRelay capability). */
const STATUS_SUB = "screen-relay-status";
/** Expired request ids remembered (a repeat stays expired). */
const EXPIRED_IDS_KEPT = 4096;
/** Largest reply value the host takes (SCREEN_RELAY_VALUE_MAX_BYTES: 8 MiB client frames less 64 KiB). */
export const SCREEN_RELAY_VALUE_MAX_BYTES = 8 * 1024 * 1024 - 64 * 1024;

/** The subset of a WHATWG WebSocket the relay uses (Electron main's global WebSocket). */
export interface RelaySocket {
  send(text: string): void;
  close(): void;
  onopen: ((event: unknown) => void) | null;
  onmessage: ((event: { readonly data: unknown }) => void) | null;
  onclose: ((event: unknown) => void) | null;
  onerror: ((event: unknown) => void) | null;
}

/** Optional upgrade options passed to Node's WebSocket constructor (e.g. Authorization header). */
export interface RelayConnectOptions {
  readonly headers?: Record<string, string>;
}

type NodeWebSocketCtor = new (url: string, options?: RelayConnectOptions) => RelaySocket;

/** Default Electron-main/Node WebSocket connector forwarding upgrade headers without URL query tokens. */
export function connectRelayWebSocket(url: string, options?: RelayConnectOptions): RelaySocket {
  const NodeWebSocket = WebSocket as unknown as NodeWebSocketCtor;
  return options ? new NodeWebSocket(url, options) : new NodeWebSocket(url);
}

/** Where to attach: the host's WebSocket URL and UI token, and the relay credential from its host.json. */
export interface ScreenRelayTarget {
  readonly wsUrl: string;
  readonly token: string;
  readonly credential: string;
}

export interface ScreenRelayDeps {
  readonly permissionGuideAvailable?: boolean;
  /** #7090: whether this desktop can currently host/bootstrap browser tabs (defaults to true). */
  readonly canHostTabs?: () => boolean;
  readonly guide?: { showPermissionGuide(id: string, permission: "accessibility" | "screen-recording", source: "host", options: { target: { bundlePath: string; name: string }; expired: () => boolean }): Promise<GuideResult>; closePermissionGuide(id: string): void };
  readonly automation: {
    readonly epoch: string;
    portFor(threadKey: string): AutomationPort;
    /** Every open agent tab as a state event; without it the host is not told which tabs are left after a reconnect. */
    openAgentTabs?(): ReadonlyArray<{ readonly threadKey: string; readonly event: AutomationEvent }>;
  };
  readonly connect: (url: string, options?: RelayConnectOptions) => RelaySocket;
  /** A display label for this machine (attach.machine). */
  readonly machine: string;
  /** Status lines only: never a frame, a URL, page content or the credential. */
  readonly log: (message: string) => void;
  /** Wall clock (Unix ms), only to compare with the host's deadlineAtMs. */
  readonly now?: () => number;
  /** The monotonic deadline clock (deadlineClock). */
  readonly monotonic?: () => number;
  readonly setTimer?: (run: () => void, ms: number) => unknown;
  readonly clearTimer?: (timer: unknown) => void;
  /** Reconnect backoff after a lost connection (doubles up to max). */
  readonly retryMs?: { readonly min: number; readonly max: number };
  /** Silence duration (ms) before a socket with no inbound frames/pings is dropped as a zombie (default 90 s). */
  readonly livenessTimeoutMs?: number;
}

type Outcome = ScreenTabOutcome;

const refused = (reason: string): Outcome => ({ kind: "refused", reason });

/** A port receipt as a relay outcome: dispatched is ok with its receipt, refused is nothing sent, unknown may have landed. */
export function receiptOutcome(receipt: AutomationReceipt): Outcome {
  if (receipt.kind === "dispatched") return { kind: "ok", receipt: { kind: "dispatched", requestId: receipt.requestId } };
  if (receipt.kind === "refused") return refused(receipt.reason);
  return { kind: "unknown", reason: receipt.reason };
}

const isRefusal = (value: unknown): value is AutomationRefusal =>
  typeof value === "object" && value !== null && (value as { kind?: unknown }).kind === "refused";

const isTabRef = (value: unknown): value is AgentTabRef =>
  typeof value === "object" &&
  value !== null &&
  typeof (value as AgentTabRef).threadId === "string" &&
  typeof (value as AgentTabRef).tabId === "string" &&
  Number.isSafeInteger((value as AgentTabRef).generation);

/** Per-port cache of the last finalized observation per tab, powering observe({ diff: true }). */
const lastObservedByPort = new WeakMap<AutomationPort, Map<string, Observation>>();

function isObservation(value: Record<string, unknown>): value is Record<string, unknown> & Observation {
  return Array.isArray(value["elements"]) && Array.isArray(value["frames"]) && typeof value["surfaceGeneration"] === "number";
}

function observedCacheKey(tabRef: AgentTabRef): string {
  return `${tabRef.threadId}\u0000${tabRef.tabId}\u0000${tabRef.generation}`;
}

function getLastObserved(port: AutomationPort, tabRef: AgentTabRef): Observation | null {
  return lastObservedByPort.get(port)?.get(observedCacheKey(tabRef)) ?? null;
}

function setLastObserved(port: AutomationPort, tabRef: AgentTabRef, obs: Observation): void {
  let byTab = lastObservedByPort.get(port);
  if (!byTab) {
    byTab = new Map();
    lastObservedByPort.set(port, byTab);
  }
  byTab.set(observedCacheKey(tabRef), obs);
}

function clearLastObserved(port: AutomationPort, tabRef: AgentTabRef): void {
  lastObservedByPort.get(port)?.delete(observedCacheKey(tabRef));
}

/** A read's value without the port's delivery bookkeeping, or null when it does not fit a reply. */
function readValue(result: Record<string, unknown>): Record<string, unknown> | null {
  const { delivery: _delivery, ...value } = result;
  return Buffer.byteLength(JSON.stringify(value), "utf8") <= SCREEN_RELAY_VALUE_MAX_BYTES ? value : null;
}

/** The tab event the host follows (state and lease_lost); cdp and overflow stay on the desktop. */
export function eventFrame(threadKey: string, event: AutomationEvent): Record<string, unknown> | null {
  if (event.kind === "state") {
    // These updates do not change ownership or tab generation. Keeping them local avoids
    // repeating a sticky human owner report without changing the relay wire contract.
    if (event.ownerReport === false) return null;
    return {
      type: "screen_tab_event",
      threadKey,
      tabRef: event.ref,
      kind: "state",
      controller: event.controller,
      ...(event.reset ? { reset: event.reset } : {}),
      navPhase: event.nav.phase,
      canGoBack: event.nav.canGoBack,
      canGoForward: event.nav.canGoForward,
      surfaceGeneration: event.surfaceGeneration,
    };
  }
  if (event.kind === "lease_lost") return { type: "screen_tab_event", threadKey, tabRef: event.ref, kind: "lease_lost" };
  return null;
}

/**
 * Serves one screen_tab_request through the thread's port. Exported for tests; the relay calls it per frame.
 * deadline is the frame's arrival time plus its budgetMs.
 */
export async function serveRequest(
  port: AutomationPort,
  id: string,
  request: Record<string, unknown>,
  deadline: number,
  now: () => number,
  log?: (message: string) => void,
): Promise<Outcome> {
  let modules: ScreenTabModules;
  try {
    modules = await loadScreenTabModules();
  } catch (cause) {
    log?.(`screen relay: the tab operations failed to load: ${String(cause)}`);
    // Past the budget (or cancelled) it is still expired, so the relay remembers the id and never serves a repeat.
    return refused(now() >= deadline ? "expired" : "unavailable");
  }
  const [{ EFFECTING_OPS, KNOWN_OPS, serveExtendedTabOp, serveOpenWithProfileOp, serveTablessOp }, { attachVerification, captureActionSnapshot, capturePostActionSnapshot, classifyBrowserActionOutcome }] = modules;
  const op = servedOp(request, KNOWN_OPS);
  const tabRef = request["tabRef"];
  const url = request["url"];
  if (op === null) return refused("unsupported_op");
  // The last check before anything is dispatched: past the cell's budget nothing is sent.
  if (now() >= deadline) return refused("expired");
  const effecting = EFFECTING_OPS.has(op);
  try {
    switch (op) {
      case "open": {
        if (typeof url !== "string") return refused("params_not_allowed");
        const opened = await port.openAgentTab({ requestId: id, url, deadlineAt: deadline });
        if (isRefusal(opened)) return refused(opened.reason);
        if (isTabRef(opened)) {
          return attachVerification(
            { kind: "ok", tabRef: { threadId: opened.threadId, tabId: opened.tabId, generation: opened.generation } },
            { verdict: "confirmed", evidence: ["observed:tab_opened"] },
          );
        }
        return receiptOutcome(opened);
      }
      case "open_with_profile": {
        const opened = await serveOpenWithProfileOp(port, id, request, deadline);
        if (!("opened" in opened)) return opened;
        const { threadId, tabId, generation } = opened.opened;
        return attachVerification({ kind: "ok", tabRef: { threadId, tabId, generation } }, { verdict: "confirmed", evidence: ["observed:tab_opened"] });
      }
      case "receipt": {
        const requestId = request["requestId"];
        if (typeof requestId !== "string") return refused("params_not_allowed");
        return receiptOutcome(port.receipt(requestId));
      }
      case "list_tabs":
      case "select_tab":
      case "claim_external_tab":
      case "release_claimed_tabs": {
        const tabless = await serveTablessOp(port, op, request, SCREEN_RELAY_VALUE_MAX_BYTES, { id, deadline });
        return tabless ?? refused("unsupported_op");
      }
    }
    if (!isTabRef(tabRef)) return refused("params_not_allowed");
    const held = await heldBack(port, request, tabRef, deadline, now);
    if (held) return refused(held);
    switch (op) {
      case "close": {
        const outcome = receiptOutcome(await port.closeAgentTab(id, tabRef, { deadlineAt: deadline, ...(request["byPerson"] === true ? { byPerson: true } : {}) }));
        if (outcome.kind !== "ok") return outcome;
        clearLastObserved(port, tabRef);
        return attachVerification(outcome, { verdict: "confirmed", evidence: ["observed:tab_closed"] });
      }
      case "navigate": {
        if (typeof url !== "string") return refused("params_not_allowed");
        const canVerify = typeof port.actionProbe === "function" || typeof port.tabStatus === "function";
        const before = canVerify ? await captureActionSnapshot(port, tabRef, { deadline, now }) : null;
        const outcome = receiptOutcome(await port.navigate(id, tabRef, url, { deadlineAt: deadline }));
        if (outcome.kind !== "ok" || !before) return outcome;
        const after = await capturePostActionSnapshot(port, tabRef, { deadline, now });
        return attachVerification(outcome, classifyBrowserActionOutcome("navigate", before, after));
      }
      case "history": {
        const direction = request["direction"];
        if (direction !== "back" && direction !== "forward") return refused("params_not_allowed");
        const canVerify = typeof port.actionProbe === "function" || typeof port.tabStatus === "function";
        const before = canVerify ? await captureActionSnapshot(port, tabRef, { deadline, now }) : null;
        const outcome = receiptOutcome(await port.history(id, tabRef, direction, { deadlineAt: deadline }));
        if (outcome.kind !== "ok" || !before) return outcome;
        const after = await capturePostActionSnapshot(port, tabRef, { deadline, now });
        return attachVerification(outcome, classifyBrowserActionOutcome("history", before, after));
      }
      case "observe": {
        const limits = (request["limits"] ?? {}) as { elements?: unknown; totalChars?: unknown };
        const { interactiveOnly, fullPage, scope, selector, rootRef, diff, query, internal } = request;
        if (query !== undefined && (
          query === null || typeof query !== "object" || Array.isArray(query) ||
          (Object.getPrototypeOf(query) !== Object.prototype && Object.getPrototypeOf(query) !== null) ||
          Object.keys(query).length === 0 ||
          Object.entries(query).some(([key, value]) => !["text", "role", "name"].includes(key) || typeof value !== "string" || value.trim().length === 0 || value.length > 256) || diff === true
        )) return refused("params_not_allowed");
        if (
          (interactiveOnly !== undefined && typeof interactiveOnly !== "boolean") ||
          (fullPage !== undefined && typeof fullPage !== "boolean") ||
          (scope !== undefined && (typeof scope !== "string" || scope.length === 0 || scope.length > 2_048)) ||
          (selector !== undefined && (typeof selector !== "string" || selector.length === 0 || selector.length > 2_048)) ||
          (rootRef !== undefined && (!Number.isSafeInteger(rootRef) || (rootRef as number) <= 0)) ||
          (diff !== undefined && typeof diff !== "boolean")
        ) return refused("params_not_allowed");
        const effectiveScope = typeof scope === "string" ? scope : typeof selector === "string" ? selector : undefined;
        const lowered = {
          ...(Number.isSafeInteger(limits.elements) ? { maxElements: limits.elements as number } : {}),
          ...(Number.isSafeInteger(limits.totalChars) ? { maxTextChars: limits.totalChars as number } : {}),
        };
        const observeOptions = {
          ...(internal === true ? { internal: true } : {}),
          ...(query !== undefined ? { query: query as { text?: string; role?: string; name?: string } } : {}),
          ...(Object.keys(lowered).length ? { limits: lowered } : {}),
          ...(interactiveOnly !== undefined ? { interactiveOnly } : {}),
          ...(fullPage !== undefined ? { fullPage } : {}),
          ...(effectiveScope !== undefined ? { scope: effectiveScope } : {}),
        };
        const observed = await port.observe(tabRef, Object.keys(observeOptions).length ? observeOptions : undefined);
        if (isRefusal(observed)) return refused(observed.reason);
        let value = readValue(observed as unknown as Record<string, unknown>);
        if (value === null) return refused("unavailable");
        if (internal === true) return { kind: "ok", value: await withChallenge(port, tabRef, value) };
        port.primeWitness?.(tabRef);
        if (isObservation(value)) {
          let current: Observation = value;
          if (typeof rootRef === "number") {
            current = scopeObservation(current, { rootBackendNodeId: rootRef });
            value = current as unknown as Record<string, unknown>;
          }
          const previous = getLastObserved(port, tabRef);
          if (query === undefined) setLastObserved(port, tabRef, current);
          if (diff === true) {
            const delta = diffObservations(previous, current);
            const diffPayload: Record<string, unknown> = {
              ...value,
              elements: [...delta.addedElements, ...delta.changedElements],
              diff: {
                full: delta.full,
                baseSurfaceGeneration: delta.baseSurfaceGeneration,
                urlChanged: delta.urlChanged,
                titleChanged: delta.titleChanged,
                unchangedCount: delta.unchangedCount,
                removedBackendNodeIds: delta.removedBackendNodeIds,
                lines: delta.lines,
              },
            };
            if (Buffer.byteLength(JSON.stringify(diffPayload), "utf8") <= SCREEN_RELAY_VALUE_MAX_BYTES) {
              value = diffPayload;
            }
          }
        }
        return { kind: "ok", value: await withChallenge(port, tabRef, value) };
      }
      case "evaluate": {
        const canVerify = typeof port.actionProbe === "function" || typeof port.tabStatus === "function";
        const before = canVerify ? await captureActionSnapshot(port, tabRef, { deadline, now }) : null;
        const outcome = await serveExtendedTabOp({
          port,
          op,
          id,
          tabRef,
          request,
          deadline,
          now,
          maxReplyBytes: SCREEN_RELAY_VALUE_MAX_BYTES,
        });
        if (outcome.kind !== "ok" || !before) return outcome;
        const after = await capturePostActionSnapshot(port, tabRef, { deadline, now });
        const verified = attachVerification(outcome, classifyBrowserActionOutcome("evaluate", before, after));
        if (
          verified.kind === "ok" &&
          verified.value !== undefined &&
          Buffer.byteLength(JSON.stringify(verified.value), "utf8") > SCREEN_RELAY_VALUE_MAX_BYTES
        ) {
          return outcome;
        }
        return verified;
      }
      case "logs": {
        const parsedSince = parseLogsSince(request);
        if (parsedSince === null) return refused("params_not_allowed");
        const logs = await port.logs(tabRef, parsedSince);
        if (isRefusal(logs)) return refused(logs.reason);
        const value = readValue(logs as unknown as Record<string, unknown>);
        return value === null ? refused("unavailable") : { kind: "ok", value };
      }
      default:
        return await serveExtendedTabOp({
          port,
          op,
          id,
          tabRef,
          request,
          deadline,
          now,
          maxReplyBytes: SCREEN_RELAY_VALUE_MAX_BYTES,
        });
    }
  } catch (error) {
    // Dispatch may have begun: an effect may have landed; a read changed nothing.
    log?.(`screen relay op=${op} threw error=${error instanceof Error ? error.name : "Error"}`);
    return effecting ? { kind: "unknown", reason: "lost_channel" } : refused("unavailable");
  }
}

export function createScreenRelay(deps: ScreenRelayDeps) {
  const now = deps.now ?? Date.now;
  const monotonic = deps.monotonic ?? deadlineClock;
  const setTimer = deps.setTimer ?? ((run: () => void, ms: number) => setTimeout(run, ms));
  const clearTimer = deps.clearTimer ?? ((timer: unknown) => clearTimeout(timer as ReturnType<typeof setTimeout>));
  const retry = deps.retryMs ?? { min: 1_000, max: 30_000 };
  const livenessMs = deps.livenessTimeoutMs ?? 90_000;
  let target: ScreenRelayTarget | null = null;
  let socket: RelaySocket | null = null;
  /** Sends the attach on the current connection (set per connection in open()). */
  let attachTo: ((own: RelaySocket) => void) | null = null;
  let timer: unknown = null;
  let livenessTimer: unknown = null;
  let lastHeardAt = 0;
  let backoff = retry.min;
  let attaches = 0;
  let attachReqId: string | null = null;
  let attached = false;
  let hostSupportsCapUpdate = false;
  /** An older host refuses a whole reply that holds a field it does not know. */
  let hostTakesDiagnostics = false;
  /** This connection's list of open agent tabs was sent (listTabs). */
  let tabsListed = false;
  let stopped = false;
  let tabsAvailable = deps.canHostTabs ? deps.canHostTabs() : true;
  let lastSentTabsAvailable: boolean | null = null;
  let pendingTabAvailabilitySync = false;
  /** The host refused this attach (switched off, credential or version): wait for a new host start (a changed target). */
  let refusedTarget = false;
  /** Request ids answered expired (a repeat with a fresh budget stays expired). */
  const expiredIds = new Set<string>();
  /** Per host start and attachment (the id's client part): ids at or below the highest trimmed seq stay expired. */
  const expiredFloor = new Map<string, number>();
  const guideReplies = new Map<string, Promise<GuideOutcome>>();
  const guideFloor = new Map<string, number>();
  let activeGuideId: string | null = null;
  const pendingGuides = new Set<string>();
  let guideGeneration = 0;
  const idParts = relayRequestSeq;
  const rememberExpired = (id: string) => {
    expiredIds.add(id);
    if (expiredIds.size <= EXPIRED_IDS_KEPT) return;
    const oldest = expiredIds.values().next().value as string;
    expiredIds.delete(oldest);
    const parts = idParts(oldest);
    if (parts) expiredFloor.set(parts.client, Math.max(expiredFloor.get(parts.client) ?? 0, parts.seq));
  };
  const knownExpired = (id: string): boolean => {
    if (expiredIds.has(id)) return true;
    const parts = idParts(id);
    // An id the adapter cannot read is never served (fail closed).
    return parts === null || parts.seq <= (expiredFloor.get(parts.client) ?? 0);
  };
  /**
   * Requests being served, by id. The host sends screen_tab_cancel when the cell behind one stopped waiting (Stop,
   * the cell ended): its deadline then counts as passed, here and in the automation port (relayDeadlinePassed), so
   * every check made right before the page is touched refuses the rest synchronously (GOAT 1 #1303). A step already
   * dispatched stays dispatched; the host reports that request as unknown. An id not being served is ignored, and
   * requests still served when the host connection goes are cancelled the same way: nobody waits for them any more.
   */
  const serving = new Map<string, { cancelled: boolean }>();
  const cancelServing = (id: string, entry: { cancelled: boolean }) => {
    entry.cancelled = true;
    cancelRelayRequest(id);
  };
  /** This connection's ports, one per thread, with their event subscriptions. */
  const ports = new Map<string, { readonly port: AutomationPort; readonly off: () => void }>();
  const sentFaviconByTab = new Map<string, string>();

  const closePorts = () => { for (const { port, off } of ports.values()) { off(); port.dispose(); } ports.clear(); };
  const cancelTimer = () => { if (timer !== null) clearTimer(timer); timer = null; };
  const cancelLiveness = () => { if (livenessTimer !== null) clearTimer(livenessTimer); livenessTimer = null; };
  const armLiveness = (own: RelaySocket, delayMs: number) => {
    cancelLiveness();
    if (!Number.isFinite(livenessMs) || livenessMs <= 0 || stopped || socket !== own) return;
    livenessTimer = setTimer(() => {
      livenessTimer = null;
      if (socket !== own || stopped) return;
      const elapsed = monotonic() - lastHeardAt;
      if (elapsed < livenessMs) { armLiveness(own, Math.max(1, livenessMs - elapsed)); return; }
      deps.log("screen relay: host connection went silent; reconnecting");
      drop(); schedule(backoff); backoff = Math.min(backoff * 2, retry.max);
    }, delayMs);
    if (!deps.setTimer) (livenessTimer as { unref?: () => void } | null)?.unref?.();
  };
  const schedule = (ms: number) => { cancelTimer(); timer = setTimer(() => { timer = null; open(); }, ms); };
  const drop = () => {
    cancelLiveness();
    for (const [id, entry] of serving) cancelServing(id, entry);
    guideGeneration++;
    if (activeGuideId !== null) deps.guide?.closePermissionGuide(activeGuideId);
    for (const id of pendingGuides) deps.guide?.closePermissionGuide(id);
    pendingGuides.clear();
    activeGuideId = null;
    guideReplies.clear();
    guideFloor.clear();
    sentFaviconByTab.clear();
    const old = socket;
    socket = null;
    attached = false;
    hostSupportsCapUpdate = false;
    hostTakesDiagnostics = false;
    tabsListed = false;
    attachReqId = null;
    lastSentTabsAvailable = null;
    pendingTabAvailabilitySync = false;
    closePorts();
    if (old) {
      old.onopen = old.onmessage = old.onclose = old.onerror = null;
      try { old.close(); } catch { /* already closed */ }
    }
  };
  const send = (own: RelaySocket, frame: Record<string, unknown>) => {
    if (socket !== own) return;
    try {
      own.send(JSON.stringify(frame));
    } catch {
      // A failed event may have carried a takeover. End the attachment so the host fences it.
      drop();
      schedule(backoff);
      backoff = Math.min(backoff * 2, retry.max);
    }
  };
  const portFor = (own: RelaySocket, threadKey: string): AutomationPort => {
    const existing = ports.get(threadKey);
    if (existing) return existing.port;
    const port = deps.automation.portFor(threadKey);
    const off = port.subscribe((event) => {
      // A lost event may be a takeover: detach the relay so every host owner becomes unknown.
      if (event.kind === "overflow") {
        drop();
        schedule(backoff);
        backoff = Math.min(backoff * 2, retry.max);
        return;
      }
      const frame = eventFrame(threadKey, event);
      if (frame && attached) send(own, frame);
    });
    ports.set(threadKey, { port, off });
    return port;
  };
  /**
   * Names every open agent tab to the host, once per connection, then ends the list by announcing "tabs_listed" on the
   * same connection: the host closes the records of tabs that went while the two were apart. Each listed thread is
   * followed from here on, so a tab that closes before the host asks about its thread is still reported.
   */
  const listTabs = (own: RelaySocket) => {
    for (const { threadKey, event } of deps.automation.openAgentTabs?.() ?? []) {
      portFor(own, threadKey);
      const frame = eventFrame(threadKey, event);
      if (frame) send(own, frame);
      if (socket !== own) return;
    }
    tabsListed = true;
    attachTo?.(own);
  };
  const onRequest = (own: RelaySocket, frame: Record<string, unknown>) => {
    const arrived = monotonic();
    const id = frame["id"];
    const threadKey = frame["threadKey"];
    const budget = frame["budgetMs"];
    const request = frame["request"];
    if (typeof id !== "string" || typeof threadKey !== "string") return;
    const reply = (outcome: Outcome) => {
      // Preserve non-secret locator_error and submission_diagnostics wire-compatibly within the
      // strict ScreenTabOutcome contract (`deny_unknown_fields`):
      // - On `ok`, embed `submission_diagnostics` / `locator_error` inside `value` (open JSON).
      // - On `refused`, encode `locator_error` inside the open-enum `reason` when the host
      //   advertises refusal diagnostics support (`locator_error:v1:<base>:<locator>[:<field_id>]`).
      const wireBase = (() => {
        if (outcome.kind === "ok") {
          const { locator_error, submission_diagnostics, ...rest } = outcome;
          if (
            (submission_diagnostics !== undefined || locator_error !== undefined) &&
            typeof rest.value === "object" &&
            rest.value !== null &&
            !Array.isArray(rest.value)
          ) {
            const valueObj = rest.value as Record<string, unknown>;
            return {
              ...rest,
              value: {
                ...valueObj,
                ...(locator_error !== undefined && valueObj["locator_error"] === undefined
                  ? { locator_error }
                  : {}),
                ...(submission_diagnostics !== undefined && valueObj["submission_diagnostics"] === undefined
                  ? { submission_diagnostics }
                  : {}),
              },
            };
          }
          return rest;
        }
        if (outcome.kind === "refused") {
          const { locator_error, submission_diagnostics: _sd, ...rest } = outcome;
          if (!hostTakesDiagnostics) {
            const { diagnostic: _d, ...known } = rest;
            return known;
          }
          if (locator_error !== undefined) {
            const base = rest.reason;
            let encodedReason = `locator_error:v1:${base}:${locator_error.reason}`;
            if (locator_error.reason === "not_user_visible") {
              const safeFieldId = locator_error.field_id
                .replace(/[^A-Za-z0-9._-]/g, "_")
                .slice(0, 64);
              if (safeFieldId.length > 0) {
                encodedReason = `locator_error:v1:${base}:not_user_visible:${safeFieldId}`;
              }
            }
            return { ...rest, reason: encodedReason };
          }
          return rest;
        }
        const { submission_diagnostics: _sd, ...rest } = outcome;
        return rest;
      })();
      send(own, { type: "screen_tab_reply", id, outcome: wireBase });
    };
    if (!attached || typeof request !== "object" || request === null) {
      reply(refused(attached ? "params_not_allowed" : "not_authorized"));
      return;
    }
    // Track 6A-2: every request carries the person's agent browser policy; one without a valid policy is refused and
    // never replaces the installed one (an older generation is ignored, the installed newer one applies).
    const policy = parseAgentBrowserPolicy(frame["browserPolicy"]);
    if (policy === null) {
      reply(refused("params_not_allowed"));
      return;
    }
    installAgentBrowserPolicy(policy);
    const at = frame["deadlineAtMs"];
    const budgetMs = Number.isSafeInteger(budget) && (budget as number) > 0 ? (budget as number) : 0;
    const wallLeft = Number.isSafeInteger(at) ? (at as number) - now() : 0;
    // Monotonic from arrival; the host's wall clock can only shorten it, and a disagreement larger than the budget
    // (this clock behind the host's, or a step) fails closed.
    const left = wallLeft > budgetMs + 50 ? 0 : Math.min(budgetMs, wallLeft);
    const deadline = arrived + Math.max(0, left);
    // The host never repeats an id it is still waiting for; a repeat is refused and the first keeps its entry.
    if (knownExpired(id) || serving.has(id)) {
      reply(refused("expired"));
      return;
    }
    const port = portFor(own, threadKey);
    const entry = { cancelled: false };
    serving.set(id, entry);
    const clock = () => (entry.cancelled ? Number.POSITIVE_INFINITY : monotonic());
    const reqObj = request as Record<string, unknown>;
    const stepEnds = port.stepStarts?.(reqObj);
    void serveRequest(port, id, reqObj, deadline, clock, deps.log).finally(stepEnds).then((outcome) => {
      if (serving.get(id) === entry) {
        serving.delete(id);
        settleRelayRequest(id);
      }
      if (outcome.kind === "refused" && outcome.reason === "expired") rememberExpired(id);
      if (outcome.kind === "ok" && attached && typeof port.readTabFavicon === "function") {
        const ref = outcome.tabRef ?? (isTabRef(reqObj["tabRef"]) ? reqObj["tabRef"] : null);
        const fav = ref ? port.readTabFavicon(ref) : null;
        if (
          ref &&
          fav &&
          fav.origin.length > 0 &&
          fav.dataUrl.startsWith("data:image/png;base64,") &&
          fav.dataUrl.length <= 12_288
        ) {
          const dedupeKey = `${fav.origin}\0${fav.dataUrl}`;
          if (sentFaviconByTab.get(ref.tabId) !== dedupeKey) {
            if (sentFaviconByTab.size >= 256) sentFaviconByTab.clear();
            sentFaviconByTab.set(ref.tabId, dedupeKey);
            send(own, {
              type: "screen_tab_favicon",
              threadKey,
              tabId: ref.tabId,
              origin: fav.origin,
              dataUrl: fav.dataUrl,
            });
          }
        }
      }
      reply(outcome);
      const desired = deps.canHostTabs ? deps.canHostTabs() : tabsAvailable;
      if (hostSupportsCapUpdate && (pendingTabAvailabilitySync || desired !== lastSentTabsAvailable) && serving.size === 0 && socket === own && attached && attachReqId === null) {
        pendingTabAvailabilitySync = false;
        if (desired !== lastSentTabsAvailable) attachTo?.(own);
      }
    });
  };
  const onGuide = (own: RelaySocket, frame: Record<string, unknown>) => {
    const arrived = monotonic();
    const id = frame["id"];
    if (typeof id !== "string") return;
    const reply = (outcome: GuideOutcome) => send(own, { type: "permission_guide_reply", id, outcome });
    const previous = guideReplies.get(id);
    if (previous) { void previous.then(reply); return; }
    const refuse = (reason: string): GuideOutcome => ({ kind: "refused", reason, nothingSent: true });
    const parts = idParts(id);
    if (!parts || parts.seq <= (guideFloor.get(parts.client) ?? 0)) { reply(refuse("expired")); return; }
    const budget = frame["budgetMs"];
    const at = frame["deadlineAtMs"];
    const budgetMs = Number.isSafeInteger(budget) && (budget as number) > 0 ? budget as number : 0;
    const wallLeft = Number.isSafeInteger(at) ? (at as number) - now() : 0;
    const deadline = arrived + Math.max(0, wallLeft > budgetMs + 50 ? 0 : Math.min(budgetMs, wallLeft));
    const permission = frame["permission"];
    const target = frame["target"] as { bundlePath?: unknown; name?: unknown } | null;
    let result: Promise<GuideOutcome>;
    if (monotonic() >= deadline) result = Promise.resolve(refuse("expired"));
    else if (!attached) result = Promise.resolve(refuse("not_authorized"));
    else if (!deps.permissionGuideAvailable) result = Promise.resolve(refuse("unsupported"));
    else if (permission !== "accessibility" && permission !== "screen_recording") result = Promise.resolve(refuse("unsupported"));
    else if (target && typeof target === "object" && Object.keys(target).some((key) => key !== "bundlePath" && key !== "name")) result = Promise.resolve(refuse("unsupported"));
    else if (!target || typeof target.bundlePath !== "string" || target.bundlePath.length > 4096 || !/^\/[\s\S]*\.app$(?![\s\S])/.test(target.bundlePath) || typeof target.name !== "string" || target.name.length > 128 || !/^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029](?:[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$/.test(target.name)) result = Promise.resolve(refuse("not_authorized"));
    else if (!deps.guide) result = Promise.resolve(refuse("unavailable"));
    else {
      try {
        pendingGuides.add(id);
        const generation = guideGeneration;
        result = deps.guide.showPermissionGuide(id, permission === "screen_recording" ? "screen-recording" : permission, "host", { target: { bundlePath: target.bundlePath, name: target.name }, expired: () => monotonic() >= deadline })
          .then((answer): GuideOutcome => { if (generation === guideGeneration) { pendingGuides.delete(id); if ("shown" in answer) activeGuideId = id; } return "shown" in answer ? { kind: "shown" } : "already_granted" in answer ? { kind: "already_granted" } : refuse(answer.reason); }, () => { pendingGuides.delete(id); return refuse("unavailable"); });
      } catch { pendingGuides.delete(id); result = Promise.resolve(refuse("unavailable")); }
    }
    guideReplies.set(id, result);
    if (guideReplies.size > 64) {
      const oldest = guideReplies.keys().next();
      if (!oldest.done) {
        guideReplies.delete(oldest.value);
        const oldParts = idParts(oldest.value);
        if (oldParts) guideFloor.set(oldParts.client, Math.max(guideFloor.get(oldParts.client) ?? 0, oldParts.seq));
      }
    }
    void result.then(reply);
  };
  const onMessage = (own: RelaySocket, data: unknown) => {
    if (socket !== own || typeof data !== "string") return;
    lastHeardAt = monotonic();
    let frame: Record<string, unknown>;
    try {
      frame = JSON.parse(data) as Record<string, unknown>;
    } catch {
      return;
    }
    if (frame === null || typeof frame !== "object") return;
    switch (frame["type"]) {
      case "host_status": {
        if (frame["subId"] !== STATUS_SUB) return;
        if (frame["screenRelayCapUpdate"] === true) {
          hostSupportsCapUpdate = true;
        }
        hostTakesDiagnostics = frame["screenRelayRefusalDiagnostic"] === true;
        if (attached || attachReqId !== null) {
          const desired = deps.canHostTabs ? deps.canHostTabs() : tabsAvailable;
          if (hostSupportsCapUpdate && attached && attachReqId === null && (pendingTabAvailabilitySync || desired !== lastSentTabsAvailable)) {
            pendingTabAvailabilitySync = false;
            if (desired !== lastSentTabsAvailable) attachTo?.(own);
          }
          return;
        }
        if (frame["screenRelay"] === true) {
          attachTo?.(own);
          return;
        }
        deps.log("screen relay: this host does not serve the screen relay; waiting for the next host start");
        drop();
        refusedTarget = true;
        return;
      }
      case "ping":
        send(own, { type: "pong", at: new Date(now()).toISOString() });
        return;
      case "command_result": {
        if (frame["reqId"] !== attachReqId) return;
        attachReqId = null;
        if (frame["ok"] === true) {
          const wasAttached = attached;
          attached = true;
          if (!wasAttached) {
            resetAgentBrowserPolicyFloor();
            backoff = retry.min;
            deps.log("screen relay: attached to the host");
            if (hostSupportsCapUpdate && deps.automation.openAgentTabs) {
              listTabs(own);
              return;
            }
          }
          const desired = deps.canHostTabs ? deps.canHostTabs() : tabsAvailable;
          if (hostSupportsCapUpdate && (pendingTabAvailabilitySync || desired !== lastSentTabsAvailable) && socket === own && attachReqId === null) {
            pendingTabAvailabilitySync = false;
            if (desired !== lastSentTabsAvailable) attachTo?.(own);
          }
          return;
        }
        const given = (frame["error"] as { reason?: unknown } | undefined)?.reason;
        const reason = typeof given === "string" && ATTACH_REFUSALS.has(given) ? given : "refused";
        // Logged once per host start, from a fixed list. not_available (the relay is switched off on this host),
        // not_authorized and version_unsupported all wait for the next host start: no retry loop.
        deps.log(`screen relay: the host refused the attach (${reason}); waiting for the next host start`);
        drop();
        refusedTarget = true;
        return;
      }
      case "screen_tab_request":
        onRequest(own, frame);
        return;
      case "screen_browser_policy": {
        const policy = attached ? parseAgentBrowserPolicy(frame["policy"]) : null;
        if (policy !== null && installAgentBrowserPolicy(policy)) {
          void closeDisallowedAgentTabs([...ports.values()].map((entry) => entry.port), policy, deps.log);
        }
        return;
      }
      case "screen_tab_cancel": {
        const entry = attached && typeof frame["id"] === "string" ? serving.get(frame["id"]) : undefined;
        if (entry) cancelServing(frame["id"] as string, entry);
        return;
      }
      case "show_permission_guide":
        onGuide(own, frame);
        return;
      case "close_permission_guide":
        if (attached && typeof frame["id"] === "string") { deps.guide?.closePermissionGuide(frame["id"]); if (activeGuideId === frame["id"]) activeGuideId = null; }
        return;
    }
  };
  function open(): void {
    cancelTimer();
    if (stopped || target === null || socket !== null) return;
    const current = target;
    let url: URL;
    try {
      url = new URL(current.wsUrl);
      url.searchParams.delete("token");
    } catch {
      deps.log("screen relay: the host address is not a URL");
      return;
    }
    const connectOptions: RelayConnectOptions | undefined =
      current.token.length > 0
        ? { headers: { Authorization: `Bearer ${current.token}` } }
        : undefined;
    let own: RelaySocket;
    try {
      own = deps.connect(url.toString(), connectOptions);
    } catch {
      schedule(backoff);
      backoff = Math.min(backoff * 2, retry.max);
      return;
    }
    socket = own;
    lastHeardAt = monotonic();
    armLiveness(own, livenessMs);
    own.onopen = () => {
      if (socket !== own) return;
      lastHeardAt = monotonic();
      // Attach only after the host says it serves the relay (host_status.screenRelay): a host with the relay off,
      // or one from before the flag, never gets the credential.
      send(own, { type: "subscribe_host_status", subId: STATUS_SUB });
    };
    attachTo = (own2: RelaySocket) => {
      attaches += 1;
      attachReqId = `screen-relay-attach-${attaches}`;
      const canHost = deps.canHostTabs ? deps.canHostTabs() : tabsAvailable;
      tabsAvailable = canHost;
      lastSentTabsAvailable = canHost;
      const capabilities = [
        // blocked_browser_hosts: this desktop enforces the host's agent browser policy (Track 6A-2).
        // browser_capture_redaction: it reads the person's capture setting in that policy.
        // browser_field_writes: it replaces a field's text, selects by index and pastes. browser_holds: it keeps an input down.
        "blocked_browser_hosts", "browser_capture_redaction", "browser_field_writes", "browser_holds",
        ...(deps.permissionGuideAvailable ? ["permission_guide"] : []),
        ...(canHost ? [] : ["tabs_unavailable"]),
        // tab_list: this desktop names its open agent tabs after it attaches; tabs_listed: it has named them all. Only
        // for a host that takes a capability update on the same connection (a new attach would drop the list).
        ...(hostSupportsCapUpdate && deps.automation.openAgentTabs ? ["tab_list"] : []),
        ...(tabsListed ? ["tabs_listed"] : []),
      ];
      send(own2, {
        type: "desktop_screen_attach",
        reqId: attachReqId,
        version: SCREEN_RELAY_VERSION,
        epoch: deps.automation.epoch,
        relayCredential: current.credential,
        machine: deps.machine.slice(0, 256) || "GOAT desktop",
        capabilities,
      });
    };
    own.onmessage = (event) => onMessage(own, event.data);
    own.onerror = () => undefined;
    own.onclose = () => {
      if (socket !== own) return;
      const wasAttached = attached;
      drop();
      if (wasAttached) deps.log("screen relay: connection to the host lost; reconnecting");
      schedule(backoff);
      backoff = Math.min(backoff * 2, retry.max);
    };
  }

  return {
    /** The host to serve (null: none ready). A changed host, token or credential reconnects. */
    update(next: ScreenRelayTarget | null): void {
      const same =
        next !== null && target !== null && next.wsUrl === target.wsUrl && next.token === target.token && next.credential === target.credential;
      if (same) {
        if (socket === null && timer === null && !refusedTarget) open();
        return;
      }
      target = next;
      refusedTarget = false;
      drop();
      cancelTimer();
      backoff = retry.min;
      if (next !== null) open();
    },
    get attached(): boolean {
      return attached;
    },
    /** Updates whether this desktop can host/bootstrap browser tabs and updates capabilities in place when supported (#7090). */
    setTabHostAvailable(available: boolean): void {
      if (available === tabsAvailable && available === lastSentTabsAvailable) return;
      tabsAvailable = available;
      if (stopped || socket === null) return;
      if (!attached || !hostSupportsCapUpdate || attachReqId !== null) {
        pendingTabAvailabilitySync = true;
        return;
      }
      pendingTabAvailabilitySync = false;
      if (available !== lastSentTabsAvailable) attachTo?.(socket);
    },
    /** App quit: close the connection and every port; nothing reconnects. */
    stop(): void {
      stopped = true;
      cancelTimer();
      drop();
    },
  };
}
