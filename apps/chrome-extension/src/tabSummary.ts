import { BridgeOperationError, type ExternalTabStatus, type ExternalTabSummary } from "./protocol.ts";

export function committedTabUrl(tab: chrome.tabs.Tab): string {
  return typeof tab.url === "string" && tab.url.length > 0 ? tab.url : "about:blank";
}

export function pendingTabUrl(tab: chrome.tabs.Tab): string | undefined {
  return typeof tab.pendingUrl === "string" && tab.pendingUrl.length > 0 ? tab.pendingUrl : undefined;
}

export function normalizeTabStatus(tab: chrome.tabs.Tab): ExternalTabStatus {
  if (tab.status === "loading" || tab.status === "complete" || tab.status === "unloaded") {
    return tab.status;
  }
  if (tab.discarded === true) return "unloaded";
  if (pendingTabUrl(tab) !== undefined) return "loading";
  if (typeof tab.url !== "string" || tab.url.length === 0) return "loading";
  return "complete";
}

export function originOfTabUrl(raw: string): string {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.origin : "";
  } catch {
    return "";
  }
}

export function tabGroupIdOrNull(tab: chrome.tabs.Tab): number | null {
  return tab.groupId !== undefined && tab.groupId !== -1 ? tab.groupId : null;
}

export function assertTrackedInspectableTab(
  externalTabId: number,
  tracked: boolean,
  tab: chrome.tabs.Tab | null,
): chrome.tabs.Tab {
  const refuse = (code: string, message: string) =>
    new BridgeOperationError({ code, message, nothingSent: true });
  if (!tracked) throw refuse("user_owned_tab", `Tab ${externalTabId} is not tracked by GOAT.`);
  if (!tab || tab.id === undefined) throw refuse("tab_closed", `Tab ${externalTabId} no longer exists.`);
  if (tab.incognito) throw refuse("restricted_url", "Incognito tabs cannot be inspected by GOAT.");
  return tab;
}

export function toExternalTabSummary(params: {
  readonly tab: chrome.tabs.Tab;
  readonly origin: string;
  readonly groupId: number | null;
  readonly windowMinimized: boolean | undefined;
  readonly agentOwned: boolean;
  readonly incognito?: boolean;
}): ExternalTabSummary {
  const { tab, origin, groupId, windowMinimized, agentOwned } = params;
  const pending = pendingTabUrl(tab);
  return {
    externalTabId: tab.id ?? -1,
    windowId: tab.windowId,
    url: committedTabUrl(tab),
    ...(pending !== undefined ? { pendingUrl: pending } : {}),
    status: normalizeTabStatus(tab),
    origin,
    title: tab.title ?? "",
    active: tab.active,
    pinned: tab.pinned,
    incognito: params.incognito ?? tab.incognito,
    discarded: tab.discarded === true,
    ...(windowMinimized !== undefined ? { windowMinimized } : {}),
    groupId,
    agentOwned,
  };
}
