export type WorkLogToolLifecycleStatus = "inProgress" | "completed" | "failed" | "declined" | "stopped" | "idle";

export type ToolGroupAction =
  | "link-pr"
  | "unlink-pr"
  | "list-prs"
  | "watch-pr"
  | "unwatch-pr"
  | "read"
  | "list"
  | "edit"
  | "command"
  | "thread-create"
  | "browser"
  | "device"
  | "code-search"
  | "search"
  | "other"
  | "update";

export type ToolGroupSummaryKind =
  | "pull-request"
  | ToolGroupAction
  | "dynamic-tool"
  | "reasoning"
  | "agent-tool"
  | "tone-tool"
  | "mixed";

export function normalizeCompactToolLabel(value: string): string {
  return value.replace(/\s+(?:complete|completed)\s*$/i, "").trim();
}

export function liveActivityToolStatus(status: string | undefined, presentTense: boolean) {
  if (status === "failed" || status === "declined" || status === "stopped" || status === "idle") {
    return status;
  }
  if (presentTense || status === "inProgress") return "inProgress";
  return "completed";
}

const COMMAND_VERBS: Partial<Record<ReturnType<typeof liveActivityToolStatus>, string>> = {
  inProgress: "Running",
  failed: "Failed",
  declined: "Declined",
  stopped: "Stopped",
};

/** The verb a command row leads with, like Codex's "Ran …" and "Running …". */
export function commandVerb(status: ReturnType<typeof liveActivityToolStatus>): string {
  return COMMAND_VERBS[status] ?? "Ran";
}

function genericCommandStatusLabel(status: ReturnType<typeof liveActivityToolStatus>): string {
  return `${commandVerb(status)} command`;
}

const GENERIC_COMMAND_TITLES = new Set(["Ran command", "Run command", "Command"]);

/** The work-log entry fields commandlessCommandLabel reads. */
export interface CommandlessCommandEntry {
  readonly itemType?: string | undefined;
  readonly command?: string | undefined;
  readonly toolTitle?: string | undefined;
  readonly label: string;
  readonly structuredPayload?: { readonly title?: string | null | undefined } | undefined;
}

export function commandlessCommandLabel(
  entry: CommandlessCommandEntry,
  status: ReturnType<typeof liveActivityToolStatus>,
): string | null {
  if (entry.itemType !== "command_execution" || entry.command?.trim()) return null;
  // The provider's own title, before a client substitutes its translated fallback.
  const title = (
    entry.structuredPayload ? entry.structuredPayload.title : entry.toolTitle || entry.label
  )?.trim();
  return !title || GENERIC_COMMAND_TITLES.has(normalizeCompactToolLabel(title))
    ? genericCommandStatusLabel(status)
    : null;
}

export function liveThoughtLine(markdown: string): string {
  const heading = /^\s*\*\*([^*\r\n]+)\*\*[ \t]*\r?(?:\n|$)/.exec(markdown)?.[1];
  const text = (heading ?? markdown)
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^[ \t]*(?:#{1,6}|[-*+]|\d+\.)[ \t]+/gm, "")
    .replace(/`+|\*\*|~~/g, "")
    .replace(/(^|[^\w*])[*_]([^*_\n]+)[*_](?![\w*])/g, "$1$2")
    .replace(/\s+/g, " ")
    .trim();
  if (heading !== undefined) return text;
  const end = /[.?!]["'”’)]?(?=\s)/.exec(text);
  return end ? text.slice(0, end.index + end[0].length) : text;
}
