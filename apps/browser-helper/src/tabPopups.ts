import {
  createDynamicSecretRedactor,
  redactText,
  redactUrl,
  type AgentTabSummary,
  type ScreenTabOutcome,
} from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";
import { fitsValueBudget, refused } from "./tabActions.ts";

export interface PopupTabRecord {
  readonly tabId: string;
  readonly threadKey: string;
  readonly generation: number;
  readonly page: PageLike;
  readonly isPopup?: boolean;
  readonly openerTabId?: string;
  adopted?: boolean;
  lastUsedAt: number;
  closed: boolean;
}

export interface PopupOpsDeps<T extends PopupTabRecord = PopupTabRecord> {
  readonly tabs: ReadonlyMap<string, T>;
  readonly wallNow: () => number;
  readonly buildSummary: (tab: T) => Promise<AgentTabSummary>;
  readonly secretsForThread?: (threadKey: string) => ReadonlyArray<string>;
}

const MAX_POPUP_URL_CHARS = 2048;

/**
 * Strips credentials, query parameters, and fragments from popup URLs (OAuth codes, tokens, state)
 * before redacting and surfacing via `list_popups`, `adopt_popup`, or `list_tabs`.
 */
export function scrubPopupUrl(raw: string): string {
  if (!raw || raw.length > MAX_POPUP_URL_CHARS) return "";
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      parsed.username = "";
      parsed.password = "";
      parsed.search = "";
      parsed.hash = "";
      return redactUrl(parsed.toString());
    }
    return redactUrl(raw.split(/[?#]/, 1)[0] ?? "");
  } catch {
    return "";
  }
}

export function resolveOpenerTabId(
  tabs: Iterable<PopupTabRecord>,
  threadKey: string,
  openerPage?: PageLike | null,
): string | undefined {
  let fallback: PopupTabRecord | undefined;
  for (const candidate of tabs) {
    if (candidate.threadKey !== threadKey || candidate.closed || candidate.page.isClosed()) continue;
    if (openerPage && candidate.page === openerPage) return candidate.tabId;
    if (!fallback || candidate.lastUsedAt >= fallback.lastUsedAt) fallback = candidate;
  }
  return fallback?.tabId;
}

function applyThreadSecretRedaction(
  text: string,
  secrets: ReadonlyArray<string>,
): string {
  if (!text || secrets.length === 0) return text;
  const redactor = createDynamicSecretRedactor({ sensitiveValues: secrets, cookies: [] });
  return redactor ? redactor.redactText(text) : text;
}

export async function handleListPopups<T extends PopupTabRecord>(
  deps: PopupOpsDeps<T>,
  threadKey: string,
  request: Readonly<Record<string, unknown>>,
): Promise<ScreenTabOutcome> {
  const openerTabId = request["openerTabId"];
  if (openerTabId !== undefined && typeof openerTabId !== "string") {
    return refused("params_not_allowed");
  }
  const secrets = deps.secretsForThread?.(threadKey) ?? [];
  const popups: AgentTabSummary[] = [];
  for (const tab of deps.tabs.values()) {
    if (tab.threadKey !== threadKey || tab.closed || tab.page.isClosed() || tab.isPopup !== true) continue;
    if (openerTabId !== undefined && tab.openerTabId !== openerTabId) continue;
    const base = await deps.buildSummary(tab);
    popups.push({
      ...base,
      url: applyThreadSecretRedaction(scrubPopupUrl(base.url), secrets),
      title: applyThreadSecretRedaction(redactText(base.title), secrets),
      isPopup: true,
      adopted: tab.adopted === true,
      ...(tab.openerTabId !== undefined ? { openerTabId: tab.openerTabId } : {}),
    });
  }
  const value = { popups };
  return fitsValueBudget(value) ? { kind: "ok", value } : refused("unavailable");
}

export async function handleAdoptPopup<T extends PopupTabRecord>(
  deps: PopupOpsDeps<T>,
  threadKey: string,
  request: Readonly<Record<string, unknown>>,
): Promise<ScreenTabOutcome> {
  const popupTabId = request["popupTabId"] ?? request["tabId"];
  if (typeof popupTabId !== "string" || popupTabId.length === 0) {
    return refused("params_not_allowed");
  }
  const tab = deps.tabs.get(popupTabId);
  if (!tab || tab.threadKey !== threadKey || tab.closed || tab.page.isClosed() || tab.isPopup !== true) {
    return refused("tab_closed");
  }
  tab.adopted = true;
  tab.lastUsedAt = deps.wallNow();
  const summary = await deps.buildSummary(tab);
  const secrets = deps.secretsForThread?.(threadKey) ?? [];
  return {
    kind: "ok",
    tabRef: { threadId: threadKey, tabId: tab.tabId, generation: tab.generation },
    value: {
      owner: threadKey,
      ...(tab.openerTabId !== undefined ? { openerTabId: tab.openerTabId } : {}),
      url: applyThreadSecretRedaction(scrubPopupUrl(summary.url), secrets),
      title: applyThreadSecretRedaction(redactText(summary.title), secrets),
      adopted: true,
    },
  };
}
