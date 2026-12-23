// Parity-Pair: crates/goat2-client-core/src/internal_delivery/wakes.rs
// Child subagent helpers shared by the Web timeline (apps/web/src/timeline/childSubagentRows.ts) and
// the phone's thread projection (packages/goat2-client/runtime/goat2/threadProjectionSubagents.ts): the host's
// child-completion wake header, the subagent title rule, v1 status/outcome mapping, the provider slug rule and the
// delegated-task notification text. Each client builds its own rows (web: encoded items; phone: Effect Schema decode).

const CHILD_WAKE_HEADER_RE = /^\[child thread ([^\s\]]+) "(.*)" finished: ([^\]]+)\](?:\r?\n|$)/;
const PROVIDER_SLUG_RE = /^[a-zA-Z][a-zA-Z0-9_-]{0,63}$/;

export interface ParsedChildWakeHeader {
  readonly childThreadId: string;
  readonly title: string;
  readonly status: string;
}

/** v1 'subagent' turn item status for a GOAT 2 'child.reported' status. */
export type ChildSubagentStatus = "completed" | "failed" | "interrupted";
/** v1 'notification' outcome for a GOAT 2 'child.reported' status. */
export type ChildNotificationOutcome = "completed" | "failed" | "cancelled";

/**
 * Parses the host's child-completion wake header ('[child thread <id> "<title>" finished: <status>]') so
 * checkpoint-replayed child wakes recover their status and title while 'origin.report' / remote dispatch inputs
 * (also tagged 'from.kind === "child"') stay untouched. With 'expectedChildThreadId', a header for another child is
 * no match.
 */
export function parseChildCompletionWakeHeader(
  text: string,
  expectedChildThreadId?: string,
): ParsedChildWakeHeader | null {
  const match = CHILD_WAKE_HEADER_RE.exec(text);
  if (!match) return null;
  const childThreadId = match[1]?.trim() ?? "";
  const title = match[2]?.trim() ?? "";
  const status = match[3]?.trim() ?? "";
  if (!childThreadId || !status) return null;
  if (expectedChildThreadId && expectedChildThreadId !== childThreadId) return null;
  return { childThreadId, title, status };
}

/** The first non-empty line, inner whitespace collapsed, cut to 'maxLen' characters with '…' when cut. */
export function firstLine(text: string, maxLen = 80): string {
  if (maxLen <= 0) return "";
  for (const rawLine of text.split(/\r?\n/)) {
    const normalized = rawLine.trim().replace(/\s+/g, " ");
    if (normalized.length === 0) continue;
    if (normalized.length <= maxLen) return normalized;
    if (maxLen === 1) return "…";
    return normalized.slice(0, maxLen - 1).trimEnd() + "…";
  }
  return "";
}

/**
 * A provider instance or driver slug v1's 'slugSchema' accepts (a letter, then letters, digits, '_' or '-', at most 64
 * characters), trimmed; else the trimmed fallback if that is one; else 'unknown'.
 */
export function validProviderSlug(value: string | null | undefined, fallback: string | null | undefined = "unknown"): string {
  const trimmed = typeof value === "string" ? value.trim() : "";
  if (PROVIDER_SLUG_RE.test(trimmed)) return trimmed;
  const trimmedFallback = typeof fallback === "string" ? fallback.trim() : "";
  if (PROVIDER_SLUG_RE.test(trimmedFallback)) return trimmedFallback;
  return "unknown";
}

/** Maps a GOAT 2 'child.reported' status to v1's 'subagent' turn item status. */
export function mapChildSubagentStatus(status: string): ChildSubagentStatus {
  if (status === "completed") return "completed";
  if (status === "failed") return "failed";
  return "interrupted";
}

/** Maps a GOAT 2 'child.reported' status (absent: the wake carried none) to v1's 'notification' outcome. */
export function mapChildNotificationOutcome(status: string | undefined): ChildNotificationOutcome {
  if (status === undefined || status === "completed") return "completed";
  if (status === "failed") return "failed";
  return "cancelled";
}

/** A child subagent row's title: the child card's title, else the first line of its task, else 'Subagent'. */
export function childSubagentTitle(cardTitle: string | null | undefined, task: string): string {
  const title = typeof cardTitle === "string" ? cardTitle.trim() : "";
  if (title) return title;
  return firstLine(task, 80) || "Subagent";
}

/** The quiet notification text for one delegated task that ended. */
export function delegatedTaskSummary(title: string, outcome: ChildNotificationOutcome): string {
  if (outcome === "failed") return 'Delegated task "' + title + '" failed';
  if (outcome === "cancelled") return 'Delegated task "' + title + '" stopped';
  return 'Delegated task "' + title + '" finished';
}
