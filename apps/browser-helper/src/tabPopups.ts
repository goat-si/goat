import { redactUrl } from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";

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

const MAX_POPUP_URL_CHARS = 2048;

/**
 * Strips credentials, query parameters, and fragments from popup URLs (OAuth codes, tokens, state)
 * before redacting and surfacing via `list_tabs` / `select_tab`.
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

const POPUP_SUFFIX = ":popup:";

/** The top-level tab a popup belongs to: a popup opened by a popup counts against its root opener, as in Electron. */
export function popupRootTabId(openerTabId: string): string {
  const at = openerTabId.indexOf(POPUP_SUFFIX);
  return at === -1 ? openerTabId : openerTabId.slice(0, at);
}

/**
 * Allocates the next `<rootOpenerTabId>:popup:<n>` id, numbering each opener's popups from 1 and never reusing a
 * number (Electron's `createPreviewPopupLifecycle` in `apps/desktop/src/preview/PopupLifecycle.ts`).
 */
export function managedPopupTabId(openerTabId: string, seqByOpener: Map<string, number>): string {
  const root = popupRootTabId(openerTabId);
  const next = (seqByOpener.get(root) ?? 0) + 1;
  seqByOpener.set(root, next);
  return `${root}${POPUP_SUFFIX}${next}`;
}
