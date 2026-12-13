import type { AgentCursorPhase, AgentCursorSnapshot } from "@goat2/contracts-rs";

const POPUP_SUFFIX_RE = /:popup:([0-9]+)$/;

/**
 * Extracts the underlying browser tab id from a serialized 4-tuple runtime tab id
 * (`[environmentId, threadId, serverEpoch | null, tabId]` with optional `:popup:<n>` suffix,
 * see previewRuntimeTabId.ts). Returns null when `targetId` is not a valid 4-tuple runtime tab id.
 */
export function extractRuntimeTabId(targetId: string | null | undefined): string | null {
  if (typeof targetId !== "string") return null;
  const trimmed = targetId.trim();
  const popupMatch = POPUP_SUFFIX_RE.exec(trimmed);
  const tuplePart = popupMatch ? trimmed.slice(0, popupMatch.index) : trimmed;
  if (!tuplePart.startsWith("[") || !tuplePart.endsWith("]")) return null;
  try {
    const parsed: unknown = JSON.parse(tuplePart);
    if (!Array.isArray(parsed) || parsed.length !== 4) return null;
    const [envId, threadId, serverEpoch, tabId] = parsed;
    if (
      typeof envId !== "string" ||
      envId.trim().length === 0 ||
      typeof threadId !== "string" ||
      threadId.trim().length === 0 ||
      (serverEpoch !== null && typeof serverEpoch !== "string") ||
      typeof tabId !== "string" ||
      tabId.trim().length === 0
    ) {
      return null;
    }
    const trimmedTab = tabId.trim();
    if (trimmedTab.includes(":popup:")) return null;
    return popupMatch ? `${trimmedTab}:popup:${popupMatch[1]}` : trimmedTab;
  } catch {
    return null;
  }
}

/**
 * Extracts the underlying browser tab id from any recognized browser cursor `targetId`
 * (4-tuple JSON array runtime tab id, bare UUID, or `tab:`/`browser:`/`page:`/`webview:` prefix).
 */
export function extractBrowserTabIdFromCursorTargetId(targetId: string | null | undefined): string | null {
  if (typeof targetId !== "string") return null;
  const runtimeTabId = extractRuntimeTabId(targetId);
  if (runtimeTabId !== null) return runtimeTabId;
  const trimmed = targetId.trim();
  const normalized = trimmed.toLowerCase();
  if (normalized.length === 0) return null;
  if (/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}(?::popup:[0-9]+)?$/.test(normalized)) {
    return trimmed;
  }
  if (/^(?:tab|browser|page|webview)[:_-]/i.test(trimmed)) {
    const stripped = trimmed.replace(/^(?:tab|browser|page|webview)[:_-]/i, "").trim();
    return stripped.length > 0 ? stripped : null;
  }
  return null;
}

/**
 * Returns true when an agent_cursor targetId identifies a browser tab / page surface
 * rather than a desktop Computer Use app target.
 */
export function isBrowserTabCursorTargetId(targetId: string | null | undefined): boolean {
  if (typeof targetId !== "string") return false;
  if (extractRuntimeTabId(targetId) !== null) return true;
  const normalized = targetId.trim().toLowerCase();
  if (normalized.length === 0) return false;
  return (
    /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}(?::popup:[0-9]+)?$/.test(normalized) ||
    normalized === "tab" ||
    normalized.startsWith("tab:") ||
    normalized.startsWith("tab_") ||
    normalized.startsWith("tab-") ||
    normalized.startsWith("browser:") ||
    normalized.startsWith("browser_") ||
    normalized.startsWith("browser-") ||
    normalized.startsWith("page:") ||
    normalized.startsWith("webview:")
  );
}

/**
 * Extracts the underlying device id from a phone/device cursor targetId
 * (`phone:<id>`, `phone_<id>`, `phone-<id>`, or `device:<id>`).
 */
export function extractPhoneDeviceIdFromCursorTargetId(targetId: string | null | undefined): string | null {
  if (typeof targetId !== "string") return null;
  const trimmed = targetId.trim();
  if (/^(?:phone|device)[:_-]/i.test(trimmed)) {
    const stripped = trimmed.replace(/^(?:phone|device)[:_-]/i, "").trim();
    return stripped.length > 0 ? stripped : null;
  }
  return null;
}

/**
 * Returns true when an agent_cursor targetId identifies a phone/device surface
 * rather than a desktop Computer Use app target or browser tab.
 */
export function isPhoneCursorTargetId(targetId: string | null | undefined): boolean {
  if (typeof targetId !== "string") return false;
  const normalized = targetId.trim().toLowerCase();
  if (normalized.length === 0) return false;
  return (
    normalized === "phone" ||
    normalized === "device" ||
    normalized.startsWith("phone:") ||
    normalized.startsWith("phone_") ||
    normalized.startsWith("phone-") ||
    normalized.startsWith("device:") ||
    normalized.startsWith("device_") ||
    normalized.startsWith("device-")
  );
}

/**
 * Returns true only for an active desktop Computer Use cursor snapshot.
 * Browser tab cursors, phone cursors, and hidden/resting phases never count as active desktop control.
 */
export function isDesktopComputerUseCursor(
  cursor:
    | {
        readonly identity?: { readonly targetId?: string | null | undefined } | null | undefined;
        readonly phase?: AgentCursorPhase | string | null | undefined;
      }
    | null
    | undefined,
): boolean {
  if (!cursor) return false;
  const targetId = cursor.identity?.targetId;
  if (typeof targetId !== "string" || targetId.trim().length === 0) return false;
  if (isBrowserTabCursorTargetId(targetId) || isPhoneCursorTargetId(targetId)) return false;
  if (cursor.phase === "hidden" || cursor.phase === "resting") return false;
  return true;
}

/**
 * Priority score for choosing the primary active desktop CUA cursor among multiple active desktop
 * targets on one thread:
 * needsYou > active controlling (moving/acting/thinking) > screen_locked/private_paused > yielded > other.
 */
function desktopCursorPriority(cursor: AgentCursorSnapshot): number {
  if (cursor.needsYou === true) return 4;
  switch (cursor.phase) {
    case "moving":
    case "acting":
    case "thinking":
      return 3;
    case "screen_locked":
    case "private_paused":
      return 2;
    case "yielded":
      return 1;
    default:
      return 0;
  }
}

/**
 * Selects the highest-priority active desktop CUA cursor from an ordered sequence (oldest -> newest).
 * Ties break in favor of the most recently updated cursor.
 */
export function selectPrimaryDesktopAgentCursor(
  cursors: Iterable<AgentCursorSnapshot>,
): AgentCursorSnapshot | null {
  let best: AgentCursorSnapshot | null = null;
  let bestPriority = -1;
  for (const cursor of cursors) {
    if (!isDesktopComputerUseCursor(cursor)) continue;
    const priority = desktopCursorPriority(cursor);
    if (best === null || priority >= bestPriority) {
      best = cursor;
      bestPriority = priority;
    }
  }
  return best;
}
