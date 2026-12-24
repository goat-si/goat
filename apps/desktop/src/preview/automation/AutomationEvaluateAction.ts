// Origin-gated evaluate, fetchInTab, and matchElementValue actions extracted from AutomationActions.ts
// to keep every desktop automation module strictly under 600 lines.
import { checkBlockedEvaluateExpression } from "@goat2/secret-redaction";
import {
  deadlineClock,
  relayDeadlinePassed,
  refusal,
  type AutomationPort,
  type AutomationRefusal,
  type TabFetchResult,
} from "./AutomationPort.ts";
import { DEFAULT_OBSERVATION_LIMITS } from "./Observation.ts";
import { maskAndAdmitJsonValue } from "./AutomationEvaluateResult.ts";
import { createSecretRefresher } from "./AutomationSecretRefresh.ts";
import { createDocIdentityReader, liveOriginOf } from "./AutomationSecretFence.ts";
import { preparePdfFetchText } from "../../screen/InlinePdfRead.ts";
import { maskAndAdmitStrings, type ActionContext } from "./AutomationActions.ts";

const MAX_EVALUATE_CHARS = 16_384;
const MAX_EVALUATE_TIMEOUT_MS = 5_000;
const MAX_FETCH_TIMEOUT_MS = 15_000;

export function createEvaluateAndFetchActions(
  ctx: ActionContext,
): Pick<AutomationPort, "evaluate" | "fetchInTab" | "matchElementValue"> {
  const refreshSecrets = createSecretRefresher(ctx);
  const readDoc = createDocIdentityReader(ctx.tabs);
  const historyWired = typeof ctx.tabs.mainFrameHistoryEntryId === "function";

  return {
    async evaluate(requestId, ref, expression, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      if (typeof expression !== "string" || expression.length === 0 || expression.length > MAX_EVALUATE_CHARS) {
        return { receipt: refusal("params_not_allowed", "evaluate expression must be 1..16384 characters.") };
      }
      const verdict = checkBlockedEvaluateExpression(expression);
      if (verdict.blocked) return { receipt: refusal("redaction_refused", verdict.reason) };
      if (!ctx.tabs.evaluateExpression) return { receipt: refusal("unavailable", "evaluate is not wired on this desktop build.") };
      const initialOrigin = liveOriginOf(checked.state, checked.tab.url);
      return ctx.fence.withOriginGate(ctx.threadKey, initialOrigin, async () => {
        const gated = ctx.live(ref);
        if ("kind" in gated) return { receipt: gated };
        const gatedOrigin = liveOriginOf(gated.state, gated.tab.url);
        if (gatedOrigin !== initialOrigin) {
          return { receipt: refusal("unavailable", "The tab navigated to a different origin before evaluate ran; retry the call.") };
        }
        if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, gatedOrigin, readDoc, historyWired)) {
          return { receipt: refusal("redaction_refused", "evaluate is unavailable after filling a secret until the filled page navigates to a new document or closes.") };
        }
        const reservation = ctx.ledger().reserve(requestId, `evaluate|${ref.tabId}|${expression}`);
        if (reservation.kind !== "new") return { receipt: reservation.receipt };
        if (relayDeadlinePassed(requestId, options?.deadlineAt)) {
          return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
        }
        try {
          const preRefresh = await refreshSecrets(ref);
          if (preRefresh) return { receipt: ctx.ledger().settle(requestId, preRefresh) };
        } catch {
          return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "The page secrets could not be read for masking.")) };
        }
        if (relayDeadlinePassed(requestId, options?.deadlineAt)) {
          return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
        }
        const rechecked = ctx.live(ref);
        if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
        const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
        if (blocked) return { receipt: ctx.ledger().settle(requestId, blocked) };
        const evalOrigin = liveOriginOf(rechecked.state, rechecked.tab.url);
        if (evalOrigin !== initialOrigin) {
          return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "The tab navigated to a different origin before evaluate ran; retry the call.")) };
        }
        if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, evalOrigin, readDoc, historyWired)) {
          return { receipt: ctx.ledger().settle(requestId, refusal("redaction_refused", "evaluate is unavailable after filling a secret until the filled page navigates to a new document or closes.")) };
        }
        // R2-P1-2 & R3-P1-1: taint this document AND every live same-origin tab (loaderId + historyEntryId) before JS runs.
        const taintedTabIds = new Set<string>([ref.tabId]);
        if (evalOrigin !== null) {
          for (const [runtimeTabId, tab] of ctx.agentTabs) {
            if (tab.threadKey !== ctx.threadKey || tab.closed) continue;
            const st = ctx.tabs.state(runtimeTabId);
            if (st && liveOriginOf(st, tab.url) === evalOrigin) taintedTabIds.add(runtimeTabId);
          }
        }
        const taintedDocs = await Promise.all(
          [...taintedTabIds].map(async (runtimeTabId) => ({ runtimeTabId, ...(await readDoc(runtimeTabId)) })),
        );
        ctx.fence.recordEvaluate({ threadKey: ctx.threadKey, origin: evalOrigin, runtimeTabId: ref.tabId, historyWired, docs: taintedDocs });
        const requestedTimeout = Math.min(Math.max(100, Math.floor(options?.timeoutMs ?? MAX_EVALUATE_TIMEOUT_MS)), MAX_EVALUATE_TIMEOUT_MS);
        const remainingMs = options?.deadlineAt !== undefined ? Math.max(100, Math.floor(options.deadlineAt - deadlineClock())) : requestedTimeout;
        const effectiveTimeoutMs = Math.min(requestedTimeout, remainingMs);
        const unknownAfterDispatch = () => {
          ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "evaluate", ctx.now());
          return { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }) };
        };
        try {
          const evalFn = ctx.tabs.evaluateExpression;
          if (!evalFn) return unknownAfterDispatch();
          // The documents above were read one after another: the tab may have gone back to the person meanwhile.
          const last = ctx.live(ref);
          if ("kind" in last) return { receipt: ctx.ledger().settle(requestId, last) };
          const prevEffectStartedAt = rechecked.tab.lastEffectStartedAt;
          const evalStartedAt = ctx.now();
          rechecked.tab.lastEffectAt = evalStartedAt;
          rechecked.tab.lastEffectStartedAt = evalStartedAt;
          const evaluated = await evalFn(ref.tabId, expression, effectiveTimeoutMs);
          if (evaluated === "devtools_open" || evaluated === "expired" || evaluated === "unavailable" || evaluated === null) return unknownAfterDispatch();
          if ("error" in evaluated) {
            return {
              receipt: ctx.ledger().settle(
                requestId,
                evaluated.syntaxError
                  ? refusal("evaluation_failed", "The JavaScript expression had a syntax error and did not run.")
                  : { kind: "unknown", requestId, ref, at: ctx.now(), reason: "evaluation_failed" },
              ),
            };
          }
          if (evaluated.readOnly === true && prevEffectStartedAt !== undefined) rechecked.tab.lastEffectStartedAt = prevEffectStartedAt;
          // R2-P3-1: defense-in-depth post-evaluate fence check; withhold result as unknown if raced.
          const postLive = ctx.live(ref);
          if ("kind" in postLive) return unknownAfterDispatch();
          const postOrigin = liveOriginOf(postLive.state, postLive.tab.url);
          if (postOrigin !== evalOrigin) {
            ctx.fence.recordEvaluate({
              threadKey: ctx.threadKey,
              origin: postOrigin,
              runtimeTabId: ref.tabId,
              historyWired,
              docs: [{ runtimeTabId: ref.tabId, ...(await readDoc(ref.tabId)) }],
            });
          }
          if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, postOrigin, readDoc, historyWired)) {
            return unknownAfterDispatch();
          }
          const postRefresh = await refreshSecrets(ref);
          if (postRefresh) {
            return postRefresh.reason === "redaction_refused" || postRefresh.reason === "redaction_history_lost"
              ? { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: postRefresh.reason }) }
              : unknownAfterDispatch();
          }
          const masked = maskAndAdmitJsonValue(ctx.sessions, ctx.threadKey, evaluated.value);
          if ("kind" in masked) {
            return masked.reason === "redaction_refused" || masked.reason === "redaction_history_lost"
              ? { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: masked.reason }) }
              : unknownAfterDispatch();
          }
          const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
          return {
            receipt,
            result: masked.value,
            ...(evaluated.readOnly === true ? { readOnly: true as const } : {}),
            ...(masked.truncation !== undefined ? { truncation: masked.truncation } : {}),
          };
        } catch {
          return unknownAfterDispatch();
        }
      });
    },

    async fetchInTab(ref, url, options): Promise<TabFetchResult | AutomationRefusal> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const format = options?.format ?? "markdown";
      if (format !== "markdown" && format !== "text") return refusal("params_not_allowed", "fetch format must be markdown or text.");
      if (options?.maxChars !== undefined && (!Number.isSafeInteger(options.maxChars) || options.maxChars < 1)) {
        return refusal("params_not_allowed", "fetch maxChars must be a positive integer.");
      }
      let parsed: URL;
      try { parsed = new URL(url); } catch { return refusal("params_not_allowed", "fetch url must be a valid http(s) URL."); }
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return refusal("params_not_allowed", "fetch url must use http or https.");
      if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) return refusal("expired", "The deadline passed before the browser acted.");
      if (!ctx.tabs.fetchInTab) return refusal("unavailable", "fetch is not wired on this desktop build.");
      const initialOrigin = liveOriginOf(checked.state, checked.tab.url);
      return ctx.fence.withOriginGate(ctx.threadKey, initialOrigin, async () => {
        const gated = ctx.live(ref);
        if ("kind" in gated) return gated;
        const gatedOrigin = liveOriginOf(gated.state, gated.tab.url);
        if (gatedOrigin !== initialOrigin) return refusal("unavailable", "The tab navigated to a different origin before fetch ran; retry the call.");
        if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, gatedOrigin, readDoc, historyWired)) {
          return refusal("redaction_refused", "fetch is unavailable after filling a secret until the filled page navigates to a new document or closes.");
        }
        const preRefresh = await refreshSecrets(ref);
        if (preRefresh) return preRefresh;
        const remainingMs = options?.deadlineAt !== undefined ? Math.max(100, Math.floor(options.deadlineAt - deadlineClock())) : MAX_FETCH_TIMEOUT_MS;
        const last = ctx.live(ref);
        if ("kind" in last) return last;
        const fetchFn = ctx.tabs.fetchInTab;
        if (!fetchFn) return refusal("unavailable", "fetch is not wired on this desktop build.");
        const fetched = await fetchFn(ref.tabId, parsed.toString(), { format, timeoutMs: Math.min(MAX_FETCH_TIMEOUT_MS, remainingMs) });
        if (fetched === "params_not_allowed") return refusal("params_not_allowed", "fetch url is not allowed.");
        if (fetched === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (fetched === "expired") return refusal("expired", "The fetch request timed out.");
        if (fetched === "unavailable") return refusal("unavailable", "The fetch request could not be completed.");
        if (fetched === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
        const postLive = ctx.live(ref);
        if ("kind" in postLive) return postLive;
        if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, liveOriginOf(postLive.state, postLive.tab.url), readDoc, historyWired)) {
          return refusal("redaction_refused", "fetch is unavailable after filling a secret until the filled page navigates to a new document or closes.");
        }
        const postRefresh = await refreshSecrets(ref);
        if (postRefresh) return postRefresh;
        if (fetched.kind === "fetch_error") {
          const masked = maskAndAdmitStrings(ctx.sessions, ctx.threadKey, [parsed.toString()], DEFAULT_OBSERVATION_LIMITS.maxUrlChars, DEFAULT_OBSERVATION_LIMITS.maxUrlChars);
          if ("kind" in masked) return masked;
          return { url: masked[0] ?? "", status: 0, ok: false, contentType: "", format, text: "", truncated: false, detail: fetched.detail };
        }
        const cap = options?.maxChars ?? DEFAULT_OBSERVATION_LIMITS.maxTextChars;
        // A PDF answers its extracted text (never the raw file), extracted before masking so its text is masked too.
        const prepared = preparePdfFetchText(fetched.contentType, fetched.text, fetched.byteLength, fetched.truncated);
        const masked = maskAndAdmitStrings(ctx.sessions, ctx.threadKey, [fetched.url, fetched.contentType, prepared.text], Math.max(DEFAULT_OBSERVATION_LIMITS.maxUrlChars, cap), Math.max(DEFAULT_OBSERVATION_LIMITS.maxTextChars, cap + DEFAULT_OBSERVATION_LIMITS.maxUrlChars));
        if ("kind" in masked) return masked;
        let text = masked[2] ?? "";
        let truncated = fetched.truncated || prepared.truncated === true;
        if (options?.maxChars !== undefined && text.length > options.maxChars) { text = text.slice(0, options.maxChars); truncated = true; }
        return { url: masked[0] ?? "", status: fetched.status, ok: fetched.ok, contentType: masked[1] ?? "", format, text, truncated, ...(prepared.byteLength !== undefined ? { byteLength: prepared.byteLength } : {}), ...(prepared.pdf !== undefined ? { pdf: prepared.pdf } : {}) };
      });
    },

    async matchElementValue(ref, backendNodeId, expectedValue, frameId) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0) {
        return refusal("params_not_allowed", "matchElementValue requires a valid backendNodeId.");
      }
      if (!ctx.tabs.matchElementValue) return refusal("unavailable", "Element value matching is not wired on this desktop build.");
      const initialOrigin = liveOriginOf(checked.state, checked.tab.url);
      return ctx.fence.withOriginGate(ctx.threadKey, initialOrigin, async () => {
        const liveNow = ctx.live(ref);
        if ("kind" in liveNow) return liveNow;
        const currentOrigin = liveOriginOf(liveNow.state, liveNow.tab.url);
        if (currentOrigin !== initialOrigin) {
          return refusal("unavailable", "The tab navigated to a different origin before value matching ran; retry the call.");
        }
        if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, currentOrigin, readDoc, historyWired)) {
          return refusal("redaction_refused", "Value matching is unavailable after filling a secret until the filled page navigates to a new document or closes.");
        }
        if (await ctx.fence.isNodeSecretFilled(ref.tabId, backendNodeId, readDoc, historyWired)) {
          return refusal("redaction_refused", "Value matching is refused on a secret-filled field.");
        }
        const matchFn = ctx.tabs.matchElementValue;
        if (!matchFn) return refusal("unavailable", "Element value matching is not wired on this desktop build.");
        const res = await matchFn(ref.tabId, backendNodeId, expectedValue, frameId);
        if (res === "redaction_refused") return refusal("redaction_refused", "Value matching is refused on a sensitive field.");
        if (res === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (res === "unavailable") return refusal("unavailable", "Element value check failed.");
        if (res === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
        const recheck = ctx.live(ref);
        if ("kind" in recheck) return recheck;
        return res;
      });
    },
  };
}
