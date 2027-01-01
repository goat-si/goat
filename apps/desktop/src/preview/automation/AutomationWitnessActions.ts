// Text waits and focused-field hashes stay fenced after a secret fill.
import { createHash } from "node:crypto";
import {
  MAX_PAGE_WAIT_MS,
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
import { domSettleExpression, parseDomSettleReply, type DomSettleArgs, type DomSettleStatus } from "@goat2/browser-core/shared/domSettle";
import { deadlineClock, refusal, toAutomationNavState, type AgentTabRef, type AutomationNavState, type AutomationRefusal } from "./AutomationPort.ts";
import { rawNavUrlAndTitle, type ActionContext } from "./AutomationActions.ts";
import { challengeExpression, pageWaitExpression, pageWitnessExpression } from "./AutomationPortShared.ts";
import { createDocIdentityReader, liveOriginOf } from "./AutomationSecretFence.ts";
import { expandRedactedCookies } from "./cookieEligibility.ts";

const WITNESS_READ_MS = 250;
const CHALLENGE_READ_MS = 3_000;
const IN_PAGE_SLACK_MS = 250;
const SETTLE_REPLY_RESERVE_MS = 50;
/** Tries in a row a page may leave unanswered while one document replaces another. */
const MAX_FAILED_SETTLE_RUNS = 20;
const FAILED_SETTLE_RUN_PAUSE_MS = 25;

export interface DomSettleResult {
  readonly status: DomSettleStatus; readonly settled: boolean; readonly elapsedMs: number; readonly mutations: number;
}

export interface ActionProbeOptions {
  readonly focus?: { readonly key: string; readonly pin: boolean };
  readonly backendNodeId?: number;
  readonly frameId?: string;
  readonly readDialog?: boolean;
  readonly readActiveElement?: boolean;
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

export type ChallengeLook = object | string | false;

export interface AutomationWitnessPort {
  /** Told of every request before it is served. What it returns is called when the request is done. */
  stepStarts?(request: Readonly<Record<string, unknown>>): (() => void) | undefined;
  // Retry a null result because navigation can interrupt an in-page wait.
  waitInPage?(ref: AgentTabRef, args: PageWaitArgs, options?: { readonly deadlineAt?: number }): Promise<PageWaitResult | null | AutomationRefusal>;
  domSettle?(ref: AgentTabRef, args: DomSettleArgs, options?: { readonly deadlineAt?: number }): Promise<DomSettleResult | AutomationRefusal>;
  /** Installs the action witness early (after a read), so the next action can tell a quiet page from a busy one. */
  primeWitness?(ref: AgentTabRef): void;
  /** The CAPTCHA or bot challenge a person sees on the page now, or why the page could not be looked at. */
  visibleChallenge?(ref: AgentTabRef): Promise<ChallengeLook>;
}

async function lookForChallenge(ctx: ActionContext, ref: AgentTabRef): Promise<ChallengeLook> {
  // Manager.ts always gives it. Only a port made for a test runs no page scripts.
  if (!ctx.tabs.runInPage) return false;
  // A dialog blocks the page's scripts.
  const dialogOpen = () => ctx.tabs.hasOpenDialog?.(ref.tabId) === true;
  const live = ctx.live(ref);
  if ("kind" in live) return live.reason;
  if (dialogOpen()) return "dialog_open";
  const looked = await ctx.tabs.runInPage(ref.tabId, challengeExpression(), CHALLENGE_READ_MS).catch(() => null);
  if (!looked || typeof looked === "string") return dialogOpen() ? "dialog_open" : (looked ?? "unavailable");
  const shown = looked.value;
  return shown === false || (typeof shown === "object" && shown !== null && "vendor" in shown && typeof shown.vendor === "string") ? shown : "unavailable";
}

export function createWitnessActions(ctx: ActionContext): {
  actionProbe(ref: AgentTabRef, options?: ActionProbeOptions): Promise<ActionProbeResult | AutomationRefusal>;
  waitInPage(ref: AgentTabRef, args: PageWaitArgs, options?: { readonly deadlineAt?: number }): Promise<PageWaitResult | null | AutomationRefusal>;
  domSettle(ref: AgentTabRef, args: DomSettleArgs, options?: { readonly deadlineAt?: number }): Promise<DomSettleResult | AutomationRefusal>;
  primeWitness(ref: AgentTabRef): void;
  visibleChallenge(ref: AgentTabRef): Promise<ChallengeLook>;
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

    visibleChallenge: (ref) => lookForChallenge(ctx, ref),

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
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const raw = rawNavUrlAndTitle(checked.state, checked.tab.url);
      const urlHash = createHash("sha256").update(raw.url).digest("hex").slice(0, 16);
      const navPhase = toAutomationNavState(checked.state.navStatus, checked.state).phase;
      let target: ActionProbeResult["target"];
      if (!isDialogOpen && options?.backendNodeId !== undefined && Number.isSafeInteger(options.backendNodeId) && options.backendNodeId > 0 && ctx.tabs.probeElementState) {
        const probed = await ctx.tabs.probeElementState(ref.tabId, options.backendNodeId, options.frameId, options.focus);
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
        const values = cookies === null ? null : [...known, ...expandRedactedCookies(cookies, redactText).map(({ cookie }) => cookie.value)];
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

    async domSettle(ref, args, options) {
      const runInPage = ctx.tabs.runInPage;
      if (!runInPage) return refusal("unavailable", "In-page waits are not wired on this desktop build.");
      const started = deadlineClock();
      const lastAnswer = (options?.deadlineAt ?? Number.POSITIVE_INFINITY) - SETTLE_REPLY_RESERVE_MS;
      if (started >= lastAnswer) return refusal("expired", "The deadline passed before the browser acted.");
      const until = Math.min(started + args.timeoutMs, lastAnswer);
      const answer = (status: DomSettleStatus, mutations: number): DomSettleResult => ({
        status, settled: status === "settled", elapsedMs: Math.round(deadlineClock() - started), mutations,
      });
      const dialogRefusal = () => refusal("unavailable", "A JavaScript dialog holds the page; answer it first.");
      for (let failedRuns = 0; failedRuns < MAX_FAILED_SETTLE_RUNS; failedRuns += 1) {
        const checked = ctx.live(ref);
        if ("kind" in checked) return checked;
        if (ctx.tabs.hasOpenDialog?.(ref.tabId)) return dialogRefusal();
        const left = Math.floor(until - deadlineClock());
        if (left <= 0) return answer("timeout", 0);
        // One timer covers the session, the isolated world and the script: any of them can stall behind a dialog.
        const dialog = ctx.tabs.waitForDialogOpen?.(ref.tabId);
        let timer: ReturnType<typeof setTimeout> | undefined;
        const ran = await Promise.race([
          runInPage(ref.tabId, domSettleExpression({ ...args, timeoutMs: left }), left + SETTLE_REPLY_RESERVE_MS),
          ...(dialog ? [dialog.promise.then(() => "dialog" as const)] : []),
          new Promise<"late">((resolve) => { timer = setTimeout(() => resolve("late"), left + SETTLE_REPLY_RESERVE_MS / 2); }),
        ]).finally(() => { clearTimeout(timer); dialog?.cancel(); });
        if (ran === "dialog" || ctx.tabs.hasOpenDialog?.(ref.tabId)) return dialogRefusal();
        if (ran === "late") return answer("timeout", 0);
        if (ran === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
        if (ran === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (ran !== "unavailable") {
          primeWitness(ref);
          const reply = parseDomSettleReply(ran.value);
          return reply ? answer(reply.status, reply.mutations) : refusal("unavailable", "The page did not answer the settle check.");
        }
        await new Promise((resolve) => setTimeout(resolve, FAILED_SETTLE_RUN_PAUSE_MS));
      }
      return refusal("unavailable", "The page kept replacing its document.");
    },
  };
}
