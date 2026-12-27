// Wave A-2 automation port actions (extracted from AutomationPorts.ts to keep every module strictly under 600 lines):
// capture/capturePng (CaptureRedaction), listTabs, selectTab, claimTab, keepTab, tabStatus, querySelector,
// plus delegated live-frame, DOM-form, evaluate/fetch, secret-fill, witness, and reload action modules.
import { REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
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
} from "./AutomationPort.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { DEFAULT_OBSERVATION_LIMITS, maskAndCapSlots, type Slot } from "./Observation.ts";
import type { AutomationTabSource } from "./AutomationPorts.ts";
import type { AutomationCollabGuards } from "./AutomationCollabGuards.ts";
import { createDocIdentityReader, createSecretFillActions, liveOriginOf, type SecretFence } from "./AutomationSecretFence.ts";
import { popupSummaryMeta } from "./AutomationPopupBridge.ts";
import { createWitnessActions } from "./AutomationWitnessActions.ts";
import { createReloadActions } from "./AutomationReloadAction.ts";
import { createCaptureLiveFrameAction, type LiveFrameCaptureOptions } from "./AutomationLiveFrameAction.ts";
import { createEvaluateAndFetchActions } from "./AutomationEvaluateAction.ts";
import { createDomFormActions, mapDomActionStatus } from "./AutomationDomFormActions.ts";

const MAX_SELECTOR_CHARS = 2_048;
const MAX_KEEP_REASON_CHARS = 256;

export interface ActionTabRecord {
  readonly emulation?: import("../../screen/ScreenTabEmulate.ts").TabEmulationState | null;
  readonly threadKey: string;
  readonly origin?: "agent" | "person";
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
  lastEffectAt?: number;
  lastEffectStartedAt?: number;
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

export function createAutomationActions(ctx: ActionContext): Omit<Pick<AutomationPort, "capture" | "capturePng" | "captureLiveFrame" | "listTabs" | "selectTab" | "claimTab" | "keepTab" | "tabStatus" | "querySelector" | "selectOption" | "selectText" | "uploadFiles" | "classifyEditableInput" | "setSpecializedInputValue" | "evaluate" | "fetchInTab" | "matchElementValue" | "actionProbe" | "waitInPage" | "primeWitness" | "probeDraggable" | "probeClickTarget" | "fillSecret" | "fillLogin" | "fillCard" | "reload">, "captureLiveFrame"> & {
  captureLiveFrame(ref: AgentTabRef, options?: LiveFrameCaptureOptions): Promise<CapturePngResult | AutomationRefusal>;
  scrollAtPoint(ref: AgentTabRef, input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number; readonly frameId?: string }): Promise<{ readonly scrolled: boolean } | AutomationRefusal>;
  scrollOffsetsAtPoint(ref: AgentTabRef, point: { readonly x: number; readonly y: number; readonly frameId?: string }): Promise<{ readonly left: number; readonly top: number } | AutomationRefusal>;
  scrollClearOfSticky(ref: AgentTabRef, target: { readonly backendNodeId: number; readonly frameId?: string }): Promise<{ readonly scrolled: boolean } | AutomationRefusal>;
  settleFrame?(ref: AgentTabRef, frameId?: string): Promise<void>;
  surfaceOf(ref: AgentTabRef): number | null;
} {
  const readDoc = createDocIdentityReader(ctx.tabs);
  const historyWired = typeof ctx.tabs.mainFrameHistoryEntryId === "function";
  const captureLiveFrame = createCaptureLiveFrameAction(ctx);

  const capturePng = async (
    ref: AgentTabRef,
    options?: {
      readonly deadlineAt?: number;
      readonly fullPage?: boolean;
      readonly nativePixels?: boolean;
      readonly region?: { readonly x: number; readonly y: number; readonly width: number; readonly height: number };
      readonly format?: "png" | "jpeg";
      readonly quality?: number;
    },
  ): Promise<CapturePngResult | AutomationRefusal> => {
    const checked = ctx.live(ref);
    if ("kind" in checked) return checked;
    if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, liveOriginOf(checked.state, checked.tab.url), readDoc, historyWired)) {
      return refusal("redaction_refused", "Screenshots are unavailable after filling a secret until the filled page navigates to a new document or closes.", {
        rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none",
      });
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
    const viewport = checked.tab.emulation?.viewport;
    const captureOpts =
      viewport || options?.fullPage || options?.nativePixels || options?.region !== undefined || options?.format !== undefined || options?.quality !== undefined || filledSecrets.length > 0
        ? {
            ...(viewport ? { viewport } : {}),
            ...(options?.fullPage ? { fullPage: true } : {}),
            ...(options?.nativePixels ? { nativePixels: true } : {}),
            ...(options?.region !== undefined ? { region: options.region } : {}),
            ...(options?.format !== undefined ? { format: options.format } : {}),
            ...(options?.quality !== undefined ? { quality: options.quality } : {}),
            ...(filledSecrets.length > 0 ? { filledSecrets } : {}),
          }
        : undefined;
    const captured = await ctx.tabs.captureRedactedPng(ref.tabId, captureOpts);
    if (captured === "redaction_refused") return refusal("redaction_refused", "The page could not be verified for secrets; no screenshot was taken.");
    if (captured !== null && typeof captured === "object" && "refused" in captured)
      return refusal(captured.refused, "The page could not be verified for secrets; no screenshot was taken.", captured.diagnostic);
    if (captured === "transient_frame_navigation") return refusal("transient_frame_navigation", "A frame navigated during screenshot capture; wait briefly and try again.");
    if (captured === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
    if (captured === "capture_timeout") return refusal("capture_timeout", "The browser screenshot timed out waiting for a rendered frame; try again.");
    if (captured === "capture_surface_unavailable") return refusal("capture_surface_unavailable", "The browser tab display surface was unavailable for capture; try again.");
    if (captured === "unavailable") return refusal("unavailable", "The screenshot capture failed; try again.");
    if (captured === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
    const recheck = ctx.live(ref);
    if ("kind" in recheck) return recheck;
    return {
      ...(options?.fullPage ? { fullPage: true } : {}),
      ...(options?.nativePixels ? { nativePixels: true } : {}),
      ...(viewport ? { emulatedViewport: true } : {}),
      png: captured.png,
      width: captured.width,
      height: captured.height,
      ...(captured.cssWidth !== undefined ? { cssWidth: captured.cssWidth } : {}),
      ...(captured.cssHeight !== undefined ? { cssHeight: captured.cssHeight } : {}),
      ...(captured.dpr !== undefined ? { dpr: captured.dpr } : {}),
      ...(captured.pageScaleFactor !== undefined ? { pageScaleFactor: captured.pageScaleFactor } : {}),
      ...(captured.visualViewport !== undefined ? { visualViewport: captured.visualViewport } : {}),
      ...(captured.source !== undefined ? { source: captured.source } : {}),
      mimeType: captured.mimeType ?? "image/png",
    };
  };

  return {
    surfaceOf: (ref) => {
      const checked = ctx.live(ref);
      return "kind" in checked ? null : checked.tab.surfaceGeneration;
    },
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
          ...(entry.tab.origin === "person" ? { openedBy: "person" as const } : {}),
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

    ...createDomFormActions(ctx),
    ...createEvaluateAndFetchActions(ctx),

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
    async scrollClearOfSticky(ref, target) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!ctx.tabs.scrollClearOfSticky) return refusal("unavailable", "The sticky bar scroll is not wired on this desktop build.");
      const status = await ctx.tabs.scrollClearOfSticky(ref.tabId, target.backendNodeId, target.frameId);
      if (typeof status === "boolean") return { scrolled: status };
      return mapDomActionStatus(status, ref.tabId) ?? refusal("unavailable", "The target could not be scrolled; try again.");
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
      return mapDomActionStatus(offsets, ref.tabId) ?? refusal("unavailable", "Scroll offsets could not be read.");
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
