// Bridges TabLife's ManagedPopupRegistry into AutomationPorts & ScreenRelay (B-P1-2).
// Keeps OAuth/login popups strictly thread-isolated, secret-redacted via DeliverySession,
// discoverable via listTabs()/listPopups(), and adoptable via selectTab()/adoptPopup().
import type { ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { canonicalLoopbackOrigin } from "./egressGuard.ts";
import { DEFAULT_OBSERVATION_LIMITS, maskAndCapSlots, type Slot } from "./Observation.ts";
import {
  refusal,
  type AgentTabRef,
  type AgentTabSummary,
  type AutomationController,
  type AutomationPort,
  type AutomationRefusal,
} from "./AutomationPort.ts";

export interface PopupBridgeTabRecord {
  readonly threadKey: string;
  readonly tabId: string;
  generation: number;
  controller: AutomationController;
  surfaceGeneration: number;
  humanInputActive: boolean;
  webContentsId: number | null;
  authorizedLoopbackOrigin: string | null;
  inFlightAgentNavOrigin: string | null;
  kept: boolean;
  keptReason?: string | undefined;
  closed: boolean;
  url: string | null;
  seen: boolean;
  isPopup?: boolean | undefined;
  openerTabId?: string | undefined;
  adopted?: boolean | undefined;
  hidden?: boolean | undefined;
  logs?: { stop(): void } | undefined;
  logsStarting?: boolean | undefined;
}

export type PopupBridgeSessionPort = Pick<ReturnType<typeof createDeliverySessions>, "masking" | "admit">;

export interface PopupBridgeContext {
  readonly threadKey: string;
  readonly isDisposed: () => boolean;
  readonly agentTabs: Map<string, PopupBridgeTabRecord>;
  readonly sessions: PopupBridgeSessionPort;
  readonly refOf: (runtimeTabId: string, tab: PopupBridgeTabRecord) => AgentTabRef;
  readonly listPopups?: (openerTabId?: string) => ReadonlyArray<ManagedPopupTabRecord>;
  readonly getPopup?: (popupTabId: string) => ManagedPopupTabRecord | undefined;
  readonly adoptPopup?: (popupTabId: string) => boolean;
  readonly onPopupAdopted?: (popup: ManagedPopupTabRecord, record: PopupBridgeTabRecord) => void;
  readonly onPopupClosed?: (popup: ManagedPopupTabRecord, record: PopupBridgeTabRecord) => void;
}

function maskStrings(
  sessions: PopupBridgeSessionPort,
  threadKey: string,
  values: ReadonlyArray<string>,
): ReadonlyArray<string> | AutomationRefusal {
  if (values.length === 0) return [];
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return masking;
  const copy = [...values];
  const slots: Slot[] = copy.map((_, idx) => ({
    get: () => copy[idx] ?? "",
    set: (next) => {
      copy[idx] = next;
    },
    max: DEFAULT_OBSERVATION_LIMITS.maxUrlChars,
  }));
  maskAndCapSlots(slots, masking, DEFAULT_OBSERVATION_LIMITS.maxTextChars);
  const admitted = sessions.admit(threadKey, slots);
  if ("kind" in admitted) return admitted;
  return copy;
}

export function scrubPopupUrl(raw: string): string {
  if (!raw) return "";
  if (raw.length > DEFAULT_OBSERVATION_LIMITS.maxUrlChars) return "";
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      parsed.username = "";
      parsed.password = "";
      parsed.search = "";
      parsed.hash = "";
      return parsed.toString();
    }
    return raw.split(/[?#]/, 1)[0] ?? "";
  } catch {
    return "";
  }
}

function popupLiveUrlAndTitle(popup: ManagedPopupTabRecord): { readonly url: string; readonly title: string } {
  const wc = popup.webContents;
  if (!wc || wc.isDestroyed()) return { url: scrubPopupUrl(popup.url), title: "" };
  let url = popup.url;
  let title = "";
  try {
    const liveUrl = typeof wc.getURL === "function" ? wc.getURL() : "";
    if (liveUrl && !(liveUrl.toLowerCase() === "about:blank" && /^https?:/i.test(popup.url))) {
      url = liveUrl;
    }
  } catch {
    // Keep recorded popup URL.
  }
  try {
    title = typeof wc.getTitle === "function" ? wc.getTitle() : "";
  } catch {
    title = "";
  }
  return { url: scrubPopupUrl(url), title };
}

function threadOwnedPopups(ctx: PopupBridgeContext, openerFilter?: string): ReadonlyArray<ManagedPopupTabRecord> {
  if (!ctx.listPopups) return [];
  const ownedOpeners = new Set<string>();
  for (const [runtimeTabId, tab] of ctx.agentTabs) {
    if (tab.threadKey === ctx.threadKey && !tab.closed) {
      ownedOpeners.add(runtimeTabId);
      ownedOpeners.add(tab.tabId);
    }
  }
  if (ownedOpeners.size === 0) return [];
  const all = openerFilter !== undefined ? ctx.listPopups(openerFilter) : ctx.listPopups();
  return all.filter(
    (popup) =>
      popup.openerTabId !== undefined &&
      ownedOpeners.has(popup.openerTabId) &&
      popup.webContents !== undefined &&
      !popup.webContents.isDestroyed(),
  );
}

export function popupSummaryMeta(
  tab: { readonly isPopup?: boolean; readonly openerTabId?: string; readonly adopted?: boolean; readonly hidden?: boolean },
  livePopup: ManagedPopupTabRecord | undefined,
): Partial<Pick<AgentTabSummary, "isPopup" | "openerTabId" | "adopted" | "hidden">> {
  const isPopup = tab.isPopup === true || livePopup !== undefined;
  if (!isPopup) return {};
  const openerTabId = tab.openerTabId ?? livePopup?.openerTabId;
  const adopted = livePopup !== undefined ? livePopup.adopted : tab.adopted;
  const hidden = livePopup !== undefined ? livePopup.hidden : tab.hidden;
  return {
    isPopup: true,
    ...(openerTabId !== undefined ? { openerTabId } : {}),
    ...(adopted !== undefined ? { adopted } : {}),
    ...(hidden !== undefined ? { hidden } : {}),
  };
}

export function scrubPopupObservationDraft(
  draft: import("./Observation.ts").ObservationDraft,
): import("./Observation.ts").ObservationDraft {
  const scrubbedTopUrl = scrubPopupUrl(draft.url);
  return {
    ...draft,
    url: scrubbedTopUrl,
    frames: draft.frames.map((frame, index) =>
      index === 0 && frame.parentFrameId === null && frame.url !== undefined ? { ...frame, url: scrubbedTopUrl } : frame,
    ),
  };
}

/** Synthesizes a minimal live PreviewTabState for an adopted managed popup WebContents. */
export function syntheticPopupTabState(popup: ManagedPopupTabRecord): DesktopPreviewTabState | null {
  const wc = popup.webContents;
  if (!wc || wc.isDestroyed()) return null;
  const { url, title } = popupLiveUrlAndTitle(popup);
  const loading = wc.isLoadingMainFrame?.() === true;
  return {
    tabId: popup.tabId,
    webContentsId: wc.id,
    navStatus: loading ? { kind: "Loading", url, title } : { kind: "Success", url, title },
    canGoBack: wc.navigationHistory?.canGoBack?.() === true,
    canGoForward: wc.navigationHistory?.canGoForward?.() === true,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "agent",
    capturing: false,
    unresponsive: false,
    downloading: false,
    slowLoading: false,
    updatedAt: new Date().toISOString(),
  };
}

export function createAutomationPopupActions(
  ctx: PopupBridgeContext,
  base: Pick<AutomationPort, "listTabs" | "selectTab">,
): Pick<AutomationPort, "listTabs" | "selectTab" | "listPopups" | "adoptPopup"> {
  const ensureAdoptedAgentTab = (popup: ManagedPopupTabRecord): PopupBridgeTabRecord => {
    ctx.adoptPopup?.(popup.tabId);
    const { url } = popupLiveUrlAndTitle(popup);
    const existing = ctx.agentTabs.get(popup.tabId);
    if (existing && existing.threadKey === ctx.threadKey && !existing.closed) {
      existing.isPopup = true;
      existing.adopted = true;
      existing.hidden = popup.hidden;
      existing.webContentsId = popup.webContents.id;
      if (popup.openerTabId !== undefined) existing.openerTabId = popup.openerTabId;
      if (url) existing.url = url;
      return existing;
    }
    const openerTab = popup.openerTabId
      ? (ctx.agentTabs.get(popup.openerTabId) ??
        [...ctx.agentTabs.values()].find(
          (candidate) =>
            candidate.threadKey === ctx.threadKey &&
            !candidate.closed &&
            candidate.tabId === popup.openerTabId,
        ))
      : undefined;
    const openerLoopback = openerTab?.authorizedLoopbackOrigin ?? null;
    const popupLoopback = canonicalLoopbackOrigin(url);
    // Fail closed: a popup whose opener cannot be verified never inherits or self-grants loopback access.
    const authorizedLoopbackOrigin =
      openerTab === undefined
        ? null
        : popupLoopback !== null
          ? popupLoopback === openerLoopback
            ? popupLoopback
            : null
          : url === "" || url === "about:blank"
            ? openerLoopback
            : null;
    const record: PopupBridgeTabRecord = {
      threadKey: ctx.threadKey,
      tabId: popup.tabId,
      generation: 1,
      controller: "agent",
      surfaceGeneration: 1,
      humanInputActive: false,
      webContentsId: popup.webContents.id,
      authorizedLoopbackOrigin,
      inFlightAgentNavOrigin: null,
      kept: false,
      closed: false,
      url,
      seen: true,
      isPopup: true,
      ...(popup.openerTabId !== undefined ? { openerTabId: popup.openerTabId } : {}),
      adopted: true,
      hidden: popup.hidden,
    };
    ctx.agentTabs.set(popup.tabId, record);
    popup.webContents.once?.("destroyed", () => {
      if (ctx.onPopupClosed) {
        ctx.onPopupClosed(popup, record);
      } else if (!record.closed) {
        record.closed = true;
        record.logs?.stop();
        record.logs = undefined;
        ctx.agentTabs.delete(popup.tabId);
      }
    });
    ctx.onPopupAdopted?.(popup, record);
    return record;
  };

  const toPopupSummaries = (
    popups: ReadonlyArray<ManagedPopupTabRecord>,
  ): ReadonlyArray<AgentTabSummary> | AutomationRefusal => {
    if (popups.length === 0) return [];
    const raw: string[] = [];
    for (const popup of popups) {
      const live = popupLiveUrlAndTitle(popup);
      raw.push(live.url, live.title);
    }
    const masked = maskStrings(ctx.sessions, ctx.threadKey, raw);
    if ("kind" in masked) return masked;
    return popups.map((popup, index) => {
      const existing = ctx.agentTabs.get(popup.tabId);
      const activeTab = existing && !existing.closed ? existing : undefined;
      const loading = popup.webContents.isLoadingMainFrame?.() === true;
      return {
        tabId: popup.tabId,
        url: masked[index * 2] ?? "",
        title: masked[index * 2 + 1] ?? "",
        loading,
        canGoBack: popup.webContents.navigationHistory?.canGoBack?.() === true,
        canGoForward: popup.webContents.navigationHistory?.canGoForward?.() === true,
        controller: activeTab?.controller ?? ("agent" as const),
        navPhase: loading ? ("loading" as const) : ("loaded" as const),
        surfaceGeneration: activeTab?.surfaceGeneration ?? 1,
        kept: activeTab?.kept ?? false,
        ...(activeTab?.keptReason !== undefined ? { keptReason: activeTab.keptReason } : {}),
        isPopup: true,
        ...(popup.openerTabId !== undefined ? { openerTabId: popup.openerTabId } : {}),
        adopted: popup.adopted,
        hidden: popup.hidden,
      };
    });
  };

  return {
    async listTabs() {
      const baseRes = await base.listTabs();
      if ("kind" in baseRes) return baseRes;
      const existingIds = new Set(baseRes.tabs.map((tab) => tab.tabId));
      const extraPopups = threadOwnedPopups(ctx).filter((popup) => !existingIds.has(popup.tabId));
      const popupSummaries = toPopupSummaries(extraPopups);
      if ("kind" in popupSummaries) return popupSummaries;
      return { tabs: [...baseRes.tabs, ...popupSummaries] };
    },

    async selectTab(query) {
      const baseRes = await base.selectTab(query);
      if (!("kind" in baseRes) || baseRes.reason !== "tab_closed") return baseRes;
      const popups = threadOwnedPopups(ctx);
      if (popups.length === 0) return baseRes;
      const wantTabId = typeof query.tabId === "string" && query.tabId.length > 0 ? query.tabId : undefined;
      const wantUrl = typeof query.url === "string" && query.url.length > 0 ? query.url : undefined;
      const wantMentionId = typeof query.mentionId === "string" && query.mentionId.length > 0 ? query.mentionId : undefined;
      const wantIdentity = typeof query.identity === "string" && query.identity.length > 0 ? query.identity : undefined;
      const strippedMention = wantMentionId?.replace(/^tab:/, "");
      const hasDirect = wantTabId !== undefined || wantMentionId !== undefined || wantIdentity !== undefined;
      const raw: string[] = [];
      for (const popup of popups) {
        const live = popupLiveUrlAndTitle(popup);
        raw.push(live.url, live.title);
      }
      const masked = maskStrings(ctx.sessions, ctx.threadKey, raw);
      if ("kind" in masked) return masked;
      for (let i = 0; i < popups.length; i += 1) {
        const popup = popups[i];
        if (!popup) continue;
        const directMatch =
          !hasDirect ||
          ((wantTabId === undefined || popup.tabId === wantTabId) &&
            (wantMentionId === undefined || popup.tabId === wantMentionId || popup.tabId === strippedMention) &&
            (wantIdentity === undefined || popup.tabId === wantIdentity));
        if (!directMatch) continue;
        const maskedUrl = masked[i * 2] ?? "";
        const maskedTitle = masked[i * 2 + 1] ?? "";
        if (wantUrl !== undefined && maskedUrl !== wantUrl && !maskedUrl.includes(wantUrl)) continue;
        const adopted = ensureAdoptedAgentTab(popup);
        return {
          tabRef: ctx.refOf(popup.tabId, adopted),
          owner: ctx.threadKey,
          url: maskedUrl,
          title: maskedTitle,
        };
      }
      return baseRes;
    },

    async listPopups(openerTabId) {
      if (ctx.isDisposed()) return refusal("disconnected", "This automation port was disposed.");
      const popups = threadOwnedPopups(ctx, openerTabId);
      const summaries = toPopupSummaries(popups);
      if ("kind" in summaries) return summaries;
      return { popups: summaries };
    },

    async adoptPopup(popupTabId) {
      if (ctx.isDisposed()) return refusal("disconnected", "This automation port was disposed.");
      if (typeof popupTabId !== "string" || popupTabId.length === 0) {
        return refusal("params_not_allowed", "adopt_popup requires a non-empty popupTabId.");
      }
      const owned = threadOwnedPopups(ctx);
      const popup = owned.find((candidate) => candidate.tabId === popupTabId);
      if (!popup) {
        return refusal("tab_closed", `Popup ${popupTabId} is not an open popup owned by this thread.`);
      }
      const live = popupLiveUrlAndTitle(popup);
      const masked = maskStrings(ctx.sessions, ctx.threadKey, [live.url, live.title]);
      if ("kind" in masked) return masked;
      const adopted = ensureAdoptedAgentTab(popup);
      return {
        tabRef: ctx.refOf(popup.tabId, adopted),
        owner: ctx.threadKey,
        ...(popup.openerTabId !== undefined ? { openerTabId: popup.openerTabId } : {}),
        url: masked[0] ?? "",
        title: masked[1] ?? "",
        adopted: true,
      };
    },
  };
}

/** Attaches navigation listeners on an adopted popup WebContents so surfaceGeneration, loopback auth, and secret-fence stay current. */
export function attachAdoptedPopupLifecycle(input: {
  readonly popup: ManagedPopupTabRecord;
  readonly tab: PopupBridgeTabRecord;
  readonly isDestroyed: () => boolean;
  readonly popupCleanups: Map<string, () => void>;
  readonly emit: (
    runtimeTabId: string,
    tab: PopupBridgeTabRecord,
    state: DesktopPreviewTabState | null,
    reset: "opened" | "navigated",
  ) => void;
  readonly startLogs: (runtimeTabId: string, tab: PopupBridgeTabRecord) => Promise<unknown>;
  readonly onNavigated?: (tabId: string) => void;
}): void {
  const { popup, tab, isDestroyed, popupCleanups, emit, startLogs, onNavigated } = input;
  emit(popup.tabId, tab, syntheticPopupTabState(popup), "opened");
  if (tab.webContentsId !== null && tab.logs === undefined && !tab.logsStarting) {
    tab.logsStarting = true;
    void startLogs(popup.tabId, tab).finally(() => {
      tab.logsStarting = false;
    });
  }
  const prevCleanup = popupCleanups.get(popup.tabId);
  if (prevCleanup) {
    popupCleanups.delete(popup.tabId);
    prevCleanup();
  }
  const onNavigate = (_event?: unknown, navigatedUrl?: unknown) => {
    if (tab.closed || isDestroyed()) return;
    tab.surfaceGeneration += 1;
    let rawUrl = typeof navigatedUrl === "string" && navigatedUrl.length > 0 ? navigatedUrl : "";
    if (!rawUrl && !popup.webContents.isDestroyed()) {
      try {
        rawUrl = typeof popup.webContents.getURL === "function" ? popup.webContents.getURL() : "";
      } catch {
        rawUrl = "";
      }
    }
    const scrubbed = scrubPopupUrl(rawUrl);
    if (scrubbed) {
      tab.url = scrubbed;
      const committedLoopback = canonicalLoopbackOrigin(scrubbed);
      if (tab.inFlightAgentNavOrigin !== null && committedLoopback === tab.inFlightAgentNavOrigin) {
        tab.inFlightAgentNavOrigin = null;
      } else if (
        tab.inFlightAgentNavOrigin === null &&
        tab.authorizedLoopbackOrigin !== null &&
        committedLoopback !== tab.authorizedLoopbackOrigin
      ) {
        tab.authorizedLoopbackOrigin = null;
      }
    }
    onNavigated?.(popup.tabId);
    emit(popup.tabId, tab, syntheticPopupTabState(popup), "navigated");
  };
  popup.webContents.on?.("did-navigate", onNavigate as never);
  popup.webContents.on?.("did-navigate-in-page", onNavigate as never);
  popupCleanups.set(popup.tabId, () => {
    try {
      popup.webContents.off?.("did-navigate", onNavigate as never);
      popup.webContents.off?.("did-navigate-in-page", onNavigate as never);
    } catch {
      // Ignore listener detach errors on destroyed popup WebContents.
    }
  });
}
