// wait_for for headless tabs. A DOM condition (CSS selector of any element, or text) waits inside the page
// (MutationObserver + animation frame, see @goat2/secret-redaction pageWitness.ts) instead of polling observe();
// role selectors, element refs, points and value conditions keep the observe() poll.
import { redactText, textOverlapsSecret, waitSelectorReadsAttributeText, type PageWaitArgs, type PageWaitResult } from "@goat2/secret-redaction";
import { evaluateCondition, parseRoleSelector, type ScreenTabCondition, type ScreenTabOutcome, type TabNavPhase } from "./observation.ts";
import { sleepWithAbort } from "./screenshotRedaction.ts";
import type { LiveTabHandle } from "./tabActions.ts";

type Checked = { readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: TabNavPhase };

export const DEFAULT_WAIT_FOR_MS = 5000;
const STATUS_POLL_MS = 50;
const MAX_IN_PAGE_FAILURES = 20;

/** The part of a condition the page checks itself, or null when it needs observe() (role, ref, point). */
export function inPageWaitArgs(condition: ScreenTabCondition): Omit<PageWaitArgs, "timeoutMs"> | null {
  const target = condition.target;
  if (target !== undefined && (target.kind !== "selector" || parseRoleSelector(target.selector) !== null)) return null;
  if (target === undefined && condition.text === undefined) return null;
  return {
    ...(target !== undefined ? { selector: target.selector } : {}),
    ...(condition.text !== undefined ? { text: condition.text } : {}),
    ...(target !== undefined && condition.state !== undefined ? { state: condition.state } : {}),
    ...(target !== undefined && condition.enabled !== undefined ? { enabled: condition.enabled } : {}),
    ...(target !== undefined && condition.checked !== undefined ? { checked: condition.checked } : {}),
    ...(target !== undefined && condition.selected !== undefined ? { selected: condition.selected } : {}),
  };
}

async function statusCheck(tab: LiveTabHandle, condition: ScreenTabCondition): Promise<Checked> {
  const summary = await tab.getSummary();
  return evaluateCondition({
    status: { url: summary.url, title: summary.title, navPhase: summary.navPhase },
    condition: {
      ...(condition.loadState !== undefined ? { loadState: condition.loadState } : {}),
      ...(condition.urlIncludes !== undefined ? { urlIncludes: condition.urlIncludes } : {}),
      ...(condition.urlGlob !== undefined ? { urlGlob: condition.urlGlob } : {}),
    },
  });
}

function raceBudget<T>(work: Promise<T>, ms: number, signal?: AbortSignal): Promise<T | null> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => finish(null), Math.max(0, ms));
    const onAbort = () => finish(null);
    function finish(value: T | null) {
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      resolve(value);
    }
    signal?.addEventListener("abort", onAbort, { once: true });
    work.then(finish, () => finish(null));
  });
}

const metValue = (checked: Checked, elapsedMs: number): ScreenTabOutcome => ({
  kind: "ok",
  value: { status: "met", met: true, url: checked.url, title: checked.title, navPhase: checked.navPhase, elapsedMs },
});

const timeoutValue = (checked: Checked, elapsedMs: number, diag: PageWaitResult | null): ScreenTabOutcome => ({
  kind: "ok",
  value: {
    status: "timeout",
    met: false,
    url: checked.url,
    title: checked.title,
    navPhase: checked.navPhase,
    elapsedMs,
    ...(diag?.reason !== undefined ? { reason: diag.reason } : {}),
    ...(diag?.selectorMatched !== undefined ? { selectorMatched: diag.selectorMatched } : {}),
  },
});

export async function executeWaitFor(input: {
  readonly tab: LiveTabHandle;
  readonly condition: ScreenTabCondition;
  readonly timeoutMs: number | undefined;
  readonly deadline: number;
  readonly monotonicNow: () => number;
  readonly signal?: AbortSignal;
  readonly expired: () => boolean;
  /** One full check (status + observe()), the poll step for conditions the page cannot check. */
  readonly checkFull: () => Promise<Checked>;
  readonly isSecretFenced: () => Promise<boolean>;
  /** Values the masking knows for this tab (filled secrets, sensitive field values, cookies); null when unreadable. */
  readonly knownSecrets: () => Promise<ReadonlyArray<string> | null>;
}): Promise<ScreenTabOutcome> {
  const { tab, condition, deadline, monotonicNow, signal, expired } = input;
  const started = monotonicNow();
  const waitBudget = Math.min(input.timeoutMs ?? DEFAULT_WAIT_FOR_MS, Math.max(0, deadline - started));
  const until = started + waitBudget;
  const left = () => Math.min(until, deadline) - monotonicNow();
  if (condition.target?.kind === "selector" && waitSelectorReadsAttributeText(condition.target.selector)) return { kind: "refused", reason: "params_not_allowed" };
  const args = inPageWaitArgs(condition);
  const page = tab.page;
  // A text wait answered in the page must not test it for a secret: after a fill, or for a needle that overlaps a
  // value the masking knows, it stays on observe()'s masked path.
  const textFenced = async (): Promise<boolean> =>
    args?.text !== undefined &&
    ((await input.isSecretFenced()) || textOverlapsSecret(args.text, await input.knownSecrets(), redactText));
  if (args !== null && typeof page.waitConditionInPage === "function" && !(await textFenced())) {
    let diag: PageWaitResult | null = null;
    let failures = 0;
    // The first round always runs, so a zero timeout still checks once.
    for (let first = true; first || left() > 0; first = false) {
      if (expired()) return { kind: "refused", reason: "expired" };
      const status = await statusCheck(tab, condition);
      if (!status.met) {
        if (left() <= 0) break;
        if (!(await sleepWithAbort(Math.min(STATUS_POLL_MS, Math.max(1, left())), signal))) return { kind: "refused", reason: "expired" };
        continue;
      }
      const budget = Math.max(0, left());
      const res = await raceBudget(page.waitConditionInPage({ ...args, timeoutMs: budget }), budget + 100, signal);
      if (expired()) return { kind: "refused", reason: "expired" };
      if (res === null) {
        failures += 1;
        if (failures > MAX_IN_PAGE_FAILURES) break;
        if (!(await sleepWithAbort(25, signal))) return { kind: "refused", reason: "expired" };
        continue;
      }
      diag = res;
      if (!res.met) break;
      // A secret filled while the wait ran fences its answer too: the observe() poll below decides instead.
      if (await textFenced()) {
        failures = MAX_IN_PAGE_FAILURES + 1;
        break;
      }
      const again = await statusCheck(tab, condition);
      if (again.met) return metValue(again, monotonicNow() - started);
    }
    if (expired()) return { kind: "refused", reason: "expired" };
    if (failures <= MAX_IN_PAGE_FAILURES) {
      // Text the page script cannot see (open shadow roots, frames, accessible names) gets one observe() check.
      const last = args.text !== undefined ? await input.checkFull() : await statusCheck(tab, condition);
      if (expired()) return { kind: "refused", reason: "expired" };
      if (last.met && args.text !== undefined) return metValue(last, monotonicNow() - started);
      return timeoutValue({ ...last, met: false }, monotonicNow() - started, diag);
    }
  }
  const maxPolls = Math.ceil(waitBudget / 100) + 2;
  let polls = 0;
  while (true) {
    if (expired()) return { kind: "refused", reason: "expired" };
    const checked = await input.checkFull();
    if (expired()) return { kind: "refused", reason: "expired" };
    if (checked.met) return metValue(checked, monotonicNow() - started);
    polls += 1;
    if (left() <= 0 || polls >= maxPolls) return timeoutValue(checked, monotonicNow() - started, null);
    const slept = await sleepWithAbort(Math.min(100, left()), signal);
    if (!slept || expired()) return { kind: "refused", reason: "expired" };
  }
}
