// Wave A-2 automation port actions (extracted from AutomationPorts.ts to keep every module well under 900 lines):
// capture/capturePng (CaptureRedaction), listTabs, selectTab, claimTab, keepTab, tabStatus, querySelector,
// selectOption, selectText, uploadFiles, and bounded evaluate (all text masked & admitted via DeliverySession).
import { constants as fsConstants } from "node:fs";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { checkBlockedEvaluateExpression, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import {
  deadlineClock,
  relayDeadlinePassed,
  refusal,
  toAutomationNavState,
  type AgentTabRef,
  type AgentTabSummary,
  type AutomationController,
  type AutomationPort,
  type AutomationReceipt,
  type AutomationRefusal,
  type CapturePngResult,
  type EvaluateTruncation,
  type TabFetchResult,
} from "./AutomationPort.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { DEFAULT_OBSERVATION_LIMITS, maskAndCapSlots, TRUNCATION_MARKER, type Slot } from "./Observation.ts";
import { createSecretRefresher } from "./AutomationSecretRefresh.ts";
import type { AutomationTabSource } from "./AutomationPorts.ts";
import type { AutomationCollabGuards } from "./AutomationCollabGuards.ts";
import { createDocIdentityReader, createSecretFillActions, liveOriginOf, type SecretFence } from "./AutomationSecretFence.ts";
import { popupSummaryMeta } from "./AutomationPopupBridge.ts";
import { createWitnessActions } from "./AutomationWitnessActions.ts";
import { createReloadActions } from "./AutomationReloadAction.ts";
import { preparePdfFetchText } from "../../screen/InlinePdfRead.ts";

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

export interface ActionTabRecord {
  readonly threadKey: string;
  readonly asleep?: { readonly state: DesktopPreviewTabState } | undefined;
  readonly tabId: string;
  generation: number;
  surfaceGeneration: number;
  controller: AutomationController;
  remoteHumanTakeover?: boolean;
  url: string | null;
  closed: boolean;
  kept: boolean;
  keptReason?: string;
  isPopup?: boolean;
  openerTabId?: string;
  adopted?: boolean;
  hidden?: boolean;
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
  readonly fence: SecretFence;
  readonly collabGuards?: AutomationCollabGuards;
  readonly now: () => number;
  readonly isDisposed: () => boolean;
  readonly refOf: (runtimeTabId: string, tab: ActionTabRecord) => AgentTabRef;
  readonly live: (ref: AgentTabRef) => { readonly tab: ActionTabRecord; readonly state: DesktopPreviewTabState } | AutomationRefusal;
  readonly liveForLiveFrame?: (
    ref: AgentTabRef,
    allowHumanOwner: boolean,
  ) => { readonly tab: ActionTabRecord; readonly state: DesktopPreviewTabState } | AutomationRefusal;
  readonly ledger: () => ActionLedger;
  readonly emitState: (runtimeTabId: string, tab: ActionTabRecord, state: DesktopPreviewTabState) => void;
  readonly effect: (
    requestId: string,
    fingerprint: string,
    ref: AgentTabRef,
    run: () => Promise<void>,
    deadlineAt?: number,
    skipCollabGuard?: boolean,
  ) => Promise<AutomationReceipt>;
}

export function rawNavUrlAndTitle(state: DesktopPreviewTabState, fallbackUrl: string | null): { readonly url: string; readonly title: string } {
  return state.navStatus.kind === "Idle" ? { url: fallbackUrl ?? "", title: "" } : { url: state.navStatus.url, title: state.navStatus.title };
}

export function maskHousekeepingPairs(
  sessions: ReturnType<typeof createDeliverySessions>,
  threadKey: string,
  values: ReadonlyArray<string>,
  maxPerSlot: number,
  totalBudget: number,
): ReadonlyArray<string> | AutomationRefusal {
  if (sessions.isLost(threadKey)) return values.map((_, i) => (i % 2 === 0 ? REDACTION_REPLACEMENT : ""));
  const res = maskAndAdmitStrings(sessions, threadKey, values, maxPerSlot, totalBudget);
  return "kind" in res && res.reason === "redaction_history_lost" ? values.map((_, i) => (i % 2 === 0 ? REDACTION_REPLACEMENT : "")) : res;
}

export function maskAndAdmitStrings(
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

function toBoundedNode(value: unknown, depth: number, counter: { count: number; omitted: number }): BoundedNode {
  if (value === null || value === undefined) return { kind: "prim", value: null };
  if (typeof value === "boolean") return { kind: "prim", value };
  if (typeof value === "number") return { kind: "prim", value: Number.isFinite(value) ? value : null };
  if (typeof value === "string") return { kind: "str", value };
  if (depth >= MAX_EVALUATE_DEPTH || counter.count >= MAX_EVALUATE_NODES) {
    if (typeof value === "object") counter.omitted += 1;
    return { kind: "prim", value: null };
  }
  if (Array.isArray(value)) {
    const items: BoundedNode[] = [];
    for (let index = 0; index < value.length; index += 1) {
      if (counter.count >= MAX_EVALUATE_NODES) {
        counter.omitted += value.length - index;
        break;
      }
      counter.count += 1;
      items.push(toBoundedNode(value[index], depth + 1, counter));
    }
    return { kind: "arr", items };
  }
  if (typeof value === "object") {
    const entries: ObjectEntrySlot[] = [];
    const all = Object.entries(value as Record<string, unknown>);
    for (let index = 0; index < all.length; index += 1) {
      if (counter.count >= MAX_EVALUATE_NODES) {
        counter.omitted += all.length - index;
        break;
      }
      const [key, entry] = all[index] as [string, unknown];
      counter.count += 1;
      entries.push({ key, value: toBoundedNode(entry, depth + 1, counter) });
    }
    return { kind: "obj", entries };
  }
  return { kind: "prim", value: null };
}

/** Every string value node (keys excluded) with its text before masking and caps. */
function collectStrings(node: BoundedNode, out: Array<{ readonly node: { value: string }; readonly before: string }>): void {
  if (node.kind === "str") out.push({ node, before: node.value });
  else if (node.kind === "arr") for (const item of node.items) collectStrings(item, out);
  else if (node.kind === "obj") for (const entry of node.entries) collectStrings(entry.value, out);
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

export function maskAndAdmitJsonValue(
  sessions: ReturnType<typeof createDeliverySessions>,
  threadKey: string,
  value: unknown,
): { readonly value: unknown; readonly truncation?: EvaluateTruncation } | AutomationRefusal {
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return masking;
  const counter = { count: 0, omitted: 0 };
  const root = toBoundedNode(value, 0, counter);
  const slots: Slot[] = [];
  collectNodeSlots(root, slots);
  const strings: Array<{ readonly node: { value: string }; readonly before: string }> = [];
  collectStrings(root, strings);
  let cutSlots = false;
  if (slots.length > 0) {
    cutSlots = maskAndCapSlots(slots, masking, MAX_EVALUATE_RESULT_CHARS).cut;
    const admitted = sessions.admit(threadKey, slots);
    if ("kind" in admitted) return admitted;
  }
  const materialized = materializeNode(root);
  if (Buffer.byteLength(JSON.stringify(materialized), "utf8") > MAX_EVALUATE_RESULT_CHARS) {
    return refusal("unavailable", "The evaluation result exceeded the size limit.");
  }
  if (!cutSlots && counter.omitted === 0) return { value: materialized };
  // What came back is partial: say how much, so a cut JSON or HTML string is never read as the whole.
  let totalChars = 0;
  let returnedChars = 0;
  let cutStrings = 0;
  for (const { node, before } of strings) {
    totalChars += before.length;
    const cut = (node.value === "" && before !== "") || (node.value.endsWith(TRUNCATION_MARKER) && !before.endsWith(TRUNCATION_MARKER));
    if (cut) cutStrings += 1;
    returnedChars += cut && node.value !== "" ? node.value.length - TRUNCATION_MARKER.length : node.value.length;
  }
  return { value: materialized, truncation: { totalChars, returnedChars, cutStrings, omittedValues: counter.omitted } };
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

export function createAutomationActions(ctx: ActionContext): Pick<AutomationPort, "capture" | "capturePng" | "captureLiveFrame" | "listTabs" | "selectTab" | "claimTab" | "keepTab" | "tabStatus" | "querySelector" | "selectOption" | "selectText" | "uploadFiles" | "evaluate" | "fetchInTab" | "matchElementValue" | "actionProbe" | "waitInPage" | "primeWitness" | "probeDraggable" | "probeClickTarget" | "fillSecret" | "fillLogin" | "fillCard" | "reload"> & {
  scrollAtPoint(ref: AgentTabRef, input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number; readonly frameId?: string }): Promise<{ readonly scrolled: boolean } | AutomationRefusal>;
  scrollOffsetsAtPoint(ref: AgentTabRef, point: { readonly x: number; readonly y: number; readonly frameId?: string }): Promise<{ readonly left: number; readonly top: number } | AutomationRefusal>;
  settleFrame?(ref: AgentTabRef, frameId?: string): Promise<void>;
} {
  const refreshSecrets = createSecretRefresher(ctx);

  const readDoc = createDocIdentityReader(ctx.tabs);
  const historyWired = typeof ctx.tabs.mainFrameHistoryEntryId === "function";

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
    if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, liveOriginOf(checked.state, checked.tab.url), readDoc, historyWired)) {
      return refusal("redaction_refused", "Screenshots are unavailable after filling a secret until the filled page navigates to a new document or closes.");
    }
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
    const filledSecrets = ctx.fence.secretsForThread(ctx.threadKey);
    const captureOpts =
      options?.region !== undefined || options?.format !== undefined || options?.quality !== undefined || filledSecrets.length > 0
        ? {
            ...(options?.region !== undefined ? { region: options.region } : {}),
            ...(options?.format !== undefined ? { format: options.format } : {}),
            ...(options?.quality !== undefined ? { quality: options.quality } : {}),
            ...(filledSecrets.length > 0 ? { filledSecrets } : {}),
          }
        : undefined;
    const captured = await ctx.tabs.captureRedactedPng(ref.tabId, captureOpts);
    if (captured === "redaction_refused") return refusal("redaction_refused", "The page could not be verified for secrets; no screenshot was taken.");
    if (captured === "transient_frame_navigation") return refusal("transient_frame_navigation", "A frame navigated during screenshot capture; wait briefly and try again.");
    if (captured === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
    if (captured === "capture_timeout") return refusal("capture_timeout", "The browser screenshot timed out waiting for a rendered frame; try again.");
    if (captured === "capture_surface_unavailable") return refusal("capture_surface_unavailable", "The browser tab display surface was unavailable for capture; try again.");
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

  const captureLiveFrame = async (
    ref: AgentTabRef,
    options?: {
      readonly deadlineAt?: number;
      readonly maxWidth?: number;
      readonly quality?: number;
      readonly maxBytes?: number;
      readonly allowHumanOwner?: boolean;
    },
  ): Promise<CapturePngResult | AutomationRefusal> => {
    const allowHumanOwner = options?.allowHumanOwner === true;
    const checkLive = (targetRef: AgentTabRef) =>
      ctx.liveForLiveFrame ? ctx.liveForLiveFrame(targetRef, allowHumanOwner) : ctx.live(targetRef);
    const checked = checkLive(ref);
    if ("kind" in checked) return checked;
    const maxWidth = options?.maxWidth ?? 960;
    const quality = options?.quality ?? 70;
    const maxBytes = options?.maxBytes ?? 256 * 1024;
    if (
      !Number.isSafeInteger(maxWidth) ||
      maxWidth < 16 ||
      maxWidth > 960 ||
      !Number.isSafeInteger(quality) ||
      quality < 1 ||
      quality > 100 ||
      !Number.isSafeInteger(maxBytes) ||
      maxBytes < 1024 ||
      maxBytes > 256 * 1024
    ) {
      return refusal("params_not_allowed", "live_frame options out of bounds.");
    }
    if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
      return refusal("expired", "The deadline passed before the browser acted.");
    }
    const captureRedactedPng = ctx.tabs.captureRedactedPng;
    if (!captureRedactedPng) {
      return refusal("unavailable", "Redacted live frame capture is not wired on this desktop build.");
    }
    const initialOrigin = liveOriginOf(checked.state, checked.tab.url);
    // Serialize with concurrent fill_secret / fill_login / fill_card on the same (threadKey, origin)
    // so live_frame can never observe a DOM mid-fill before recordFill activates the secret fence.
    return ctx.fence.withOriginGate(ctx.threadKey, initialOrigin, async () => {
      const gated = checkLive(ref);
      if ("kind" in gated) return gated;
      const gatedOrigin = liveOriginOf(gated.state, gated.tab.url);
      if (gatedOrigin !== initialOrigin) {
        return refusal("redaction_refused", "The tab navigated to a different origin before live_frame ran; retry the call.");
      }
      if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, gatedOrigin, readDoc, historyWired)) {
        return refusal("redaction_refused", "Live frames are unavailable after filling a secret until the filled page navigates to a new document or closes.");
      }
      if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return refusal("expired", "The deadline passed before the browser acted.");
      }
      const filledSecrets = ctx.fence.secretsForThread(ctx.threadKey);
      const captured = await captureRedactedPng(ref.tabId, {
        format: "jpeg",
        quality,
        maxWidth,
        maxBytes,
        ...(filledSecrets.length > 0 ? { filledSecrets } : {}),
      });
      if (captured === "redaction_refused") return refusal("redaction_refused", "The page could not be verified for secrets; no live frame was taken.");
      if (captured === "transient_frame_navigation") return refusal("transient_frame_navigation", "A frame navigated during live frame capture; try again.");
      if (captured === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (captured === "capture_timeout") return refusal("capture_timeout", "The live frame timed out waiting for a rendered frame; try again.");
      if (captured === "capture_surface_unavailable") return refusal("capture_surface_unavailable", "The browser tab display surface was unavailable for live capture; try again.");
      if (captured === "unavailable") return refusal("unavailable", "The live frame capture failed; try again.");
      if (captured === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      // Fail closed if ownership changed, tab closed/navigated, origin drifted, or secret fence tripped mid-capture.
      const recheck = checkLive(ref);
      if ("kind" in recheck) return recheck;
      const postOrigin = liveOriginOf(recheck.state, recheck.tab.url);
      if (postOrigin !== initialOrigin) {
        return refusal("redaction_refused", "The tab navigated to a different origin during live_frame; no live frame was emitted.");
      }
      if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, postOrigin, readDoc, historyWired)) {
        return refusal("redaction_refused", "Live frames are unavailable after filling a secret until the filled page navigates to a new document or closes.");
      }
      if (captured.mimeType !== "image/jpeg") {
        return refusal("unavailable", "The live frame encoder did not produce JPEG bytes.");
      }
      if (captured.png.byteLength === 0 || captured.png.byteLength > maxBytes) {
        return refusal("image_too_large", "The live frame exceeded the byte budget.");
      }
      return {
        png: captured.png,
        width: captured.width,
        height: captured.height,
        ...(captured.cssWidth !== undefined ? { cssWidth: captured.cssWidth } : {}),
        ...(captured.cssHeight !== undefined ? { cssHeight: captured.cssHeight } : {}),
        mimeType: "image/jpeg",
      };
    });
  };

  return {
    capturePng,
    captureLiveFrame,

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
        const state = ctx.tabs.state(runtimeTabId) ?? tab.asleep?.state ?? null; // a sleeping tab lists as it was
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
          ? maskHousekeepingPairs(ctx.sessions, ctx.threadKey, rawStrings, DEFAULT_OBSERVATION_LIMITS.maxUrlChars, DEFAULT_OBSERVATION_LIMITS.maxTextChars)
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
          ...popupSummaryMeta(entry.tab, ctx.tabs.getPopup?.(entry.runtimeTabId)),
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
        const state = ctx.tabs.state(runtimeTabId) ?? tab.asleep?.state ?? null; // a sleeping tab lists as it was
        if (!state) continue;
        if (hasDirectKey && !matchesDirect(runtimeTabId, tab)) continue;
        if (hasDirectKey && wantUrl === undefined) {
          const raw = rawNavUrlAndTitle(state, tab.url);
          const masked = maskHousekeepingPairs(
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
      if (state.controller === "human" || tab.remoteHumanTakeover === true || ctx.tabs.isExplicitHumanTakeover?.(ref.tabId) === true) {
        return { receipt: refusal("user_in_control", "The person has control of this tab.") };
      }
      const receipt = await ctx.effect(
        requestId,
        `claim|${ref.tabId}`,
        ref,
        async () => {
          if (tab.controller === "human") {
            tab.surfaceGeneration += 1;
            ctx.collabGuards?.markNeedsFreshObserve(ref.tabId);
          }
          tab.controller = "agent";
        },
        options?.deadlineAt,
        true,
      );
      // Replayed successful claims refresh the host after reattach. If a person took control
      // during settlement, that episode already reported human; do not report it twice.
      const currentState = ctx.tabs.state(ref.tabId);
      const latestTab = ctx.agentTabs.get(ref.tabId);
      if (receipt.kind === "dispatched" && currentState && currentState.controller !== "human" && latestTab === tab && !latestTab.remoteHumanTakeover && !tab.closed && tab.generation === ref.generation && tab.controller === "agent") ctx.emitState(ref.tabId, tab, currentState);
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
        true,
      );
      return receipt.kind === "dispatched"
        ? { receipt, kept: true, ...(reason !== undefined ? { reason } : {}) }
        : { receipt };
    },

    async tabStatus(ref) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const raw = rawNavUrlAndTitle(checked.state, checked.tab.url);
      const masked = maskHousekeepingPairs(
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
        ...popupSummaryMeta(checked.tab, ctx.tabs.getPopup?.(ref.tabId)),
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
        (Array.isArray(options.values) && options.values.length >= 1 && options.values.length <= MAX_SELECT_VALUES && options.values.every((item) => typeof item === "string"));
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0 || !validValues || (options.value === undefined && options.label === undefined && options.values === undefined)) {
        return refusal("params_not_allowed", "select requires a valid element and value, label, or 1..64 values.");
      }
      if (!ctx.tabs.selectOption) return refusal("unavailable", "select is not wired on this desktop build.");
      const reservation = ctx.ledger().reserve(
        requestId,
        `select|${ref.tabId}|${backendNodeId}|${options.value ?? ""}|${options.label ?? ""}|${options.values ? JSON.stringify(options.values) : ""}`,
      );
      if (reservation.kind !== "new") return reservation.receipt;
      if (relayDeadlinePassed(requestId, options.deadlineAt)) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
      if (blocked) return ctx.ledger().settle(requestId, blocked);
      try {
        const status = await ctx.tabs.selectOption(ref.tabId, backendNodeId, options);
        const mapped = mapDomStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "selectOption", ctx.now());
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
      if (relayDeadlinePassed(requestId, options.deadlineAt)) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
      if (blocked) return ctx.ledger().settle(requestId, blocked);
      try {
        const status = await ctx.tabs.selectTextInNode(ref.tabId, backendNodeId, options);
        const mapped = mapDomStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "selectText", ctx.now());
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async uploadFiles(requestId, ref, backendNodeId, files, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const invalidFile = (file: unknown) => typeof file !== "string" || file.length === 0 || file.length > MAX_UPLOAD_PATH_CHARS || CONTROL_CHAR_PATTERN.test(file) || !path.isAbsolute(file);
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0 || !Array.isArray(files) || files.length === 0 || files.length > MAX_UPLOAD_FILES || files.some(invalidFile)) {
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
      const reservation = ctx.ledger().reserve(requestId, `upload|${ref.tabId}|${options?.frameId ?? ""}|${backendNodeId}|${files.join("\u0000")}`);
      if (reservation.kind !== "new") return reservation.receipt;
      if (relayDeadlinePassed(requestId, options?.deadlineAt)) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
      if (blocked) return ctx.ledger().settle(requestId, blocked);
      try {
        const status = await ctx.tabs.uploadFiles(ref.tabId, backendNodeId, files, options?.frameId);
        const mapped = mapDomStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "uploadFiles", ctx.now());
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async evaluate(requestId, ref, expression, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      if (typeof expression !== "string" || expression.length === 0 || expression.length > MAX_EVALUATE_CHARS) {
        return { receipt: refusal("params_not_allowed", "evaluate expression must be 1..16384 characters.") };
      }
      if (checkBlockedEvaluateExpression(expression).blocked) return { receipt: refusal("redaction_refused", "evaluate cannot read or modify browser cookies, storage, or credential APIs (document.cookie / cookieStore / localStorage / sessionStorage).") };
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
          const evaluated = await evalFn(ref.tabId, expression, effectiveTimeoutMs);
          if (evaluated === "devtools_open" || evaluated === "expired" || evaluated === "unavailable" || evaluated === null) return unknownAfterDispatch();
          if ("error" in evaluated) {
            return { receipt: ctx.ledger().settle(requestId, evaluated.syntaxError ? refusal("evaluation_failed", "The JavaScript expression had a syntax error and did not run.") : { kind: "unknown", requestId, ref, at: ctx.now(), reason: "evaluation_failed" }) };
          }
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
          if (postRefresh) return postRefresh.reason === "redaction_refused" || postRefresh.reason === "redaction_history_lost" ? { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: postRefresh.reason }) } : unknownAfterDispatch();
          const masked = maskAndAdmitJsonValue(ctx.sessions, ctx.threadKey, evaluated.value);
          if ("kind" in masked) return masked.reason === "redaction_refused" || masked.reason === "redaction_history_lost" ? { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: masked.reason }) } : unknownAfterDispatch();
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

    async probeDraggable(ref, point, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!ctx.tabs.probeDraggableAtPoint) return { draggable: false, text: "" };
      const left = options?.deadlineAt !== undefined ? Math.floor(options.deadlineAt - deadlineClock()) : undefined;
      if (left !== undefined && left <= 0) return refusal("expired", "The deadline passed before the browser acted.");
      const timeoutMs = Math.min(options?.timeoutMs ?? 400, left ?? 400);
      const probed = await ctx.tabs.probeDraggableAtPoint(ref.tabId, point.x, point.y, timeoutMs);
      if (probed === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (probed === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      return probed === "unavailable" ? refusal("unavailable", "Draggable probe unavailable.") : probed;
    },
    async probeClickTarget(ref, target, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const probe = ctx.tabs.probeClickTarget;
      if (!probe) return refusal("unavailable", "The click target probe is not wired on this desktop build.");
      const left = options?.deadlineAt !== undefined ? Math.floor(options.deadlineAt - deadlineClock()) : undefined;
      if (left !== undefined && left <= 0) return refusal("expired", "The deadline passed before the browser acted.");
      const timeoutMs = Math.max(1, Math.min(options?.timeoutMs ?? 400, left ?? 400));
      let timer: ReturnType<typeof setTimeout> | undefined;
      const probed = await Promise.race([
        probe(ref.tabId, target.backendNodeId, { ...(target.frameId !== undefined ? { frameId: target.frameId } : {}), ...(options?.point ? { point: options.point } : {}) }),
        new Promise<"unavailable">((resolve) => { timer = setTimeout(() => resolve("unavailable"), timeoutMs); }),
      ]).finally(() => clearTimeout(timer));
      if (probed === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (probed === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      return probed === "unavailable" ? refusal("unavailable", "Click target probe unavailable.") : { state: probed };
    },
    async scrollAtPoint(ref, input) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!ctx.tabs.scrollByAt) return refusal("unavailable", "Fallback scroll is not wired on this desktop build.");
      const status = await ctx.tabs.scrollByAt(ref.tabId, input);
      if (status === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (status === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
      if (status !== "ok") return refusal("unavailable", "Fallback scroll failed; try again.");
      return { scrolled: true };
    },
    async scrollOffsetsAtPoint(ref, point) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!ctx.tabs.scrollOffsetsAt) return refusal("unavailable", "Scroll offsets are not wired on this desktop build.");
      const offsets = await ctx.tabs.scrollOffsetsAt(ref.tabId, point);
      if (typeof offsets === "object" && offsets !== null) return offsets;
      return mapDomStatus(offsets, ref.tabId) ?? refusal("unavailable", "Scroll offsets could not be read.");
    },
    async settleFrame(ref, frameId) {
      const checked = ctx.live(ref);
      if ("kind" in checked || !ctx.tabs.settleAfterScroll) return;
      await ctx.tabs.settleAfterScroll(ref.tabId, frameId);
    },

    ...createSecretFillActions(ctx),
    ...createWitnessActions(ctx),
    ...createReloadActions(ctx),
  };
}
