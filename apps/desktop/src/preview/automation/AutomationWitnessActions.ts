// Page witness port actions (split out of AutomationActions.ts): actionProbe, the non-admitting pre/post state probe
// for S2-19 / BD-213 verification, now with the single-hop in-page action witness, and waitInPage, the in-page DOM wait.
// Both return booleans, counters and hashes only; text waits and focused-field hashes stay fenced after a secret fill.
import { createHash } from "node:crypto";
import {
  MAX_PAGE_WAIT_MS,
  pageWaitExpression,
  pageWitnessExpression,
  parsePageActionWitness,
  parsePageWaitResult,
  redactText,
  textOverlapsSecret,
  type PageActionWitness,
  type PageActiveElement,
  type PageWaitArgs,
  type PageWaitResult,
  type PageWitnessArgs,
} from "@goat2/secret-redaction";
import { deadlineClock, refusal, toAutomationNavState, type AgentTabRef, type AutomationNavState, type AutomationRefusal } from "./AutomationPort.ts";
import { rawNavUrlAndTitle, type ActionContext } from "./AutomationActions.ts";
import { createDocIdentityReader, liveOriginOf } from "./AutomationSecretFence.ts";
import { shouldRedactCookie } from "./cookieEligibility.ts";

/** A witness read waits at most this long on top of its settle window (a blocked page must not stall an action). */
const WITNESS_READ_MS = 250;
/** Host-side slack over the in-page wait's own timeout. */
const IN_PAGE_SLACK_MS = 250;

export interface ActionProbeOptions {
  readonly backendNodeId?: number;
  readonly frameId?: string;
  readonly readDialog?: boolean;
  /** Read the focused element's hashes (skipped while the page is behind a secret fence). */
  readonly readActiveElement?: boolean;
  /** Read (and on first use install) the in-page action witness; settleMs waits for the first change. */
  readonly witness?: PageWitnessArgs;
}

export interface ActionProbeResult {
  readonly urlHash: string; readonly surfaceGeneration: number; readonly navPhase: AutomationNavState["phase"];
  readonly dialogOpen?: boolean;
  readonly target?: {
    readonly exists: boolean; readonly checked?: boolean; readonly filled?: boolean;
    readonly selectedHash?: string; readonly states?: ReadonlyArray<string>; readonly textHash?: string; readonly valueHash?: string;
  };
  readonly witness?: Omit<PageActionWitness, "activeElement">;
  readonly activeElement?: PageActiveElement | null;
}

export interface AutomationWitnessPort {
  /**
   * DOM wait checked inside the page (isolated world, MutationObserver + animation frame): a CSS selector of any
   * element and/or normalized rendered text. null when the document went away mid-wait (a navigation): wait again.
   */
  waitInPage?(ref: AgentTabRef, args: PageWaitArgs, options?: { readonly deadlineAt?: number }): Promise<PageWaitResult | null | AutomationRefusal>;
  /** Installs the action witness early (after a read), so the next action can tell a quiet page from a busy one. */
  primeWitness?(ref: AgentTabRef): void;
}

export function createWitnessActions(ctx: ActionContext): {
  actionProbe(ref: AgentTabRef, options?: ActionProbeOptions): Promise<ActionProbeResult | AutomationRefusal>;
  waitInPage(ref: AgentTabRef, args: PageWaitArgs, options?: { readonly deadlineAt?: number }): Promise<PageWaitResult | null | AutomationRefusal>;
  primeWitness(ref: AgentTabRef): void;
} {
  const readDoc = createDocIdentityReader(ctx.tabs);
  const historyWired = typeof ctx.tabs.mainFrameHistoryEntryId === "function";
  const fenced = (ref: AgentTabRef, checked: Exclude<ReturnType<ActionContext["live"]>, AutomationRefusal>) =>
    ctx.fence.isFenced(ref.tabId, ctx.threadKey, liveOriginOf(checked.state, checked.tab.url), readDoc, historyWired);

  const primeWitness = (ref: AgentTabRef): void => {
    const runInPage = ctx.tabs.runInPage;
    if (!runInPage || "kind" in ctx.live(ref) || ctx.tabs.hasOpenDialog?.(ref.tabId)) return;
    void runInPage(ref.tabId, pageWitnessExpression({}), WITNESS_READ_MS).catch(() => undefined);
  };

  return {
    primeWitness,

    async actionProbe(ref, options) {
      const first = ctx.live(ref);
      if ("kind" in first) return first;
      const isDialogOpen = ctx.tabs.hasOpenDialog ? ctx.tabs.hasOpenDialog(ref.tabId) : false;
      let witness: Omit<PageActionWitness, "activeElement"> | undefined;
      let activeElement: PageActiveElement | null | undefined;
      // An open dialog blocks page scripts, so the witness is not read then (the dialog itself is the evidence).
      if (!isDialogOpen && options?.witness !== undefined && ctx.tabs.runInPage) {
        const readActive = options.readActiveElement === true && !(await fenced(ref, first));
        const settle = Math.max(0, Math.min(options.witness.settleMs ?? 0, 1000));
        const ran = await ctx.tabs.runInPage(ref.tabId, pageWitnessExpression({ ...options.witness, readActiveElement: readActive }), WITNESS_READ_MS + settle);
        const parsed = ran !== null && typeof ran === "object" ? parsePageActionWitness(ran.value) : null;
        if (parsed) {
          const { activeElement: active, ...rest } = parsed;
          witness = rest;
          if (readActive && active !== undefined) activeElement = active;
        }
      }
      // URL, nav phase and target are read after the witness's settle window.
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const raw = rawNavUrlAndTitle(checked.state, checked.tab.url);
      const urlHash = createHash("sha256").update(raw.url).digest("hex").slice(0, 16);
      const navPhase = toAutomationNavState(checked.state.navStatus, checked.state).phase;
      let target: ActionProbeResult["target"];
      if (!isDialogOpen && options?.backendNodeId !== undefined && Number.isSafeInteger(options.backendNodeId) && options.backendNodeId > 0 && ctx.tabs.probeElementState) {
        const probed = await ctx.tabs.probeElementState(ref.tabId, options.backendNodeId, options.frameId);
        if (probed !== null && typeof probed === "object") target = probed;
      }
      const dialogOpen = options?.readDialog && ctx.tabs.hasOpenDialog ? isDialogOpen : undefined;
      ctx.collabGuards?.clearUnknownEffect(ref.tabId);
      return {
        urlHash,
        surfaceGeneration: checked.tab.surfaceGeneration,
        navPhase,
        ...(dialogOpen !== undefined ? { dialogOpen } : {}),
        ...(target !== undefined ? { target } : {}),
        ...(witness !== undefined ? { witness } : {}),
        ...(activeElement !== undefined ? { activeElement } : {}),
      };
    },

    async waitInPage(ref, args, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!ctx.tabs.runInPage) return refusal("unavailable", "In-page waits are not wired on this desktop build.");
      // A text wait answered in the page must not test it for a secret: after a fill, or for a needle that overlaps a
      // value the masking knows (field values, filled secrets, cookies), the wait stays on the masked observe() path.
      const textRefusal = async (): Promise<AutomationRefusal | null> => {
        if (args.text === undefined) return null;
        if (await fenced(ref, checked)) {
          return refusal("redaction_refused", "Text waits are unavailable after filling a secret until the filled page navigates to a new document or closes.");
        }
        const known = ctx.sessions.knownValues(ctx.threadKey);
        if ("kind" in known) return known;
        // Fails closed: cookies that cannot be read keep the wait on the masked path.
        const cookies = ctx.tabs.readCookies ? await ctx.tabs.readCookies(ref.tabId).catch(() => null) : null;
        const values = cookies === null ? null : [...known, ...cookies.filter((c) => shouldRedactCookie(c, redactText)).map((cookie) => cookie.value)];
        return textOverlapsSecret(args.text, values, redactText) ? refusal("redaction_refused", "This text overlaps a secret value, so it is checked on the masked page read.") : null;
      };
      const before = await textRefusal();
      if (before) return before;
      const left = options?.deadlineAt !== undefined ? Math.floor(options.deadlineAt - deadlineClock()) : MAX_PAGE_WAIT_MS;
      if (left <= 0) return refusal("expired", "The deadline passed before the browser acted.");
      const timeoutMs = Math.max(0, Math.min(args.timeoutMs, left, MAX_PAGE_WAIT_MS));
      const ran = await ctx.tabs.runInPage(ref.tabId, pageWaitExpression({ ...args, timeoutMs }), timeoutMs + IN_PAGE_SLACK_MS);
      if (ran === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      if (ran === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (ran === "unavailable") return null;
      primeWitness(ref);
      const result = parsePageWaitResult(ran.value);
      // A secret filled while the wait ran fences its answer too.
      if (result?.met === true && args.text !== undefined) {
        const afterRun = await textRefusal();
        if (afterRun) return afterRun;
      }
      return result;
    },
  };
}
