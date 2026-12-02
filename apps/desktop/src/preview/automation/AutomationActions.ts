// Wave A-2 automation port actions (extracted from AutomationPorts.ts to keep every module well under 900 lines):
// capture/capturePng (CaptureRedaction), listTabs, selectTab, claimTab, keepTab, tabStatus, querySelector,
// selectOption, selectText, uploadFiles, and bounded evaluate (all text masked & admitted via DeliverySession).
import { createHash } from "node:crypto";
import { constants as fsConstants } from "node:fs";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { isSensitiveField } from "@goat2/secret-redaction";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import {
  deadlineClock,
  refusal,
  toAutomationNavState,
  type AgentTabRef,
  type AgentTabSummary,
  type AutomationController,
  type AutomationPort,
  type AutomationReceipt,
  type AutomationRefusal,
  type CapturePngResult,
  type FillDeliveryResult,
  type TabFetchResult,
} from "./AutomationPort.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { DEFAULT_OBSERVATION_LIMITS, maskAndCapSlots, type Slot } from "./Observation.ts";
import { buildObservationDraft } from "./ObservationDraftBuilder.ts";
import type { AutomationTabSource } from "./AutomationPorts.ts";

const MAX_EVALUATE_CHARS = 16_384;
const MAX_EVALUATE_TIMEOUT_MS = 5_000;
const MAX_EVALUATE_RESULT_CHARS = 64_000;
const MAX_EVALUATE_KEY_CHARS = 256;
const MAX_EVALUATE_DEPTH = 32;
const MAX_EVALUATE_NODES = 4_096;
const MAX_UPLOAD_FILES = 16;
const MAX_UPLOAD_PATH_CHARS = 4_096;
const MAX_SELECTOR_CHARS = 2_048;
const MAX_KEEP_REASON_CHARS = 256;
const MAX_SELECT_VALUES = 64;
const MAX_FETCH_TIMEOUT_MS = 15_000;
const CONTROL_CHAR_PATTERN = /[\x00-\x1f\x7f]/;

const hashSecret = (parts: ReadonlyArray<string>): string =>
  createHash("sha256").update(parts.join("\u0000")).digest("hex");

function checkLiveOrigin(state: DesktopPreviewTabState, fallbackUrl: string | null, expectedOrigin: string): AutomationRefusal | null {
  const liveUrl = state.navStatus.kind === "Idle" ? (fallbackUrl ?? "") : state.navStatus.url;
  try {
    const actualOrigin = new URL(liveUrl).origin;
    if (actualOrigin === "null" || actualOrigin !== expectedOrigin) {
      return refusal("origin_mismatch", "The live tab origin does not match the requested origin.");
    }
    return null;
  } catch {
    return refusal("origin_mismatch", "The live tab origin does not match the requested origin.");
  }
}

export interface ActionTabRecord {
  readonly threadKey: string;
  readonly tabId: string;
  generation: number;
  surfaceGeneration: number;
  controller: AutomationController;
  url: string | null;
  closed: boolean;
  kept: boolean;
  keptReason?: string;
}

export interface ActionLedger {
  reserve(requestId: string, fingerprint: string):
    | { readonly kind: "new" }
    | { readonly kind: "replay"; readonly receipt: AutomationReceipt }
    | { readonly kind: "refused"; readonly receipt: AutomationRefusal };
  settle(requestId: string, receipt: AutomationReceipt): AutomationReceipt;
}

export interface ActionContext {
  readonly threadKey: string;
  readonly tabs: AutomationTabSource;
  readonly agentTabs: ReadonlyMap<string, ActionTabRecord>;
  readonly sessions: ReturnType<typeof createDeliverySessions>;
  readonly now: () => number;
  readonly isDisposed: () => boolean;
  readonly refOf: (runtimeTabId: string, tab: ActionTabRecord) => AgentTabRef;
  readonly live: (ref: AgentTabRef) => { readonly tab: ActionTabRecord; readonly state: DesktopPreviewTabState } | AutomationRefusal;
  readonly ledger: () => ActionLedger;
  readonly emitState: (runtimeTabId: string, tab: ActionTabRecord, state: DesktopPreviewTabState) => void;
  readonly effect: (
    requestId: string,
    fingerprint: string,
    ref: AgentTabRef,
    run: () => Promise<void>,
    deadlineAt?: number,
  ) => Promise<AutomationReceipt>;
}

function rawNavUrlAndTitle(state: DesktopPreviewTabState, fallbackUrl: string | null): { readonly url: string; readonly title: string } {
  if (state.navStatus.kind === "Idle") return { url: fallbackUrl ?? "", title: "" };
  return { url: state.navStatus.url, title: state.navStatus.title };
}

function maskAndAdmitStrings(
  sessions: ReturnType<typeof createDeliverySessions>,
  threadKey: string,
  values: ReadonlyArray<string>,
  maxPerSlot: number,
  totalBudget: number,
): ReadonlyArray<string> | AutomationRefusal {
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return masking;
  const copy = [...values];
  const slots: Slot[] = copy.map((_, index) => ({
    get: () => copy[index] ?? "",
    set: (next) => {
      copy[index] = next;
    },
    max: maxPerSlot,
  }));
  maskAndCapSlots(slots, masking, totalBudget);
  const admitted = sessions.admit(threadKey, slots);
  if ("kind" in admitted) return admitted;
  return copy;
}

interface ObjectEntrySlot {
  key: string;
  value: BoundedNode;
}
type BoundedNode =
  | { readonly kind: "prim"; value: null | boolean | number }
  | { readonly kind: "str"; value: string }
  | { readonly kind: "arr"; items: BoundedNode[] }
  | { readonly kind: "obj"; entries: ObjectEntrySlot[] };

function toBoundedNode(value: unknown, depth: number, counter: { count: number }): BoundedNode {
  if (value === null || value === undefined) return { kind: "prim", value: null };
  if (typeof value === "boolean") return { kind: "prim", value };
  if (typeof value === "number") return { kind: "prim", value: Number.isFinite(value) ? value : null };
  if (typeof value === "string") return { kind: "str", value };
  if (depth >= MAX_EVALUATE_DEPTH || counter.count >= MAX_EVALUATE_NODES) return { kind: "prim", value: null };
  if (Array.isArray(value)) {
    const items: BoundedNode[] = [];
    for (const item of value) {
      if (counter.count >= MAX_EVALUATE_NODES) break;
      counter.count += 1;
      items.push(toBoundedNode(item, depth + 1, counter));
    }
    return { kind: "arr", items };
  }
  if (typeof value === "object") {
    const entries: ObjectEntrySlot[] = [];
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
      if (counter.count >= MAX_EVALUATE_NODES) break;
      counter.count += 1;
      entries.push({ key, value: toBoundedNode(entry, depth + 1, counter) });
    }
    return { kind: "obj", entries };
  }
  return { kind: "prim", value: null };
}

function collectNodeSlots(node: BoundedNode, slots: Slot[]): void {
  if (node.kind === "str") {
    slots.push({
      get: () => node.value,
      set: (next) => {
        node.value = next;
      },
      max: DEFAULT_OBSERVATION_LIMITS.maxRunChars,
    });
    return;
  }
  if (node.kind === "arr") {
    for (const item of node.items) collectNodeSlots(item, slots);
    return;
  }
  if (node.kind === "obj") {
    for (const entry of node.entries) {
      slots.push({
        get: () => entry.key,
        set: (next) => {
          entry.key = next;
        },
        max: MAX_EVALUATE_KEY_CHARS,
      });
      collectNodeSlots(entry.value, slots);
    }
  }
}

function materializeNode(node: BoundedNode): unknown {
  if (node.kind === "prim" || node.kind === "str") return node.value;
  if (node.kind === "arr") return node.items.map(materializeNode);
  const out: Record<string, unknown> = {};
  for (const entry of node.entries) {
    Object.defineProperty(out, entry.key, {
      value: materializeNode(entry.value),
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
  return out;
}

function maskAndAdmitJsonValue(
  sessions: ReturnType<typeof createDeliverySessions>,
  threadKey: string,
  value: unknown,
): { readonly value: unknown } | AutomationRefusal {
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return masking;
  const root = toBoundedNode(value, 0, { count: 0 });
  const slots: Slot[] = [];
  collectNodeSlots(root, slots);
  if (slots.length > 0) {
    maskAndCapSlots(slots, masking, MAX_EVALUATE_RESULT_CHARS);
    const admitted = sessions.admit(threadKey, slots);
    if ("kind" in admitted) return admitted;
  }
  const materialized = materializeNode(root);
  if (Buffer.byteLength(JSON.stringify(materialized), "utf8") > MAX_EVALUATE_RESULT_CHARS) {
    return refusal("unavailable", "The evaluation result exceeded the size limit.");
  }
  return { value: materialized };
}

function mapDomStatus(
  status: "ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null,
  tabId: string,
): AutomationRefusal | null {
  if (status === "ok") return null;
  if (status === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (status === "field_mismatch") return refusal("field_mismatch", "The target element does not match the requested control.");
  if (status === "params_not_allowed") return refusal("params_not_allowed", "The requested target or option was not found.");
  if (status === null) return refusal("tab_closed", `Tab ${tabId} has no live page.`);
  return refusal("unavailable", "The page action could not be completed; try again.");
}

export function createAutomationActions(ctx: ActionContext): Pick<
  AutomationPort,
  | "capture"
  | "capturePng"
  | "listTabs"
  | "selectTab"
  | "claimTab"
  | "keepTab"
  | "tabStatus"
  | "querySelector"
  | "selectOption"
  | "selectText"
  | "uploadFiles"
  | "evaluate"
  | "fetchInTab"
  | "matchElementValue"
  | "fillSecret"
  | "fillLogin"
  | "fillCard"
> {
  const refreshSecrets = async (ref: AgentTabRef): Promise<AutomationRefusal | null> => {
    const sources = await ctx.tabs.observeSources(ref.tabId);
    if (sources === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
    if (sources === "unavailable") return refusal("unavailable", "The page secrets could not be read for masking; try again.");
    if (sources === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
    const stillLive = ctx.live(ref);
    if ("kind" in stillLive) return stillLive;
    const { sensitiveValues } = buildObservationDraft({
      ref,
      surfaceGeneration: stillLive.tab.surfaceGeneration,
      title: sources.title,
      snapshot: sources.snapshot,
      ax: sources.ax,
      frameTree: sources.frameTree,
      isSensitiveField,
    });
    if (!ctx.sessions.remember(ctx.threadKey, sensitiveValues, sources.cookies)) {
      return refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.");
    }
    return null;
  };

  const capturePng = async (
    ref: AgentTabRef,
    options?: {
      readonly deadlineAt?: number;
      readonly region?: { readonly x: number; readonly y: number; readonly width: number; readonly height: number };
      readonly format?: "png" | "jpeg";
      readonly quality?: number;
    },
  ): Promise<CapturePngResult | AutomationRefusal> => {
    const checked = ctx.live(ref);
    if ("kind" in checked) return checked;
    if (options?.region !== undefined) {
      const { x, y, width, height } = options.region;
      if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(width) || !Number.isFinite(height) || x < 0 || y < 0 || width <= 0 || height <= 0) {
        return refusal("params_not_allowed", "screenshot region requires non-negative x/y and positive width/height.");
      }
    }
    if (options?.format !== undefined && options.format !== "png" && options.format !== "jpeg") {
      return refusal("params_not_allowed", "screenshot format must be png or jpeg.");
    }
    if (options?.quality !== undefined && (!Number.isFinite(options.quality) || options.quality < 1 || options.quality > 100)) {
      return refusal("params_not_allowed", "screenshot quality must be between 1 and 100.");
    }
    if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
      return refusal("expired", "The deadline passed before the browser acted.");
    }
    if (!ctx.tabs.captureRedactedPng) {
      return refusal("unavailable", "Redacted screenshot capture is not wired on this desktop build.");
    }
    const captureOpts =
      options?.region !== undefined || options?.format !== undefined || options?.quality !== undefined
        ? {
            ...(options.region !== undefined ? { region: options.region } : {}),
            ...(options.format !== undefined ? { format: options.format } : {}),
            ...(options.quality !== undefined ? { quality: options.quality } : {}),
          }
        : undefined;
    const captured = await ctx.tabs.captureRedactedPng(ref.tabId, captureOpts);
    if (captured === "redaction_refused") {
      return refusal("redaction_refused", "The page could not be verified for secrets; no screenshot was taken.");
    }
    if (captured === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
    if (captured === "unavailable") return refusal("unavailable", "The screenshot capture failed; try again.");
    if (captured === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
    const recheck = ctx.live(ref);
    if ("kind" in recheck) return recheck;
    return {
      png: captured.png,
      width: captured.width,
      height: captured.height,
      ...(captured.cssWidth !== undefined ? { cssWidth: captured.cssWidth } : {}),
      ...(captured.cssHeight !== undefined ? { cssHeight: captured.cssHeight } : {}),
      mimeType: captured.mimeType ?? "image/png",
    };
  };

  return {
    capturePng,

    async capture(requestId, ref) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      const reservation = ctx.ledger().reserve(requestId, `capture|${ref.tabId}`);
      if (reservation.kind !== "new") return { receipt: reservation.receipt };
      const png = await capturePng(ref);
      if ("kind" in png) return { receipt: ctx.ledger().settle(requestId, png) };
      const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      return { receipt };
    },

    async listTabs() {
      if (ctx.isDisposed()) return refusal("disconnected", "This automation port was disposed.");
      const entries: Array<{ readonly runtimeTabId: string; readonly tab: ActionTabRecord; readonly state: DesktopPreviewTabState }> = [];
      for (const [runtimeTabId, tab] of ctx.agentTabs) {
        if (tab.threadKey !== ctx.threadKey || tab.closed) continue;
        const state = ctx.tabs.state(runtimeTabId);
        if (!state) continue;
        entries.push({ runtimeTabId, tab, state });
      }
      const rawStrings: string[] = [];
      for (const entry of entries) {
        const nav = rawNavUrlAndTitle(entry.state, entry.tab.url);
        rawStrings.push(nav.url, nav.title);
      }
      const masked =
        rawStrings.length > 0
          ? maskAndAdmitStrings(ctx.sessions, ctx.threadKey, rawStrings, DEFAULT_OBSERVATION_LIMITS.maxUrlChars, DEFAULT_OBSERVATION_LIMITS.maxTextChars)
          : [];
      if ("kind" in masked) return masked;
      const tabs: AgentTabSummary[] = entries.map((entry, index) => {
        const navState = toAutomationNavState(entry.state.navStatus, entry.state);
        return {
          tabId: entry.runtimeTabId,
          url: masked[index * 2] ?? "",
          title: masked[index * 2 + 1] ?? "",
          loading: entry.state.navStatus.kind === "Loading",
          canGoBack: navState.canGoBack,
          canGoForward: navState.canGoForward,
          controller: entry.tab.controller,
          navPhase: navState.phase,
          surfaceGeneration: entry.tab.surfaceGeneration,
          kept: entry.tab.kept,
          ...(entry.tab.keptReason !== undefined ? { keptReason: entry.tab.keptReason } : {}),
        };
      });
      return { tabs };
    },

    async selectTab(query) {
      if (ctx.isDisposed()) return refusal("disconnected", "This automation port was disposed.");
      const wantTabId = typeof query.tabId === "string" && query.tabId.length > 0 ? query.tabId : undefined;
      const wantUrl = typeof query.url === "string" && query.url.length > 0 ? query.url : undefined;
      const wantMentionId = typeof query.mentionId === "string" && query.mentionId.length > 0 ? query.mentionId : undefined;
      const wantIdentity = typeof query.identity === "string" && query.identity.length > 0 ? query.identity : undefined;
      if (!wantTabId && !wantUrl && !wantMentionId && !wantIdentity) {
        return refusal("params_not_allowed", "select_tab requires tabId, url, mentionId, or identity.");
      }
      const hasDirectKey = wantTabId !== undefined || wantMentionId !== undefined || wantIdentity !== undefined;
      const strippedMention = wantMentionId?.replace(/^tab:/, "");
      const matchesDirect = (runtimeTabId: string, tab: ActionTabRecord): boolean => {
        if (wantTabId !== undefined && runtimeTabId !== wantTabId && tab.tabId !== wantTabId) return false;
        if (
          wantMentionId !== undefined &&
          runtimeTabId !== wantMentionId &&
          tab.tabId !== wantMentionId &&
          runtimeTabId !== strippedMention &&
          tab.tabId !== strippedMention
        ) {
          return false;
        }
        if (wantIdentity !== undefined && runtimeTabId !== wantIdentity && tab.tabId !== wantIdentity) return false;
        return true;
      };
      const candidates: Array<{ readonly runtimeTabId: string; readonly tab: ActionTabRecord; readonly state: DesktopPreviewTabState }> = [];
      for (const [runtimeTabId, tab] of ctx.agentTabs) {
        if (tab.threadKey !== ctx.threadKey || tab.closed) continue;
        const state = ctx.tabs.state(runtimeTabId);
        if (!state) continue;
        if (hasDirectKey && !matchesDirect(runtimeTabId, tab)) continue;
        if (hasDirectKey && wantUrl === undefined) {
          const raw = rawNavUrlAndTitle(state, tab.url);
          const masked = maskAndAdmitStrings(
            ctx.sessions,
            ctx.threadKey,
            [raw.url, raw.title],
            DEFAULT_OBSERVATION_LIMITS.maxUrlChars,
            DEFAULT_OBSERVATION_LIMITS.maxTextChars,
          );
          if ("kind" in masked) return masked;
          return { tabRef: ctx.refOf(runtimeTabId, tab), owner: ctx.threadKey, url: masked[0] ?? "", title: masked[1] ?? "" };
        }
        candidates.push({ runtimeTabId, tab, state });
      }
      if (wantUrl !== undefined && candidates.length > 0) {
        // Mask URLs before matching so callers cannot probe raw secret query tokens via selectTab({ url }).
        const rawStrings: string[] = [];
        for (const candidate of candidates) {
          const raw = rawNavUrlAndTitle(candidate.state, candidate.tab.url);
          rawStrings.push(raw.url, raw.title);
        }
        const masked = maskAndAdmitStrings(
          ctx.sessions,
          ctx.threadKey,
          rawStrings,
          DEFAULT_OBSERVATION_LIMITS.maxUrlChars,
          DEFAULT_OBSERVATION_LIMITS.maxTextChars,
        );
        if ("kind" in masked) return masked;
        for (let index = 0; index < candidates.length; index += 1) {
          const maskedUrl = masked[index * 2] ?? "";
          const matched = candidates[index];
          if (matched && (maskedUrl === wantUrl || maskedUrl.includes(wantUrl))) {
            return { tabRef: ctx.refOf(matched.runtimeTabId, matched.tab), owner: ctx.threadKey, url: maskedUrl, title: masked[index * 2 + 1] ?? "" };
          }
        }
      }
      return refusal("tab_closed", "No matching open tab for this thread.");
    },

    async claimTab(requestId, ref, options) {
      if (ctx.isDisposed()) return { receipt: refusal("disconnected", "This automation port was disposed.") };
      if (ref.threadId !== ctx.threadKey) return { receipt: refusal("not_owner", `Tab ${ref.tabId} is not this thread's.`) };
      const tab = ctx.agentTabs.get(ref.tabId);
      const state = ctx.tabs.state(ref.tabId);
      if (!tab || tab.threadKey !== ctx.threadKey) {
        return { receipt: refusal(tab ? "not_owner" : "tab_closed", `Tab ${ref.tabId} is not an open agent tab of this thread.`) };
      }
      if (tab.closed || state === null) return { receipt: refusal("tab_closed", `Tab ${ref.tabId} is closed.`) };
      if (tab.generation !== ref.generation) {
        return { receipt: refusal("stale_generation", `Tab ${ref.tabId} is at generation ${tab.generation}, not ${ref.generation}.`) };
      }
      if (tab.controller === "human") {
        return { receipt: refusal("user_in_control", "The person has control of this tab.") };
      }
      const receipt = await ctx.effect(
        requestId,
        `claim|${ref.tabId}`,
        ref,
        async () => {
          const changed = tab.controller !== "agent";
          tab.controller = "agent";
          if (changed) ctx.emitState(ref.tabId, tab, state);
        },
        options?.deadlineAt,
      );
      return receipt.kind === "dispatched" ? { receipt, claimed: true, controller: "agent" } : { receipt };
    },

    async keepTab(requestId, ref, reason, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      if (reason !== undefined && (typeof reason !== "string" || reason.length > MAX_KEEP_REASON_CHARS)) {
        return { receipt: refusal("params_not_allowed", "Keep reason must be a string up to 256 characters.") };
      }
      const receipt = await ctx.effect(
        requestId,
        `keep|${ref.tabId}|${reason ?? ""}`,
        ref,
        async () => {
          checked.tab.kept = true;
          if (reason !== undefined) checked.tab.keptReason = reason;
        },
        options?.deadlineAt,
      );
      return receipt.kind === "dispatched"
        ? { receipt, kept: true, ...(reason !== undefined ? { reason } : {}) }
        : { receipt };
    },

    async tabStatus(ref) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const raw = rawNavUrlAndTitle(checked.state, checked.tab.url);
      const masked = maskAndAdmitStrings(
        ctx.sessions,
        ctx.threadKey,
        [raw.url, raw.title],
        DEFAULT_OBSERVATION_LIMITS.maxUrlChars,
        DEFAULT_OBSERVATION_LIMITS.maxTextChars,
      );
      if ("kind" in masked) return masked;
      const navState = toAutomationNavState(checked.state.navStatus, checked.state);
      return {
        tabId: ref.tabId,
        url: masked[0] ?? "",
        title: masked[1] ?? "",
        loading: checked.state.navStatus.kind === "Loading",
        canGoBack: navState.canGoBack,
        canGoForward: navState.canGoForward,
        controller: checked.tab.controller,
        navPhase: navState.phase,
        surfaceGeneration: checked.tab.surfaceGeneration,
        kept: checked.tab.kept,
        ...(checked.tab.keptReason !== undefined ? { keptReason: checked.tab.keptReason } : {}),
      };
    },

    async querySelector(ref, selector) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (typeof selector !== "string" || selector.length === 0 || selector.length > MAX_SELECTOR_CHARS) {
        return refusal("params_not_allowed", "Selector must be a non-empty string up to 2048 characters.");
      }
      if (!ctx.tabs.querySelector) return refusal("unavailable", "Selector lookup is not wired on this desktop build.");
      const result = await ctx.tabs.querySelector(ref.tabId, selector);
      if (result === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (result === "unavailable") return refusal("unavailable", "Selector lookup failed; try again.");
      if (result === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      const recheck = ctx.live(ref);
      if ("kind" in recheck) return recheck;
      return result;
    },

    async selectOption(requestId, ref, backendNodeId, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const validValues =
        options.values === undefined ||
        (Array.isArray(options.values) &&
          options.values.length >= 1 &&
          options.values.length <= MAX_SELECT_VALUES &&
          options.values.every((item) => typeof item === "string"));
      if (
        !Number.isSafeInteger(backendNodeId) ||
        backendNodeId <= 0 ||
        !validValues ||
        (options.value === undefined && options.label === undefined && options.values === undefined)
      ) {
        return refusal("params_not_allowed", "select requires a valid element and value, label, or 1..64 values.");
      }
      if (!ctx.tabs.selectOption) return refusal("unavailable", "select is not wired on this desktop build.");
      const reservation = ctx.ledger().reserve(
        requestId,
        `select|${ref.tabId}|${backendNodeId}|${options.value ?? ""}|${options.label ?? ""}|${options.values ? JSON.stringify(options.values) : ""}`,
      );
      if (reservation.kind !== "new") return reservation.receipt;
      if (options.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      try {
        const status = await ctx.tabs.selectOption(ref.tabId, backendNodeId, options);
        const mapped = mapDomStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async selectText(requestId, ref, backendNodeId, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0 || typeof options.text !== "string" || options.text.length === 0) {
        return refusal("params_not_allowed", "select_text requires a valid element and non-empty text.");
      }
      if (!ctx.tabs.selectTextInNode) return refusal("unavailable", "select_text is not wired on this desktop build.");
      const reservation = ctx.ledger().reserve(
        requestId,
        `select_text|${ref.tabId}|${backendNodeId}|${options.text}|${options.occurrence ?? 0}|${options.prefix ?? ""}|${options.suffix ?? ""}|${options.selection ?? "text"}`,
      );
      if (reservation.kind !== "new") return reservation.receipt;
      if (options.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      try {
        const status = await ctx.tabs.selectTextInNode(ref.tabId, backendNodeId, options);
        const mapped = mapDomStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async uploadFiles(requestId, ref, backendNodeId, files, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (
        !Number.isSafeInteger(backendNodeId) ||
        backendNodeId <= 0 ||
        !Array.isArray(files) ||
        files.length === 0 ||
        files.length > MAX_UPLOAD_FILES ||
        files.some(
          (file) =>
            typeof file !== "string" ||
            file.length === 0 ||
            file.length > MAX_UPLOAD_PATH_CHARS ||
            CONTROL_CHAR_PATTERN.test(file) ||
            !path.isAbsolute(file),
        )
      ) {
        return refusal("params_not_allowed", "upload requires 1..16 valid absolute file paths on a file input.");
      }
      if (!ctx.tabs.uploadFiles) return refusal("unavailable", "upload is not wired on this desktop build.");
      for (const file of files) {
        try {
          const stat = await fs.stat(file);
          if (!stat.isFile()) return refusal("params_not_allowed", "upload path must refer to a regular file.");
          await fs.access(file, fsConstants.R_OK);
        } catch {
          return refusal("params_not_allowed", "upload file does not exist or is not readable.");
        }
      }
      const reservation = ctx.ledger().reserve(requestId, `upload|${ref.tabId}|${backendNodeId}|${files.join("\u0000")}`);
      if (reservation.kind !== "new") return reservation.receipt;
      if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      try {
        const status = await ctx.tabs.uploadFiles(ref.tabId, backendNodeId, files);
        const mapped = mapDomStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async evaluate(requestId, ref, expression, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      if (typeof expression !== "string" || expression.length === 0 || expression.length > MAX_EVALUATE_CHARS) {
        return { receipt: refusal("params_not_allowed", "evaluate expression must be 1..16384 characters.") };
      }
      if (!ctx.tabs.evaluateExpression) return { receipt: refusal("unavailable", "evaluate is not wired on this desktop build.") };
      const reservation = ctx.ledger().reserve(requestId, `evaluate|${ref.tabId}|${expression}`);
      if (reservation.kind !== "new") return { receipt: reservation.receipt };
      if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
      }
      // Refresh live cookies and sensitive field values before dispatch (GOAT 1 redactEvaluation parity):
      // fail closed pre-dispatch if secrets cannot be read, so evaluate never leaks unmasked data.
      try {
        const preRefresh = await refreshSecrets(ref);
        if (preRefresh) return { receipt: ctx.ledger().settle(requestId, preRefresh) };
      } catch {
        return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "The page secrets could not be read for masking.")) };
      }
      if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
      const requestedTimeout = Math.min(Math.max(100, Math.floor(options?.timeoutMs ?? MAX_EVALUATE_TIMEOUT_MS)), MAX_EVALUATE_TIMEOUT_MS);
      const remainingMs = options?.deadlineAt !== undefined ? Math.max(100, Math.floor(options.deadlineAt - deadlineClock())) : requestedTimeout;
      const effectiveTimeoutMs = Math.min(requestedTimeout, remainingMs);
      const unknownAfterDispatch = () => ({
        receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }),
      });
      try {
        const evaluated = await ctx.tabs.evaluateExpression(ref.tabId, expression, effectiveTimeoutMs);
        if (evaluated === "devtools_open" || evaluated === "expired" || evaluated === "unavailable" || evaluated === null) {
          // Runtime.evaluate was already dispatched to the page; never falsely claim nothingSent.
          return unknownAfterDispatch();
        }
        // Re-read cookies and sensitive fields after execution so any secret written or exposed by the
        // expression is also masked before returning.
        const postRefresh = await refreshSecrets(ref);
        if (postRefresh) return unknownAfterDispatch();
        const masked = maskAndAdmitJsonValue(ctx.sessions, ctx.threadKey, evaluated.value);
        if ("kind" in masked) return unknownAfterDispatch();
        const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
        return { receipt, result: masked.value };
      } catch {
        return unknownAfterDispatch();
      }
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
      try {
        parsed = new URL(url);
      } catch {
        return refusal("params_not_allowed", "fetch url must be a valid http(s) URL.");
      }
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
        return refusal("params_not_allowed", "fetch url must use http or https.");
      }
      if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return refusal("expired", "The deadline passed before the browser acted.");
      }
      if (!ctx.tabs.fetchInTab) return refusal("unavailable", "fetch is not wired on this desktop build.");
      const preRefresh = await refreshSecrets(ref);
      if (preRefresh) return preRefresh;
      const remainingMs =
        options?.deadlineAt !== undefined ? Math.max(100, Math.floor(options.deadlineAt - deadlineClock())) : MAX_FETCH_TIMEOUT_MS;
      const fetched = await ctx.tabs.fetchInTab(ref.tabId, parsed.toString(), {
        format,
        timeoutMs: Math.min(MAX_FETCH_TIMEOUT_MS, remainingMs),
      });
      if (fetched === "params_not_allowed") return refusal("params_not_allowed", "fetch url is not allowed.");
      if (fetched === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (fetched === "expired") return refusal("expired", "The fetch request timed out.");
      if (fetched === "unavailable") return refusal("unavailable", "The fetch request could not be completed.");
      if (fetched === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      const postRefresh = await refreshSecrets(ref);
      if (postRefresh) return postRefresh;
      if (fetched.kind === "fetch_error") {
        const masked = maskAndAdmitStrings(
          ctx.sessions,
          ctx.threadKey,
          [parsed.toString()],
          DEFAULT_OBSERVATION_LIMITS.maxUrlChars,
          DEFAULT_OBSERVATION_LIMITS.maxUrlChars,
        );
        if ("kind" in masked) return masked;
        return { url: masked[0] ?? "", status: 0, ok: false, contentType: "", format, text: "", truncated: false, detail: fetched.detail };
      }
      const cap = options?.maxChars ?? DEFAULT_OBSERVATION_LIMITS.maxTextChars;
      const masked = maskAndAdmitStrings(
        ctx.sessions,
        ctx.threadKey,
        [fetched.url, fetched.contentType, fetched.text],
        Math.max(DEFAULT_OBSERVATION_LIMITS.maxUrlChars, cap),
        Math.max(DEFAULT_OBSERVATION_LIMITS.maxTextChars, cap + DEFAULT_OBSERVATION_LIMITS.maxUrlChars),
      );
      if ("kind" in masked) return masked;
      let text = masked[2] ?? "";
      let truncated = fetched.truncated;
      if (options?.maxChars !== undefined && text.length > options.maxChars) {
        text = text.slice(0, options.maxChars);
        truncated = true;
      }
      return { url: masked[0] ?? "", status: fetched.status, ok: fetched.ok, contentType: masked[1] ?? "", format, text, truncated };
    },

    async matchElementValue(ref, backendNodeId, expectedValue) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0) {
        return refusal("params_not_allowed", "matchElementValue requires a valid backendNodeId.");
      }
      if (!ctx.tabs.matchElementValue) return refusal("unavailable", "Element value matching is not wired on this desktop build.");
      const res = await ctx.tabs.matchElementValue(ref.tabId, backendNodeId, expectedValue);
      if (res === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (res === "unavailable") return refusal("unavailable", "Element value check failed.");
      if (res === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      const recheck = ctx.live(ref);
      if ("kind" in recheck) return recheck;
      return res;
    },

    async fillSecret(requestId, ref, target, value) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (
        typeof target.origin !== "string" ||
        target.origin.length === 0 ||
        typeof value !== "string" ||
        value.length === 0 ||
        (target.backendNodeId !== undefined && (!Number.isSafeInteger(target.backendNodeId) || target.backendNodeId <= 0))
      ) {
        return refusal("params_not_allowed", "fill_secret requires a valid origin, non-empty secret value, and optional target.");
      }
      const originError = checkLiveOrigin(checked.state, checked.tab.url, target.origin);
      if (originError) return originError;
      if (!ctx.tabs.fillSecretField) return refusal("unavailable", "fill_secret is not wired on this desktop build.");
      if (!ctx.sessions.remember(ctx.threadKey, [value], [])) {
        return refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.");
      }
      const fingerprint = `fill_secret|${ref.tabId}|${target.origin}|${target.backendNodeId ?? "active"}|${hashSecret([value])}`;
      const reservation = ctx.ledger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return reservation.receipt;
      if (target.deadlineAt !== undefined && deadlineClock() >= target.deadlineAt) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, target.origin);
      if (recheckOrigin) return ctx.ledger().settle(requestId, recheckOrigin);
      try {
        const status = await ctx.tabs.fillSecretField(ref.tabId, target.backendNodeId, value);
        const mapped = mapDomStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async fillLogin(requestId, ref, target, credentials): Promise<FillDeliveryResult> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      const hasUser = typeof credentials.username === "string" && credentials.username.length > 0;
      const hasPass = typeof credentials.password === "string" && credentials.password.length > 0;
      if (
        typeof target.origin !== "string" ||
        target.origin.length === 0 ||
        (!hasUser && !hasPass) ||
        (target.backendNodeId !== undefined && (!Number.isSafeInteger(target.backendNodeId) || target.backendNodeId <= 0))
      ) {
        return { receipt: refusal("params_not_allowed", "fill_login requires an origin and at least username or password.") };
      }
      const originError = checkLiveOrigin(checked.state, checked.tab.url, target.origin);
      if (originError) return { receipt: originError };
      if (!ctx.tabs.fillLoginFields) return { receipt: refusal("unavailable", "fill_login is not wired on this desktop build.") };
      if (hasPass && credentials.password && !ctx.sessions.remember(ctx.threadKey, [credentials.password], [])) {
        return { receipt: refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.") };
      }
      const fingerprint = `fill_login|${ref.tabId}|${target.origin}|${target.backendNodeId ?? "active"}|${hashSecret([credentials.username ?? "", credentials.password ?? ""])}`;
      const reservation = ctx.ledger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return { receipt: reservation.receipt };
      if (target.deadlineAt !== undefined && deadlineClock() >= target.deadlineAt) {
        return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
      const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, target.origin);
      if (recheckOrigin) return { receipt: ctx.ledger().settle(requestId, recheckOrigin) };
      try {
        const res = await ctx.tabs.fillLoginFields(ref.tabId, target.backendNodeId, credentials);
        if (res === "devtools_open") return { receipt: ctx.ledger().settle(requestId, refusal("devtools_open", "DevTools holds this tab's debugger.")) };
        if (res === "unavailable") return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_login could not be completed.")) };
        if (res === null) return { receipt: ctx.ledger().settle(requestId, refusal("tab_closed", `Tab ${ref.tabId} has no live page.`)) };
        const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
        return { receipt, delivery: res.delivery, filledFields: res.filledFields };
      } catch {
        return { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }) };
      }
    },

    async fillCard(requestId, ref, target, card): Promise<FillDeliveryResult> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      const entries = [card.number, card.expMonth, card.expYear, card.cvc, card.name].filter(
        (v): v is string => typeof v === "string" && v.length > 0,
      );
      if (
        typeof target.origin !== "string" ||
        target.origin.length === 0 ||
        entries.length === 0 ||
        (target.backendNodeId !== undefined && (!Number.isSafeInteger(target.backendNodeId) || target.backendNodeId <= 0))
      ) {
        return { receipt: refusal("params_not_allowed", "fill_card requires an origin and at least one card field.") };
      }
      const originError = checkLiveOrigin(checked.state, checked.tab.url, target.origin);
      if (originError) return { receipt: originError };
      if (!ctx.tabs.fillCardFields) return { receipt: refusal("unavailable", "fill_card is not wired on this desktop build.") };
      const secrets = [card.number, card.cvc].filter((v): v is string => typeof v === "string" && v.length > 0);
      if (secrets.length > 0 && !ctx.sessions.remember(ctx.threadKey, secrets, [])) {
        return { receipt: refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.") };
      }
      const fingerprint = `fill_card|${ref.tabId}|${target.origin}|${target.backendNodeId ?? "active"}|${hashSecret([card.number ?? "", card.expMonth ?? "", card.expYear ?? "", card.cvc ?? "", card.name ?? ""])}`;
      const reservation = ctx.ledger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return { receipt: reservation.receipt };
      if (target.deadlineAt !== undefined && deadlineClock() >= target.deadlineAt) {
        return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
      const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, target.origin);
      if (recheckOrigin) return { receipt: ctx.ledger().settle(requestId, recheckOrigin) };
      try {
        const res = await ctx.tabs.fillCardFields(ref.tabId, target.backendNodeId, card);
        if (res === "devtools_open") return { receipt: ctx.ledger().settle(requestId, refusal("devtools_open", "DevTools holds this tab's debugger.")) };
        if (res === "unavailable") return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_card could not be completed.")) };
        if (res === null) return { receipt: ctx.ledger().settle(requestId, refusal("tab_closed", `Tab ${ref.tabId} has no live page.`)) };
        const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
        return { receipt, delivery: res.delivery, filledFields: res.filledFields };
      } catch {
        return { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }) };
      }
    },
  };
}
