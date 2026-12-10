// B029/B031 post-openTab DOM readiness, B097 scroll-settle, and B021/B061 per-tab agent activity tracking helpers.
import type { AgentTab } from "./AutomationAgentTab.ts";
import { deadlineClock } from "./AutomationPort.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import type { LiveSession, SessionLookup } from "./AutomationDomHelpers.ts";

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

/** Retries DOM.querySelector once (35ms) on transient document-not-ready errors; never retries CSS syntax errors. */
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
      if (typeof match.nodeId !== "number" || match.nodeId <= 0) return { backendNodeId: null };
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
  readonly startedAt: number;
  readonly openWaitMs: number;
  readonly openCommitWaitMs: number;
  readonly deadlineAt?: number;
  readonly isCancelled: () => boolean;
}): Promise<"ready" | "not_ready"> {
  if (input.isCancelled() || input.tabs.state(input.runtimeTabId)?.navStatus.kind === "LoadFailed") return "ready";
  const remainingOpen = Math.max(0, input.openWaitMs - Math.max(0, deadlineClock() - input.startedAt));
  const remainingDeadline =
    input.deadlineAt === undefined ? input.openCommitWaitMs : Math.max(0, Math.floor(input.deadlineAt - deadlineClock()));
  if (input.deadlineAt !== undefined && remainingDeadline <= 0) return "not_ready";
  const readyBudget = Math.min(DOM_READY_MAX_WAIT_MS, input.openCommitWaitMs, remainingOpen, remainingDeadline);
  if (readyBudget <= 0) return "ready";
  const readyUntil = deadlineClock() + readyBudget;
  const cdpRes = await raceTimeout(input.tabs.cdp(input.runtimeTabId), readyBudget).catch(() => null);
  if (cdpRes === null || cdpRes.timedOut) return "not_ready";
  const session = cdpRes.value;
  if (session === null || typeof session !== "object" || session.devtoolsOpen()) return "ready";
  while (!input.isCancelled() && !session.devtoolsOpen()) {
    const remaining = Math.floor(readyUntil - deadlineClock());
    if (remaining <= 0) return "not_ready";
    try {
      const sendRes = await raceTimeout(session.send("DOM.getDocument", { depth: 0 }), remaining);
      if (sendRes.timedOut) return "not_ready";
      const doc = sendRes.value as { root?: { nodeId?: unknown; backendNodeId?: unknown } } | null | undefined;
      if (doc && typeof doc === "object" && !("root" in doc) && Object.keys(doc).length === 0) return "ready";
      const rootNodeId = doc?.root?.nodeId;
      const rootBackendId = doc?.root?.backendNodeId;
      if ((typeof rootNodeId === "number" && rootNodeId > 0) || (typeof rootBackendId === "number" && rootBackendId > 0)) {
        return "ready";
      }
    } catch {
      // Transient document-not-ready error; retry within remaining readiness budget.
    }
    const left = Math.floor(readyUntil - deadlineClock());
    if (left <= 0) return "not_ready";
    await new Promise((resolve) => setTimeout(resolve, Math.min(DOM_READY_RETRY_DELAY_MS, left)));
  }
  return "ready";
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
