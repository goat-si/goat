import { checkBlockedEvaluateExpression } from "@goat2/secret-redaction";
import { dispatchHumanInput, executeLiveFrameCapture, isHumanTakeoverActive, releaseHumanControl, takeHumanControl } from "./liveControl.ts";
import { isAllowedNavigationUrl } from "./egressPolicy.ts";
import { buildReadPage, createDynamicSecretRedactor, evaluateCondition, finalizeLogs, finalizeObservation, findByRoleSelector, lowerObservationLimits, mergeDynamicSecrets, parseCondition, parseRoleSelector, parseTarget, redactText, redactUnknownValue, redactUrl, type AgentTabRef, type AgentTabSummary, type DynamicSecretsSnapshot, type LogEntry, type Observation, type ObservedDialog, type ScreenTabCondition, type ScreenTabOutcome, type ScreenTabTarget, type TabNavPhase } from "./observation.ts";
import type { ModifierKey, PageDialogHandle, PageLike } from "./pageAdapter.ts";
import { isTransientNavigationRedactionError, ScreenshotRedactionError } from "./screenshotRedaction.ts";
import { detectHtml5DragSource, dispatchHtml5DragEvents, parsePointArray } from "./tabDrag.ts";
import { executeTabFetch } from "./tabFetch.ts";
import { resolveInlinePdfReadPage } from "./inlinePdf.ts";
import { originOfUrl, readMainFrameLoaderId, type TabGuardStore } from "./tabGuards.ts";
import { executeTabSecretFill } from "./tabSecretFill.ts";
import { stageUploadFiles, trackTabUploadStaging } from "./uploadSecurity.ts";

export { isAllowedNavigationUrl };

export const MAX_REPLY_VALUE_BYTES = 8 * 1024 * 1024 - 64 * 1024;
const MAX_KEY_CHARS = 64;
const MAX_TEXT_CHARS = 65_536;

export const EFFECTING_OPS: ReadonlySet<string> = new Set([
  "open",
  "close",
  "navigate",
  "history",
  "reload",
  "claim",
  "keep",
  "click",
  "hover",
  "type_text",
  "press_key",
  "scroll",
  "set_value",
  "drag",
  "select_text",
  "select",
  "dialog",
  "upload",
  "evaluate",
  "fill_secret",
  "fill_login",
  "fill_card",
]);

export const READ_OPS: ReadonlySet<string> = new Set([
  "observe",
  "logs",
  "receipt",
  "screenshot",
  "live_frame",
  "human_take_control",
  "human_release_control",
  "human_input",
  "verify_state",
  "list_tabs",
  "select_tab",
  "list_popups",
  "adopt_popup",
  "status",
  "read_page",
  "fetch",
  "wait_for",
]);

export const KNOWN_OPS: ReadonlySet<string> = new Set([...EFFECTING_OPS, ...READ_OPS]);

const MODIFIER_KEYS: ReadonlySet<string> = new Set(["alt", "ctrl", "meta", "shift"]);

export interface LiveTabHandle {
  readonly ref: AgentTabRef;
  readonly page: PageLike;
  readonly surfaceGeneration: number;
  readonly navPhase: TabNavPhase;
  readonly canGoBack: boolean;
  readonly canGoForward: boolean;
  readonly kept: boolean;
  readonly keptReason: string | undefined;
  readonly pendingDialog: PageDialogHandle | null;
  readonly lastTitle?: string;
  readonly logs: ReadonlyArray<LogEntry>;
  readonly droppedLogs: number;
  readonly allowLoopbackEgress?: boolean;
  readonly guards?: TabGuardStore;
  bumpSurfaceGeneration?(): void;
  touch(): void;
  setNavState(phase: TabNavPhase, url?: string, title?: string): void;
  recordNavigation(url: string): void;
  stepHistory(direction: "back" | "forward", url: string): void;
  setKept(reason?: string): void;
  clearPendingDialog(): void;
  getSummary(): Promise<AgentTabSummary>;
}

export function refused(reason: string): ScreenTabOutcome {
  return { kind: "refused", reason };
}

export function dispatchedOk(requestId: string, value?: unknown): ScreenTabOutcome {
  return {
    kind: "ok",
    ...(value !== undefined && value !== null ? { value } : {}),
    receipt: { kind: "dispatched", requestId },
  };
}

export function fitsValueBudget(value: unknown): boolean {
  try {
    const serialized = JSON.stringify(value);
    if (typeof serialized !== "string") return false;
    return Buffer.byteLength(serialized, "utf8") <= MAX_REPLY_VALUE_BYTES;
  } catch {
    return false;
  }
}

function parseModifiers(raw: unknown): ReadonlyArray<ModifierKey> | null {
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) return null;
  const out: ModifierKey[] = [];
  for (const item of raw) {
    if (typeof item !== "string" || !MODIFIER_KEYS.has(item)) return null;
    out.push(item as ModifierKey);
  }
  return out;
}

function remainingMs(deadline: number, monotonicNow: () => number): number {
  return Math.max(0, deadline - monotonicNow());
}

function pendingDialogView(dialog: PageDialogHandle | null): ObservedDialog | undefined {
  if (!dialog) return undefined;
  return { type: dialog.type, message: dialog.message };
}

async function readDynamicSecrets(tab: LiveTabHandle): Promise<DynamicSecretsSnapshot | null> {
  const filled = tab.guards?.secretsForThread(tab.ref.threadId) ?? [];
  let collected: DynamicSecretsSnapshot | null = null;
  if (typeof tab.page.collectDynamicSecrets === "function") {
    try {
      collected = await tab.page.collectDynamicSecrets();
    } catch {
      collected = null;
    }
  }
  if (filled.length === 0) return collected;
  return {
    cookies: collected?.cookies ?? [],
    sensitiveValues: [...(collected?.sensitiveValues ?? []), ...filled],
  };
}

async function observeTab(
  tab: LiveTabHandle,
  rawLimits?: { readonly elements?: number; readonly totalChars?: number },
): Promise<Observation> {
  const limits = lowerObservationLimits(rawLimits);
  const dialog = pendingDialogView(tab.pendingDialog);
  if (dialog !== undefined) {
    const filled = tab.guards?.secretsForThread(tab.ref.threadId) ?? [];
    const cookies = typeof tab.page.collectCookies === "function" ? await tab.page.collectCookies().catch(() => []) : [];
    const dynamicRedactor = filled.length > 0 || cookies.length > 0 ? createDynamicSecretRedactor({ cookies, sensitiveValues: filled }) : undefined;
    const url = tab.page.url();
    return finalizeObservation({ ref: tab.ref, surfaceGeneration: tab.surfaceGeneration, url, title: tab.lastTitle ?? "", frames: [{ frameId: "main", parentFrameId: null, url }], elements: [], dialog }, limits, dynamicRedactor);
  }
  const [draft, secrets] = await Promise.all([
    tab.page.collectObservationDraft({
      ref: tab.ref,
      surfaceGeneration: tab.surfaceGeneration,
      maxElements: limits.maxElements,
      ...(dialog ? { dialog } : {}),
    }),
    readDynamicSecrets(tab),
  ]);
  const dynamicRedactor = secrets ? createDynamicSecretRedactor(secrets) : undefined;
  return finalizeObservation(draft, limits, dynamicRedactor);
}

async function resolveTargetBackendId(
  tab: LiveTabHandle,
  target: ScreenTabTarget,
): Promise<{ readonly backendNodeId: number } | ScreenTabOutcome> {
  if (target.kind === "ref") {
    return { backendNodeId: target.elementRef.backendNodeId };
  }
  if (target.kind === "selector") {
    const roleQuery = parseRoleSelector(target.selector);
    if (roleQuery) {
      const obs = await observeTab(tab);
      const match = findByRoleSelector(obs, roleQuery);
      return match ? { backendNodeId: match.backendNodeId } : refused("field_mismatch");
    }
    const id = await tab.page.querySelectorBackendId(target.selector);
    return id !== null ? { backendNodeId: id } : refused("field_mismatch");
  }
  return refused("params_not_allowed");
}

interface EffectState {
  effectStarted: boolean;
}

function failEffect(state: EffectState, reason: string): ScreenTabOutcome {
  return state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : refused(reason);
}

async function resolveTargetPoint(
  tab: LiveTabHandle,
  target: ScreenTabTarget,
  state: EffectState,
  expired: () => boolean,
): Promise<{ readonly x: number; readonly y: number } | ScreenTabOutcome> {
  if (target.kind === "point") {
    return target.point;
  }
  if (target.kind === "ref") {
    if (expired()) return failEffect(state, "expired");
    const pt = await tab.page.getElementCenterByBackendId(target.elementRef.backendNodeId);
    if (!pt) return failEffect(state, "field_mismatch");
    state.effectStarted = true;
    return pt;
  }
  const roleQuery = parseRoleSelector(target.selector);
  if (roleQuery) {
    const obs = await observeTab(tab);
    const match = findByRoleSelector(obs, roleQuery);
    if (!match) return failEffect(state, "field_mismatch");
    if (expired()) return failEffect(state, "expired");
    const pt = await tab.page.getElementCenterByBackendId(match.backendNodeId);
    if (!pt) return failEffect(state, "field_mismatch");
    state.effectStarted = true;
    return pt;
  }
  const id = await tab.page.querySelectorBackendId(target.selector);
  if (id === null) return failEffect(state, "field_mismatch");
  if (expired()) return failEffect(state, "expired");
  const pt = await tab.page.getElementCenterByBackendId(id);
  if (!pt) return failEffect(state, "field_mismatch");
  state.effectStarted = true;
  return pt;
}

async function checkTabCondition(
  tab: LiveTabHandle,
  condition: ScreenTabCondition,
): Promise<{ readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: TabNavPhase }> {
  const summary = await tab.getSummary();
  const needsObserve = condition.text !== undefined || condition.target !== undefined;
  let observation: Observation | undefined;
  let resolvedSelectorNodeId: number | null = null;
  if (needsObserve) {
    observation = await observeTab(tab);
    if (condition.target?.kind === "selector" && !parseRoleSelector(condition.target.selector)) {
      resolvedSelectorNodeId = await tab.page.querySelectorBackendId(condition.target.selector);
    }
  }
  return evaluateCondition({
    status: { url: summary.url, title: summary.title, navPhase: summary.navPhase },
    condition,
    ...(observation ? { observation } : {}),
    resolvedSelectorNodeId,
  });
}

/** Executes one per-tab operation against a live, ownership-verified tab handle. */
export async function executeTabOp(input: {
  readonly tab: LiveTabHandle;
  readonly op: string;
  readonly requestId: string;
  readonly request: Readonly<Record<string, unknown>>;
  readonly deadline: number;
  readonly monotonicNow: () => number;
  readonly allowedUploadRoots?: ReadonlyArray<string>;
  readonly allowLoopbackEgress?: boolean;
}): Promise<ScreenTabOutcome> {
  const { tab, op, requestId, request, deadline, monotonicNow, allowedUploadRoots, allowLoopbackEgress } = input;
  const expired = (): boolean => monotonicNow() >= deadline;

  if (expired()) return refused("expired");
  tab.touch();

  // While paired-person live-view takeover is active on this tab, refuse agent ops fail-closed.
  if (
    isHumanTakeoverActive(tab.page) &&
    op !== "human_take_control" &&
    op !== "human_release_control" &&
    op !== "human_input" &&
    !(op === "live_frame" && request["allowHumanOwner"] === true)
  ) {
    return refused("user_in_control");
  }

  // FA-P1-4: Enforce per-tab ownership, unknown-effect latch, and post-human fresh-observe guard.
  const isMutating = EFFECTING_OPS.has(op);
  if (isMutating && op !== "claim" && op !== "keep" && op !== "close") {
    const blocked = tab.guards?.checkMutationAllowed(tab.ref.tabId, { allowDialogAnswer: op === "dialog" });
    if (blocked !== null && blocked !== undefined) return refused(blocked);
  }

  const outcome = await dispatchTabOpCore(input, expired);
  if (
    isMutating &&
    op !== "claim" &&
    op !== "keep" &&
    op !== "close" &&
    op !== "dialog" &&
    outcome.kind === "unknown"
  ) {
    tab.guards?.latchUnknownEffect(tab.ref.tabId, requestId, op, monotonicNow());
  }
  return outcome;
}

async function dispatchTabOpCore(
  input: {
    readonly tab: LiveTabHandle;
    readonly op: string;
    readonly requestId: string;
    readonly request: Readonly<Record<string, unknown>>;
    readonly deadline: number;
    readonly monotonicNow: () => number;
    readonly allowedUploadRoots?: ReadonlyArray<string>;
    readonly allowLoopbackEgress?: boolean;
  },
  expired: () => boolean,
): Promise<ScreenTabOutcome> {
  const { tab, op, requestId, request, deadline, monotonicNow, allowedUploadRoots, allowLoopbackEgress } = input;
  switch (op) {
    case "navigate": {
      const url = request["url"];
      if (typeof url !== "string" || !isAllowedNavigationUrl(url, { allowLoopback: allowLoopbackEgress ?? true })) {
        return refused("params_not_allowed");
      }
      if (expired()) return refused("expired");
      const beforeUrl = tab.page.url();
      const beforeLoaderId = await readMainFrameLoaderId(tab.page);
      tab.setNavState("loading");
      try {
        await tab.page.goto(url, remainingMs(deadline, monotonicNow));
        const finalUrl = tab.page.url() || url;
        const afterLoaderId = await readMainFrameLoaderId(tab.page);
        const title = await tab.page.title().catch(() => "");
        tab.guards?.onDocumentReplaced(tab.ref.tabId, { beforeUrl, afterUrl: finalUrl, beforeLoaderId, afterLoaderId });
        tab.recordNavigation(finalUrl);
        tab.setNavState("loaded", finalUrl, title);
        return dispatchedOk(requestId);
      } catch {
        tab.setNavState("failed");
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "history": {
      const direction = request["direction"];
      if (direction !== "back" && direction !== "forward") return refused("params_not_allowed");
      if (direction === "back" && !tab.canGoBack) return refused("no_history_entry");
      if (direction === "forward" && !tab.canGoForward) return refused("no_history_entry");
      if (expired()) return refused("expired");
      const beforeUrl = tab.page.url();
      const beforeLoaderId = await readMainFrameLoaderId(tab.page);
      tab.setNavState("loading");
      try {
        const moved =
          direction === "back"
            ? await tab.page.goBack(remainingMs(deadline, monotonicNow))
            : await tab.page.goForward(remainingMs(deadline, monotonicNow));
        const finalUrl = tab.page.url();
        const afterLoaderId = await readMainFrameLoaderId(tab.page);
        const title = await tab.page.title().catch(() => "");
        if (moved || finalUrl !== beforeUrl) {
          tab.guards?.onDocumentReplaced(tab.ref.tabId, { beforeUrl, afterUrl: finalUrl, beforeLoaderId, afterLoaderId });
          tab.stepHistory(direction, finalUrl);
          tab.setNavState("loaded", finalUrl, title);
          return dispatchedOk(requestId);
        }
        tab.setNavState("loaded", finalUrl, title);
        return { kind: "unknown", reason: "lost_channel" };
      } catch {
        tab.setNavState("failed");
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "reload": {
      const ignoreCache = request["ignoreCache"];
      if (ignoreCache !== undefined && typeof ignoreCache !== "boolean") return refused("params_not_allowed");
      if (expired()) return refused("expired");
      const beforeLoaderId = await readMainFrameLoaderId(tab.page);
      tab.setNavState("loading");
      try {
        await tab.page.reload(remainingMs(deadline, monotonicNow));
        const finalUrl = tab.page.url();
        const afterLoaderId = await readMainFrameLoaderId(tab.page);
        const title = await tab.page.title().catch(() => "");
        tab.guards?.onDocumentReplaced(tab.ref.tabId, { beforeLoaderId, afterLoaderId, forceCrossDoc: true });
        tab.setNavState("loaded", finalUrl, title);
        return dispatchedOk(requestId);
      } catch {
        tab.setNavState("failed");
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "claim": {
      const transitioned = tab.guards?.claimByAgent(tab.ref.tabId) === true;
      if (transitioned) tab.bumpSurfaceGeneration?.();
      return dispatchedOk(requestId, { claimed: true, controller: "agent" });
    }

    case "keep": {
      const reason = request["reason"];
      if (reason !== undefined && typeof reason !== "string") return refused("params_not_allowed");
      tab.setKept(reason);
      return dispatchedOk(requestId, {
        kept: true,
        ...(reason !== undefined ? { reason } : {}),
      });
    }

    case "status": {
      const summary = await tab.getSummary();
      tab.guards?.clearUnknownEffect(tab.ref.tabId);
      return { kind: "ok", value: summary };
    }

    case "observe": {
      const rawLimits = request["limits"];
      let limitsArg: { readonly elements?: number; readonly totalChars?: number } | undefined;
      if (rawLimits !== undefined) {
        if (rawLimits === null || typeof rawLimits !== "object" || Array.isArray(rawLimits)) {
          return refused("params_not_allowed");
        }
        const lim = rawLimits as Record<string, unknown>;
        const elements = lim["elements"];
        const totalChars = lim["totalChars"];
        if (elements !== undefined && (typeof elements !== "number" || !Number.isSafeInteger(elements) || elements < 0)) {
          return refused("params_not_allowed");
        }
        if (totalChars !== undefined && (typeof totalChars !== "number" || !Number.isSafeInteger(totalChars) || totalChars < 0)) {
          return refused("params_not_allowed");
        }
        limitsArg = {
          ...(elements !== undefined ? { elements } : {}),
          ...(totalChars !== undefined ? { totalChars } : {}),
        };
      }
      const obs = await observeTab(tab, limitsArg);
      tab.guards?.markObserved(tab.ref.tabId);
      if (!fitsValueBudget(obs)) return refused("unavailable");
      return { kind: "ok", value: obs, ...(obs.truncated ? { truncated: true } : {}) };
    }

    case "read_page": {
      const maxChars = request["maxChars"];
      if (maxChars !== undefined && (typeof maxChars !== "number" || !Number.isSafeInteger(maxChars) || maxChars < 1)) {
        return refused("params_not_allowed");
      }
      const obs = await observeTab(tab, maxChars !== undefined ? { totalChars: maxChars + 16_384 } : undefined);
      tab.guards?.markObserved(tab.ref.tabId);
      const page = await resolveInlinePdfReadPage({
        obs,
        page: buildReadPage(obs, maxChars),
        ...(maxChars !== undefined ? { maxChars } : {}),
        isSecretFenced: async () => Boolean(tab.guards?.isSecretFenced(tab.ref.tabId, await readMainFrameLoaderId(tab.page), originOfUrl(tab.page.url()))),
        fetchPdf: (url) =>
          executeTabFetch(
            {
              page: tab.page,
              allowLoopbackEgress: allowLoopbackEgress ?? true,
              remainingMs: () => remainingMs(deadline, monotonicNow),
              fitsValueBudget,
              extraSecrets: tab.guards?.secretsForThread(tab.ref.threadId) ?? [],
              extractPdf: true,
            },
            { url, format: "text" },
          ),
      });
      if ("kind" in page) return page;
      if (!fitsValueBudget(page)) return refused("unavailable");
      return { kind: "ok", value: page, ...(page.truncated ? { truncated: true } : {}) };
    }

    case "logs": {
      const since = request["since"];
      if (since !== undefined && (typeof since !== "number" || !Number.isSafeInteger(since) || since < 0)) {
        return refused("params_not_allowed");
      }
      const secrets = await readDynamicSecrets(tab);
      const dynamicRedactor = secrets ? createDynamicSecretRedactor(secrets) : undefined;
      const finalized = finalizeLogs({
        ref: tab.ref,
        entries: tab.logs,
        dropped: tab.droppedLogs,
        since: since ?? 0,
        ...(dynamicRedactor ? { dynamicRedactor } : {}),
      });
      if (!fitsValueBudget(finalized)) return refused("unavailable");
      return { kind: "ok", value: finalized, ...(finalized.truncated ? { truncated: true } : {}) };
    }

    case "screenshot": {
      if (tab.guards?.isSecretFenced(tab.ref.tabId, await readMainFrameLoaderId(tab.page), originOfUrl(tab.page.url()))) {
        return refused("redaction_refused");
      }
      try {
        const filledSecrets = tab.guards?.secretsForThread(tab.ref.threadId) ?? [];
        const captured = await tab.page.screenshotPng(remainingMs(deadline, monotonicNow), filledSecrets.length > 0 ? { filledSecrets } : undefined);
        tab.guards?.clearUnknownEffect(tab.ref.tabId);
        const value = {
          mimeType: "image/png",
          base64: captured.png.toString("base64"),
          width: captured.width,
          height: captured.height,
        };
        if (!fitsValueBudget(value)) return refused("unavailable");
        return { kind: "ok", value };
      } catch (err) {
        if (err instanceof ScreenshotRedactionError) {
          return refused(isTransientNavigationRedactionError(err) ? "transient_frame_navigation" : "redaction_refused");
        }
        return refused("unavailable");
      }
    }

    case "live_frame":
      return executeLiveFrameCapture({
        page: tab.page,
        request,
        timeoutMs: remainingMs(deadline, monotonicNow),
        isSecretFenced:
          tab.guards?.isSecretFenced(tab.ref.tabId, await readMainFrameLoaderId(tab.page), originOfUrl(tab.page.url())) === true,
        fitsValueBudget,
        isRedactionError: (err) => err instanceof ScreenshotRedactionError,
      });

    case "human_take_control": {
      const res = takeHumanControl(tab.page);
      if (res.kind === "ok") tab.guards?.onHumanTakeControl(tab.ref.tabId);
      return res;
    }
    case "human_release_control": {
      const res = await releaseHumanControl(tab.page);
      if (res.kind === "ok") {
        tab.guards?.onHumanReleaseControl(tab.ref.tabId);
        tab.bumpSurfaceGeneration?.();
      }
      return res;
    }
    case "human_input":
      return dispatchHumanInput(tab.page, request["event"], remainingMs(deadline, monotonicNow));

    case "click": {
      const target = parseTarget(request["target"]);
      const button = request["button"] ?? "left";
      const count = request["count"] ?? 1;
      const modifiers = parseModifiers(request["modifiers"]);
      if (
        !target ||
        (button !== "left" && button !== "right") ||
        typeof count !== "number" ||
        !Number.isSafeInteger(count) ||
        count < 1 ||
        count > 3 ||
        modifiers === null
      ) {
        return refused("params_not_allowed");
      }
      const state: EffectState = { effectStarted: false };
      const pt = await resolveTargetPoint(tab, target, state, expired);
      if ("kind" in pt) return pt;
      if (expired()) return failEffect(state, "expired");
      state.effectStarted = true;
      try {
        await tab.page.mouseClick(pt.x, pt.y, { button, clickCount: count, modifiers });
        return dispatchedOk(requestId);
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "hover": {
      const target = parseTarget(request["target"]);
      if (!target) return refused("params_not_allowed");
      const state: EffectState = { effectStarted: false };
      const pt = await resolveTargetPoint(tab, target, state, expired);
      if ("kind" in pt) return pt;
      if (expired()) return failEffect(state, "expired");
      state.effectStarted = true;
      try {
        await tab.page.mouseMove(pt.x, pt.y);
        return dispatchedOk(requestId);
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "type_text": {
      const text = request["text"];
      if (typeof text !== "string" || text.length > MAX_TEXT_CHARS) return refused("params_not_allowed");
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (rawTarget !== undefined && !target) return refused("params_not_allowed");
      const state: EffectState = { effectStarted: false };
      if (target) {
        const pt = await resolveTargetPoint(tab, target, state, expired);
        if ("kind" in pt) return pt;
        if (expired()) return failEffect(state, "expired");
        state.effectStarted = true;
        try {
          await tab.page.mouseClick(pt.x, pt.y, { button: "left", clickCount: 1, modifiers: [] });
        } catch {
          return { kind: "unknown", reason: "lost_channel" };
        }
      }
      if (expired()) return failEffect(state, "expired");
      state.effectStarted = true;
      try {
        await tab.page.insertText(text);
        return dispatchedOk(requestId);
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "press_key": {
      const key = request["key"];
      const modifiers = parseModifiers(request["modifiers"]);
      if (typeof key !== "string" || key.length === 0 || key.length > MAX_KEY_CHARS || modifiers === null) {
        return refused("params_not_allowed");
      }
      if (expired()) return refused("expired");
      try {
        await tab.page.pressKey(key, modifiers);
        return dispatchedOk(requestId);
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "scroll": {
      const deltaX = request["deltaX"] ?? 0;
      const deltaY = request["deltaY"] ?? 0;
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (
        (rawTarget !== undefined && !target) ||
        typeof deltaX !== "number" ||
        !Number.isFinite(deltaX) ||
        typeof deltaY !== "number" ||
        !Number.isFinite(deltaY)
      ) {
        return refused("params_not_allowed");
      }
      const state: EffectState = { effectStarted: false };
      let pt: { readonly x: number; readonly y: number };
      if (target) {
        const resolved = await resolveTargetPoint(tab, target, state, expired);
        if ("kind" in resolved) return resolved;
        pt = resolved;
      } else {
        const vp = tab.page.viewportSize();
        pt = { x: Math.round(vp.width / 2), y: Math.round(vp.height / 2) };
      }
      if (expired()) return failEffect(state, "expired");
      state.effectStarted = true;
      try {
        await tab.page.mouseWheel(pt.x, pt.y, deltaX, deltaY);
        return dispatchedOk(requestId);
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "set_value": {
      const target = parseTarget(request["target"]);
      const text = request["text"];
      if (!target || typeof text !== "string" || text.length > MAX_TEXT_CHARS) return refused("params_not_allowed");
      const state: EffectState = { effectStarted: false };
      if (target.kind === "point") {
        if (expired()) return failEffect(state, "expired");
        state.effectStarted = true;
        try {
          await tab.page.mouseClick(target.point.x, target.point.y, { button: "left", clickCount: 1, modifiers: [] });
          if (expired()) return failEffect(state, "expired");
          await tab.page.pressKey("a", [process.platform === "darwin" ? "meta" : "ctrl"]);
          await tab.page.pressKey("Backspace", []);
          if (text.length > 0) await tab.page.insertText(text);
          return dispatchedOk(requestId);
        } catch {
          return { kind: "unknown", reason: "lost_channel" };
        }
      }
      const node = await resolveTargetBackendId(tab, target);
      if ("kind" in node) return node;
      if (expired()) return failEffect(state, "expired");
      try {
        const status = await tab.page.setValueByBackendId(node.backendNodeId, text);
        if (status === "ok") return dispatchedOk(requestId);
        return failEffect(state, "field_mismatch");
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "drag": {
      const explicitPath = request["path"] === undefined ? undefined : parsePointArray(request["path"]);
      if (request["path"] !== undefined && !explicitPath) return refused("params_not_allowed");
      const from = explicitPath ? undefined : parseTarget(request["from"]);
      const to = explicitPath ? undefined : parseTarget(request["to"]);
      if (!explicitPath && (!from || !to)) return refused("params_not_allowed");
      const state: EffectState = { effectStarted: false };
      let first: { readonly x: number; readonly y: number };
      let last: { readonly x: number; readonly y: number };
      if (explicitPath) {
        const p0 = explicitPath[0];
        const pLast = explicitPath[explicitPath.length - 1];
        if (!p0 || !pLast) return refused("params_not_allowed");
        first = p0;
        last = pLast;
      } else {
        if (!from || !to) return refused("params_not_allowed");
        const start = await resolveTargetPoint(tab, from, state, expired);
        if ("kind" in start) return start;
        const end = await resolveTargetPoint(tab, to, state, expired);
        if ("kind" in end) return end;
        first = start;
        last = end;
      }
      if (expired()) return failEffect(state, "expired");
      const html5Drag = await detectHtml5DragSource(tab.page, first, request);
      if (expired()) return failEffect(state, "expired");
      state.effectStarted = true;
      try {
        if (explicitPath && explicitPath.length > 2) {
          for (let idx = 0; idx < explicitPath.length - 1; idx += 1) {
            const segFrom = explicitPath[idx];
            const segTo = explicitPath[idx + 1];
            if (segFrom && segTo) await tab.page.mouseDrag(segFrom, segTo);
          }
        } else {
          await tab.page.mouseDrag(first, last);
        }
        if (html5Drag !== null) {
          await dispatchHtml5DragEvents(tab.page, first, last, html5Drag);
        }
        return dispatchedOk(requestId);
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "select_text": {
      const target = parseTarget(request["target"]);
      const text = request["text"];
      const occurrence = request["occurrence"];
      const prefix = request["prefix"];
      const suffix = request["suffix"];
      const selection = request["selection"];
      if (
        !target ||
        typeof text !== "string" ||
        text.length === 0 ||
        (occurrence !== undefined && (typeof occurrence !== "number" || !Number.isSafeInteger(occurrence) || occurrence < 0)) ||
        (prefix !== undefined && typeof prefix !== "string") ||
        (suffix !== undefined && typeof suffix !== "string") ||
        (selection !== undefined && selection !== "text" && selection !== "cursor_before" && selection !== "cursor_after")
      ) {
        return refused("params_not_allowed");
      }
      const state: EffectState = { effectStarted: false };
      const node = await resolveTargetBackendId(tab, target);
      if ("kind" in node) return node;
      if (expired()) return failEffect(state, "expired");
      try {
        const result = await tab.page.selectTextByBackendId(node.backendNodeId, {
          text,
          occurrence: occurrence ?? 0,
          prefix: prefix ?? "",
          suffix: suffix ?? "",
          selection: selection ?? "text",
        });
        return result === "ok" ? dispatchedOk(requestId) : failEffect(state, "params_not_allowed");
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "select": {
      const target = parseTarget(request["target"]);
      const value = request["value"];
      const label = request["label"];
      if (
        !target ||
        (value !== undefined && typeof value !== "string") ||
        (label !== undefined && typeof label !== "string") ||
        (value === undefined && label === undefined)
      ) {
        return refused("params_not_allowed");
      }
      const state: EffectState = { effectStarted: false };
      const node = await resolveTargetBackendId(tab, target);
      if ("kind" in node) return node;
      if (expired()) return failEffect(state, "expired");
      try {
        const result = await tab.page.selectOptionByBackendId(node.backendNodeId, {
          ...(value !== undefined ? { value } : {}),
          ...(label !== undefined ? { label } : {}),
        });
        if (result === "ok") return dispatchedOk(requestId);
        return failEffect(state, result === "field_mismatch" ? "field_mismatch" : "params_not_allowed");
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "verify_state": {
      const condition = parseCondition(request["condition"]);
      if (!condition) return refused("params_not_allowed");
      const checked = await checkTabCondition(tab, condition);
      return { kind: "ok", value: checked };
    }

    case "wait_for": {
      const condition = parseCondition(request["condition"]);
      const timeoutMs = request["timeoutMs"];
      if (
        !condition ||
        (timeoutMs !== undefined && (typeof timeoutMs !== "number" || !Number.isSafeInteger(timeoutMs) || timeoutMs < 0))
      ) {
        return refused("params_not_allowed");
      }
      const waitBudget = Math.min(timeoutMs ?? 5000, remainingMs(deadline, monotonicNow));
      const until = monotonicNow() + waitBudget;
      const maxPolls = Math.ceil(waitBudget / 100) + 2;
      let polls = 0;
      let last: { readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: TabNavPhase } = {
        met: false,
        url: redactUrl(tab.page.url()),
        title: redactText(await tab.page.title().catch(() => "")),
        navPhase: tab.navPhase,
      };
      while (true) {
        if (expired()) return refused("expired");
        const checked = await checkTabCondition(tab, condition);
        last = checked;
        if (checked.met) {
          return {
            kind: "ok",
            value: { status: "met", met: true, url: checked.url, title: checked.title, navPhase: checked.navPhase },
          };
        }
        polls += 1;
        const left = Math.min(until, deadline) - monotonicNow();
        if (left <= 0 || polls >= maxPolls) {
          return {
            kind: "ok",
            value: { status: "timeout", met: false, url: last.url, title: last.title, navPhase: last.navPhase },
          };
        }
        await new Promise<void>((resolve) => setTimeout(resolve, Math.min(100, left)));
      }
    }

    case "evaluate": {
      const expression = request["expression"];
      if (typeof expression !== "string" || expression.length === 0 || expression.length > MAX_TEXT_CHARS) {
        return refused("params_not_allowed");
      }
      if (checkBlockedEvaluateExpression(expression).blocked) return refused("redaction_refused");
      if (expired()) return refused("expired");
      const loaderId = await readMainFrameLoaderId(tab.page);
      const currentOrigin = originOfUrl(tab.page.url());
      if (tab.guards?.isSecretFenced(tab.ref.tabId, loaderId, currentOrigin)) return refused("redaction_refused");
      const preSecrets = await readDynamicSecrets(tab);
      if (expired()) return refused("expired");
      const evalOrigin = originOfUrl(tab.page.url());
      if (tab.guards?.isSecretFenced(tab.ref.tabId, loaderId, evalOrigin)) return refused("redaction_refused");
      tab.guards?.recordEvaluate(tab.ref.tabId, evalOrigin, loaderId);
      const evalRes = await tab.page.evaluateExpression(expression, remainingMs(deadline, monotonicNow));
      if (!evalRes.ok) {
        return { kind: "unknown", reason: "lost_channel" };
      }
      const postOrigin = originOfUrl(tab.page.url());
      const postLoaderId = postOrigin !== evalOrigin ? await readMainFrameLoaderId(tab.page) : loaderId;
      if (postOrigin !== evalOrigin) {
        tab.guards?.recordEvaluate(tab.ref.tabId, postOrigin, postLoaderId);
      }
      if (tab.guards?.isSecretFenced(tab.ref.tabId, postLoaderId, postOrigin)) {
        return { kind: "unknown", reason: "lost_channel" };
      }
      const postSecrets = await readDynamicSecrets(tab);
      const mergedSecrets = mergeDynamicSecrets([preSecrets, postSecrets]);
      const dynamicRedactor = createDynamicSecretRedactor(mergedSecrets);
      const value = { result: redactUnknownValue(evalRes.value ?? null, 0, dynamicRedactor) };
      if (!fitsValueBudget(value)) {
        return { kind: "unknown", reason: "lost_channel" };
      }
      return dispatchedOk(requestId, value);
    }

    case "dialog": {
      const accept = request["accept"];
      const promptText = request["promptText"];
      if (typeof accept !== "boolean" || (promptText !== undefined && typeof promptText !== "string")) {
        return refused("params_not_allowed");
      }
      const dialog = tab.pendingDialog;
      if (!dialog) return refused("unavailable");
      if (expired()) return refused("expired");
      tab.clearPendingDialog();
      try {
        if (accept) {
          await dialog.accept(promptText);
        } else {
          await dialog.dismiss();
        }
        return dispatchedOk(requestId);
      } catch {
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "upload": {
      const target = parseTarget(request["target"]);
      if (!target) {
        return refused("params_not_allowed");
      }
      const staged = stageUploadFiles(request["files"], allowedUploadRoots);
      if (!staged.ok) {
        return refused(staged.reason);
      }
      const state: EffectState = { effectStarted: false };
      const node = await resolveTargetBackendId(tab, target);
      if ("kind" in node) {
        staged.cleanup();
        return node;
      }
      if (expired()) {
        staged.cleanup();
        return failEffect(state, "expired");
      }
      try {
        const status = await tab.page.uploadFilesByBackendId(node.backendNodeId, staged.stagedFiles);
        if (status === "ok") {
          trackTabUploadStaging(tab.ref.tabId, staged.cleanup);
          return dispatchedOk(requestId);
        }
        staged.cleanup();
        return failEffect(state, status);
      } catch {
        staged.cleanup();
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "fetch": {
      if (tab.guards?.isSecretFenced(tab.ref.tabId, await readMainFrameLoaderId(tab.page), originOfUrl(tab.page.url()))) {
        return refused("redaction_refused");
      }
      const res = await executeTabFetch(
        {
          page: tab.page,
          allowLoopbackEgress: tab.allowLoopbackEgress ?? true,
          remainingMs: () => Math.max(0, deadline - monotonicNow()),
          fitsValueBudget,
          extraSecrets: tab.guards?.secretsForThread(tab.ref.threadId) ?? [],
        },
        request,
      );
      if (res.kind === "ok" && tab.guards?.isSecretFenced(tab.ref.tabId, await readMainFrameLoaderId(tab.page), originOfUrl(tab.page.url()))) {
        return refused("redaction_refused");
      }
      return res;
    }

    case "fill_secret":
    case "fill_login":
    case "fill_card": {
      if (!tab.guards) return refused("unavailable");
      return executeTabSecretFill(
        {
          tabId: tab.ref.tabId,
          threadKey: tab.ref.threadId,
          page: tab.page,
          guards: tab.guards,
          requestId,
          remainingMs: () => Math.max(0, deadline - monotonicNow()),
        },
        op,
        request,
      );
    }

    default:
      return refused("unsupported_op");
  }
}
