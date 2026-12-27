// B029/B031 post-openTab DOM readiness, B097 scroll-settle, and B021/B061 per-tab agent activity tracking helpers.
import type { AgentTab } from "./AutomationAgentTab.ts";
import { landAgentTabInProfile, type AgentTabProfile } from "./AutomationLeapfrogActions.ts";
import {
  deadlineClock,
  failedOpenReason,
  type AgentTabRef,
  type AutomationReceipt,
  type AutomationRefusal,
} from "./AutomationPort.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import type { LiveSession, SessionLookup } from "./AutomationDomHelpers.ts";
import { readTopFrameId } from "./ClickTargetProbe.ts";
import { waitForDomReadyOffMainThread } from "../../screen/offMainThreadWait.ts";

const QUERY_SELECTOR_RETRY_DELAY_MS = 35;
const DOM_READY_RETRY_DELAY_MS = 35;
const DOM_READY_MAX_WAIT_MS = 1_500;
const SCROLL_SETTLE_FRAME_TIMEOUT_MS = 100;
const SETTLE_RAF_AND_MESSAGE_CHANNEL =
  "new Promise((resolve) => { const done = () => { const ch = new MessageChannel(); ch.port1.onmessage = () => resolve(0); ch.port2.postMessage(0); }; if (typeof requestAnimationFrame === 'function') requestAnimationFrame(done); else done(); })";

const TRANSIENT_DOM_NOT_READY_RE =
  /document is not available|cannot find context|execution context was destroyed|could not find node|no node with given id|node with given id does not belong|inspected target navigated or closed|frame was detached|dom agent hasn't been enabled/i;

function isTransientDomNotReadyError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? "");
  return TRANSIENT_DOM_NOT_READY_RE.test(message);
}

async function raceTimeout<T>(work: Promise<T>, ms: number): Promise<{ readonly timedOut: false; readonly value: T } | { readonly timedOut: true }> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      work.then((value) => ({ timedOut: false as const, value })),
      new Promise<{ readonly timedOut: true }>((resolve) => {
        timer = setTimeout(() => resolve({ timedOut: true }), Math.max(1, ms));
      }),
    ]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

function mapSessionError(session: LiveSession): "devtools_open" | "unavailable" | null {
  if (session.isDestroyed()) return null;
  return session.isDevToolsOpened() ? "devtools_open" : "unavailable";
}

const DEEP_SELECTOR_WORLD_NAME = "goat2-deep-selector";
const DEEP_SELECTOR_TIMEOUT_MS = 250;
/** The first match in an open shadow root or in a frame of the page's own origin, outermost first; null past the bounds. */
const DEEP_SELECTOR_SOURCE = `((selector) => {
  const roots = [document];
  let looked = 0;
  for (const root of roots) {
    const match = root === document ? null : root.querySelector(selector);
    if (match) return match;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    for (let el = walker.nextNode(); el; el = walker.nextNode()) {
      if ((looked += 1) > 50000 || roots.length > 512) return null;
      if (el.shadowRoot) roots.push(el.shadowRoot);
      if (el.tagName !== "IFRAME" && el.tagName !== "FRAME") continue;
      const inner = el.contentDocument;
      if (inner && inner.defaultView && inner.defaultView.origin === self.origin) roots.push(inner);
    }
  }
  return null;
})`;

async function querySelectorInNestedRoots(session: LiveSession, selector: string): Promise<number | null> {
  const frameId = await readTopFrameId((method, params) => session.send(method, params));
  if (frameId === null) return null;
  // In a world of its own, so the page cannot answer for its elements.
  const world = (await session.send("Page.createIsolatedWorld", { frameId, worldName: DEEP_SELECTOR_WORLD_NAME })) as { readonly executionContextId?: unknown } | null;
  if (typeof world?.executionContextId !== "number") return null;
  const found = (await session.send("Runtime.evaluate", {
    contextId: world.executionContextId,
    expression: `${DEEP_SELECTOR_SOURCE}(${JSON.stringify(selector)})`,
    returnByValue: false,
    silent: true,
    timeout: DEEP_SELECTOR_TIMEOUT_MS,
  })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly objectId?: string } } | null;
  const objectId = found?.exceptionDetails === undefined ? found?.result?.objectId : undefined;
  if (!objectId) return null;
  const described = (await session.send("DOM.describeNode", { objectId }).finally(() => session.send("Runtime.releaseObject", { objectId }).catch(() => undefined))) as {
    readonly node?: { readonly backendNodeId?: unknown };
  } | null;
  const backendNodeId = described?.node?.backendNodeId;
  return typeof backendNodeId === "number" && backendNodeId > 0 ? backendNodeId : null;
}

/**
 * Retries DOM.querySelector once (35ms) on transient document-not-ready errors; never retries CSS syntax errors. What the
 * document itself does not have is looked for in its open shadow roots and same-origin frames.
 */
export async function querySelectorWithRetry(
  sessionFor: SessionLookup,
  tabId: string,
  selector: string,
): Promise<{ readonly backendNodeId: number | null } | "devtools_open" | "unavailable" | null> {
  const found = await sessionFor(tabId);
  if (found === null || typeof found === "string") return found;
  for (let attempt = 0; attempt < 2; attempt += 1) {
    try {
      const doc = (await found.send("DOM.getDocument", { depth: 0 })) as { root?: { nodeId?: number } };
      const rootNodeId = doc.root?.nodeId;
      if (typeof rootNodeId !== "number" || rootNodeId <= 0) {
        if (attempt === 0 && !found.isDestroyed() && !found.isDevToolsOpened()) {
          await new Promise((resolve) => setTimeout(resolve, QUERY_SELECTOR_RETRY_DELAY_MS));
          continue;
        }
        return { backendNodeId: null };
      }
      const match = (await found.send("DOM.querySelector", { nodeId: rootNodeId, selector })) as { nodeId?: number };
      if (typeof match.nodeId !== "number" || match.nodeId <= 0) return { backendNodeId: await querySelectorInNestedRoots(found, selector).catch(() => null) };
      const described = (await found.send("DOM.describeNode", { nodeId: match.nodeId })) as {
        node?: { readonly backendNodeId?: number };
      };
      const backendNodeId = described.node?.backendNodeId;
      return { backendNodeId: typeof backendNodeId === "number" && backendNodeId > 0 ? backendNodeId : null };
    } catch (error) {
      if (attempt === 0 && !found.isDestroyed() && !found.isDevToolsOpened() && isTransientDomNotReadyError(error)) {
        await new Promise((resolve) => setTimeout(resolve, QUERY_SELECTOR_RETRY_DELAY_MS));
        continue;
      }
      return mapSessionError(found);
    }
  }
  return mapSessionError(found);
}

/** Waits one bounded rAF + MessageChannel turn on the target frame after DOM.scrollIntoViewIfNeeded moved scroll. */
export async function settleAfterScrollFrame(sessionFor: SessionLookup, tabId: string, frameId?: string): Promise<void> {
  const found = await sessionFor(tabId, frameId);
  if (found === null || typeof found === "string") return;
  await found
    .send("Runtime.evaluate", {
      expression: SETTLE_RAF_AND_MESSAGE_CHANNEL,
      awaitPromise: true,
      silent: true,
      timeout: SCROLL_SETTLE_FRAME_TIMEOUT_MS,
    })
    .catch(() => undefined);
}

/** Verifies DOM.getDocument({ depth: 0 }) readiness within a bounded budget before openAgentTab resolves (B029/B031). */
export async function waitForDomDocumentReady(input: {
  readonly tabs: AutomationTabSource;
  readonly runtimeTabId: string;
  readonly openCommitWaitMs: number;
  readonly deadlineAt?: number;
  readonly isCancelled: () => boolean;
}): Promise<"ready" | "not_ready"> {
  if (input.isCancelled()) return "not_ready";
  if (input.tabs.state(input.runtimeTabId)?.navStatus.kind === "LoadFailed") return "ready";
  const remainingDeadline =
    input.deadlineAt === undefined ? input.openCommitWaitMs : Math.max(0, Math.floor(input.deadlineAt - deadlineClock()));
  const readyBudget = Math.min(DOM_READY_MAX_WAIT_MS, input.openCommitWaitMs, remainingDeadline);
  if (readyBudget <= 0) return "not_ready";
  const readyUntil = deadlineClock() + readyBudget;
  const cdpRes = await raceTimeout(input.tabs.cdp(input.runtimeTabId), readyBudget).catch(() => null);
  if (cdpRes === null || cdpRes.timedOut) return "not_ready";
  const session = cdpRes.value;
  if (session === null || typeof session !== "object" || session.devtoolsOpen()) return "not_ready";
  const offThreadBudget = Math.floor(readyUntil - deadlineClock());
  if (offThreadBudget > 0) {
    const offThread = await raceTimeout(waitForDomReadyOffMainThread(session, offThreadBudget), offThreadBudget).catch(() => null);
    if (offThread && !offThread.timedOut && offThread.value === "ready") return "ready";
  }
  while (!input.isCancelled() && !session.devtoolsOpen()) {
    const remaining = Math.floor(readyUntil - deadlineClock());
    if (remaining <= 0) return "not_ready";
    try {
      const sendRes = await raceTimeout(session.send("DOM.getDocument", { depth: 0 }), remaining);
      if (sendRes.timedOut) return "not_ready";
      const doc = sendRes.value as { root?: { nodeId?: unknown } } | null | undefined;
      if (typeof doc?.root?.nodeId === "number" && doc.root.nodeId > 0) return "ready";
    } catch {
      // Transient document-not-ready error; retry within remaining readiness budget.
    }
    const left = Math.floor(readyUntil - deadlineClock());
    if (left <= 0) return "not_ready";
    await new Promise((resolve) => setTimeout(resolve, Math.min(DOM_READY_RETRY_DELAY_MS, left)));
  }
  return "not_ready";
}

type UnknownOpen = Extract<AutomationReceipt, { kind: "unknown" }>;

/** Finalizes an attached agent tab: waits for initial commit, lands profile partition/nav, verifies DOM readiness, and settles the open ledger once. */
export async function finalizeAgentTabOpen(input: {
  readonly settled: AgentTab;
  readonly requestId: string;
  readonly runtimeTabId: string;
  readonly threadKey: string;
  readonly url: string;
  readonly profile?: AgentTabProfile;
  readonly startedAt: number;
  readonly openWaitMs: number;
  readonly openCommitWaitMs: number;
  readonly deadlineAt?: number;
  readonly tabs: AutomationTabSource;
  readonly pendingInitialCommits: Map<string, () => void>;
  readonly isInitialNavSettled: () => boolean;
  readonly isCancelled: () => boolean;
  readonly refOf: () => AgentTabRef;
  readonly now: () => number;
  readonly closeUnready: () => void;
  readonly settleOpen: (outcome: AgentTabRef | AutomationRefusal | UnknownOpen, alive?: boolean) => void;
}): Promise<AgentTabRef | AutomationRefusal | UnknownOpen> {
  const { settled, requestId, runtimeTabId, openWaitMs, openCommitWaitMs, deadlineAt } = input;
  // A profile tab attaches on about:blank, which never reports a committed page: its partition is fixed at attach, so
  // it lands at once (navigate waits for the page and the DOM check below still runs). Others wait for their commit.
  if (!input.profile && !settled.closed && !input.isCancelled() && !input.isInitialNavSettled()) {
    const left = Math.min(
      openCommitWaitMs,
      Math.max(0, openWaitMs - Math.max(0, deadlineClock() - input.startedAt)),
      deadlineAt === undefined ? openCommitWaitMs : Math.max(0, Math.floor(deadlineAt - deadlineClock()) - 500),
    );
    if (left > 0) {
      let commitTimer: ReturnType<typeof setTimeout> | undefined;
      await Promise.race([
        new Promise<void>((resolve) => input.pendingInitialCommits.set(runtimeTabId, resolve)),
        new Promise<void>((resolve) => (commitTimer = setTimeout(resolve, left))),
      ]);
      clearTimeout(commitTimer);
      input.pendingInitialCommits.delete(runtimeTabId);
    }
  }
  const ref = input.refOf();
  const abortUnready = (): UnknownOpen => {
    const wasClosed = settled.closed;
    if (!wasClosed) input.closeUnready();
    input.settleOpen(ref, false);
    return { kind: "unknown", requestId, ref, at: input.now(), reason: wasClosed ? "not_in_ledger" : "lost_channel" };
  };
  if (settled.closed || input.isCancelled()) return abortUnready();
  const navStatus = () => input.tabs.state(runtimeTabId)?.navStatus;
  /** Closes a new tab whose page did not load. A replay of the request answers the same and opens nothing. */
  const abortFailedLoad = (): UnknownOpen | null => {
    const reason = failedOpenReason(navStatus());
    if (reason === null) return null;
    input.closeUnready();
    const failed: UnknownOpen = { kind: "unknown", requestId, at: input.now(), reason };
    input.settleOpen(failed);
    return failed;
  };
  // A page that loaded stays open when a later load of its own fails. A profile tab is still on about:blank here, and
  // its own load below says how it ended.
  const committed = input.profile !== undefined || navStatus()?.kind === "Success";
  const failedFirst = committed ? null : abortFailedLoad();
  if (failedFirst) return failedFirst;
  const landed = input.profile
    ? await landAgentTabInProfile({
        tabs: input.tabs,
        requestId,
        runtimeTabId,
        threadKey: input.threadKey,
        profile: input.profile,
        url: input.url,
        deadlineAt,
        close: input.closeUnready,
      })
    : null;
  if (landed) {
    input.settleOpen(landed);
    return landed;
  }
  if (settled.closed || input.isCancelled()) return abortUnready();
  const domReady = await waitForDomDocumentReady({
    tabs: input.tabs,
    runtimeTabId,
    openCommitWaitMs,
    ...(deadlineAt !== undefined ? { deadlineAt } : {}),
    isCancelled: () => settled.closed || input.isCancelled(),
  });
  if (settled.closed || input.isCancelled()) return abortUnready();
  const failedLate = committed ? null : abortFailedLoad();
  if (failedLate) return failedLate;
  if (domReady === "not_ready") return abortUnready();
  input.settleOpen(ref, true);
  return ref;
}

/** Tracks per-tab active CDP leases and stepsInFlight transitions for 60 Hz renderingActive + throttling holds. */
export function createAgentActivityTracker(deps: {
  readonly agentTabs: ReadonlyMap<string, AgentTab>;
  readonly isDestroyed: () => boolean;
  readonly onChange?: (runtimeTabId: string, active: boolean) => void;
}) {
  const liveLeaseCounts = new Map<string, number>();
  const reported = new Map<string, boolean>();
  const sync = (runtimeTabId: string): void => {
    const tab = deps.agentTabs.get(runtimeTabId);
    const active =
      !deps.isDestroyed() &&
      tab !== undefined &&
      !tab.closed &&
      ((liveLeaseCounts.get(runtimeTabId) ?? 0) > 0 || (tab.stepsInFlight ?? 0) > 0);
    const prev = reported.get(runtimeTabId) ?? false;
    if (active === prev) return;
    if (active) reported.set(runtimeTabId, true);
    else reported.delete(runtimeTabId);
    deps.onChange?.(runtimeTabId, active);
  };
  return {
    sync,
    openLease(runtimeTabId: string): void {
      liveLeaseCounts.set(runtimeTabId, (liveLeaseCounts.get(runtimeTabId) ?? 0) + 1);
      sync(runtimeTabId);
    },
    closeLease(runtimeTabId: string): void {
      const next = (liveLeaseCounts.get(runtimeTabId) ?? 1) - 1;
      if (next > 0) liveLeaseCounts.set(runtimeTabId, next);
      else liveLeaseCounts.delete(runtimeTabId);
      sync(runtimeTabId);
    },
    clearTab(runtimeTabId: string): void {
      liveLeaseCounts.delete(runtimeTabId);
      sync(runtimeTabId);
    },
    clearAll(): void {
      for (const tabId of [...reported.keys()]) {
        reported.delete(tabId);
        deps.onChange?.(tabId, false);
      }
      liveLeaseCounts.clear();
    },
  };
}
