// Bridges TabLife's ManagedPopupRegistry into AutomationPorts & ScreenRelay (B-P1-2).
// Keeps OAuth/login popups strictly thread-isolated, secret-redacted via DeliverySession,
// discoverable via listTabs()/listPopups(), and adoptable via selectTab()/adoptPopup().
import type { ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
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
  return {
    tabId: popup.tabId,
    webContentsId: wc.id,
    navStatus: { kind: "Success", url, title },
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
      if (popup.openerTabId !== undefined) existing.openerTabId = popup.openerTabId;
      if (url) existing.url = url;
      return existing;
    }
    const record: PopupBridgeTabRecord = {
      threadKey: ctx.threadKey,
      tabId: popup.tabId,
      generation: 1,
      controller: "agent",
      surfaceGeneration: 1,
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
      record.closed = true;
      record.logs?.stop();
      record.logs = undefined;
      ctx.agentTabs.delete(popup.tabId);
    });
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
    return popups.map((popup, index) => ({
      tabId: popup.tabId,
      url: masked[index * 2] ?? "",
      title: masked[index * 2 + 1] ?? "",
      loading: false,
      canGoBack: popup.webContents.navigationHistory?.canGoBack?.() === true,
      canGoForward: popup.webContents.navigationHistory?.canGoForward?.() === true,
      controller: "agent" as const,
      navPhase: "loaded" as const,
      surfaceGeneration: 1,
      kept: false,
      isPopup: true,
      ...(popup.openerTabId !== undefined ? { openerTabId: popup.openerTabId } : {}),
      adopted: popup.adopted,
      hidden: popup.hidden,
    }));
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
