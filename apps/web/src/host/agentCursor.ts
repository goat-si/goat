import type { AgentCursorPhase, AgentCursorSnapshot } from "@goat2/contracts-rs";

/**
 * Returns true when an agent_cursor targetId identifies a browser tab / page surface
 * rather than a desktop Computer Use app target.
 */
export function isBrowserTabCursorTargetId(targetId: string | null | undefined): boolean {
  if (typeof targetId !== "string") return false;
  const normalized = targetId.trim().toLowerCase();
  if (normalized.length === 0) return false;
  return (
    /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(normalized) ||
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
 * Returns true only for an active desktop Computer Use cursor snapshot.
 * Browser tab cursors and hidden/resting phases never count as active desktop control.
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
  if (isBrowserTabCursorTargetId(targetId)) return false;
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
