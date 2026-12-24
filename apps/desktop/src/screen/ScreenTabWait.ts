// wait_for for Desktop browser tabs (S2-05). A DOM condition (CSS selector of any element, or text) waits inside
// the page (port.waitInPage: MutationObserver + animation frame in an isolated world) instead of polling observe()
// every 100 ms; role selectors, element refs, points and value conditions keep the observe() poll.
import { waitSelectorReadsAttributeText, type PageWaitArgs, type PageWaitResult } from "@goat2/secret-redaction";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import {
  checkCondition,
  globMatches,
  isRefusal,
  loadStateMet,
  parseCondition,
  parseRoleSelector,
  refused,
  type ScreenTabCondition,
  type ScreenTabOutcome,
  type ScreenTabTarget,
} from "./ScreenTabVerify.ts";
import { INCOMPLETE_RECORD_GRACE_MS, NETWORK_RECORD_INCOMPLETE, networkIdleOf } from "./ScreenTabNetworkIdle.ts";

const STATUS_POLL_MS = 50;
const MAX_IN_PAGE_FAILURES = 20;
// Refusals that end the wait; any other refusal (a secret fence on a text wait) falls back to the observe() poll.
const FINAL_REFUSALS: ReadonlySet<string> = new Set(["tab_closed", "devtools_open", "expired", "user_in_control", "not_owner", "stale_tab"]);

type Status = { readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: string; readonly reason?: string };

/**
 * The node a CSS-selector target names, for pre/post action verification (one DOM.querySelector). Role selectors and
 * points resolve to nothing here: their verification reads the focused element and the page witness instead.
 */
export async function resolveVerifyNode(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget | null | undefined,
): Promise<{ readonly backendNodeId: number; readonly frameId?: string } | undefined> {
  if (!target) return undefined;
  if (target.kind === "ref") return target.elementRef;
  if (target.kind !== "selector" || parseRoleSelector(target.selector) !== null) return undefined;
  const found = await port.querySelector(tabRef, target.selector);
  return !isRefusal(found) && found.backendNodeId !== null ? { backendNodeId: found.backendNodeId } : undefined;
}

/** The part of a condition the page checks itself, or null when it needs observe() (role, ref, point, value). */
export function inPageWaitArgs(condition: ScreenTabCondition): Omit<PageWaitArgs, "timeoutMs"> | null {
  const target = condition.target;
  if (condition.value !== undefined) return null;
  if (target !== undefined && (target.kind !== "selector" || parseRoleSelector(target.selector) !== null)) return null;
  if (target === undefined && condition.text === undefined) return null;
  const onTarget = target !== undefined;
  return {
    ...(target !== undefined ? { selector: target.selector } : {}),
    ...(condition.text !== undefined ? { text: condition.text } : {}),
    ...(onTarget && condition.state !== undefined ? { state: condition.state } : {}),
    ...(onTarget && condition.enabled !== undefined ? { enabled: condition.enabled } : {}),
    ...(onTarget && condition.checked !== undefined ? { checked: condition.checked } : {}),
    ...(onTarget && condition.selected !== undefined ? { selected: condition.selected } : {}),
  };
}

async function statusCheck(port: AutomationPort, tabRef: AgentTabRef, condition: ScreenTabCondition): Promise<Status | ScreenTabOutcome> {
  const status = await port.tabStatus(tabRef);
  if (isRefusal(status)) return refused(status.reason);
  const idle = await networkIdleOf(port, tabRef, condition.loadState);
  if (isRefusal(idle)) return refused(idle.reason);
  const met =
    idle === "quiet" &&
    (condition.loadState === undefined || loadStateMet(status.navPhase, condition.loadState)) &&
    (condition.urlIncludes === undefined || status.url.includes(condition.urlIncludes)) &&
    (condition.urlGlob === undefined || globMatches(condition.urlGlob, status.url));
  return { met, url: status.url, title: status.title, navPhase: status.navPhase, ...(idle === "incomplete" ? { reason: NETWORK_RECORD_INCOMPLETE } : {}) };
}

/** Whether to stop waiting: the page's earlier requests are unknown and no new document came in the grace time. */
function createIncompleteWatch(now: () => number): (status: Status) => boolean {
  let since: number | null = null;
  return (status) => {
    if (status.reason !== NETWORK_RECORD_INCOMPLETE || status.navPhase !== "loaded") {
      since = null;
      return false;
    }
    since ??= now();
    return now() - since >= INCOMPLETE_RECORD_GRACE_MS;
  };
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

const metValue = (status: Status, elapsedMs: number): ScreenTabOutcome => ({
  kind: "ok",
  value: { status: "met", met: true, url: status.url, title: status.title, navPhase: status.navPhase, elapsedMs },
});

const timeoutValue = (status: Status, elapsedMs: number, diag: PageWaitResult | null): ScreenTabOutcome => ({
  kind: "ok",
  value: {
    status: "timeout",
    met: false,
    url: status.url,
    title: status.title,
    navPhase: status.navPhase,
    elapsedMs,
    ...(status.reason !== undefined ? { reason: status.reason } : diag?.reason !== undefined ? { reason: diag.reason } : {}),
    ...(diag?.selectorMatched !== undefined ? { selectorMatched: diag.selectorMatched } : {}),
  },
});

/** Waits in the page; null hands the wait to the observe() poll (no in-page wait here, or the page kept failing). */
async function waitInPage(input: {
  readonly port: AutomationPort;
  readonly tabRef: AgentTabRef;
  readonly condition: ScreenTabCondition;
  readonly args: Omit<PageWaitArgs, "timeoutMs">;
  readonly until: number;
  readonly deadline: number;
  readonly now: () => number;
  readonly started: number;
}): Promise<ScreenTabOutcome | null> {
  const { port, tabRef, condition, args, until, deadline, now, started } = input;
  if (typeof port.waitInPage !== "function") return null;
  const left = () => Math.min(until, deadline) - now();
  let diag: PageWaitResult | null = null;
  let failures = 0;
  const gaveUp = createIncompleteWatch(now);
  // The first round always runs, so a zero timeout still checks once.
  for (let first = true; first || left() > 0; first = false) {
    const status = await statusCheck(port, tabRef, condition);
    if ("kind" in status) return status;
    if (!status.met) {
      if (left() <= 0 || gaveUp(status)) break;
      await sleep(Math.min(STATUS_POLL_MS, Math.max(1, left())));
      continue;
    }
    const res = await port.waitInPage(tabRef, { ...args, timeoutMs: Math.max(0, left()) }, { deadlineAt: Math.min(until, deadline) });
    if (isRefusal(res)) return FINAL_REFUSALS.has(res.reason) ? refused(res.reason) : null;
    if (res === null) {
      failures += 1;
      if (failures > MAX_IN_PAGE_FAILURES) return null;
      await sleep(25);
      continue;
    }
    diag = res;
    if (!res.met) break;
    const again = await statusCheck(port, tabRef, condition);
    if ("kind" in again) return again;
    if (again.met) return metValue(again, now() - started);
  }
  if (now() >= deadline) return refused("expired");
  // Text the page script cannot see (frames, closed shadow roots, accessible names) gets one observe() check.
  if (args.text !== undefined) {
    const last = await checkCondition(port, tabRef, condition);
    if ("kind" in last) return last;
    return last.met ? metValue(last, now() - started) : timeoutValue(last, now() - started, diag);
  }
  const last = await statusCheck(port, tabRef, condition);
  if ("kind" in last) return last;
  return timeoutValue(last, now() - started, diag);
}

export async function serveWaitForOp(input: {
  readonly port: AutomationPort;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly now: () => number;
  readonly defaultTimeoutMs: number;
}): Promise<ScreenTabOutcome> {
  const { port, tabRef, request, deadline, now } = input;
  const condition = parseCondition(request["condition"]);
  const timeoutMs = request["timeoutMs"];
  if (!condition || (timeoutMs !== undefined && (!Number.isSafeInteger(timeoutMs) || (timeoutMs as number) < 0))) {
    return refused("params_not_allowed");
  }
  if (condition.target?.kind === "selector" && waitSelectorReadsAttributeText(condition.target.selector)) return refused("params_not_allowed");
  const started = now();
  const waitBudget = Math.min(typeof timeoutMs === "number" ? timeoutMs : input.defaultTimeoutMs, Math.max(0, deadline - started));
  const until = started + waitBudget;
  const args = inPageWaitArgs(condition);
  if (args !== null) {
    const inPage = await waitInPage({ port, tabRef, condition, args, until, deadline, now, started });
    if (inPage !== null) return inPage;
  }
  const maxPolls = Math.ceil(waitBudget / 100) + 2;
  let polls = 0;
  const gaveUp = createIncompleteWatch(now);
  while (true) {
    if (now() >= deadline) return refused("expired");
    const checked = await checkCondition(port, tabRef, condition);
    if ("kind" in checked) return checked;
    if (checked.met) {
      return { kind: "ok", value: { status: "met", met: true, url: checked.url, title: checked.title, navPhase: checked.navPhase } };
    }
    polls += 1;
    const left = Math.min(until, deadline) - now();
    if (left <= 0 || polls >= maxPolls || gaveUp(checked)) {
      return { kind: "ok", value: { status: "timeout", met: false, url: checked.url, title: checked.title, navPhase: checked.navPhase, ...(checked.reason !== undefined ? { reason: checked.reason } : {}) } };
    }
    await sleep(Math.min(100, left));
  }
}
