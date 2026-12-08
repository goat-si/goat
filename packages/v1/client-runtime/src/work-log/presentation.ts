import {
  isOrchestrationV2WorkActive,
  isToolLifecycleItemType,
  type AssetResource,
  type RuntimeItemStatus,
  type ToolActivitySource,
  type ToolActivitySurface,
  type ToolActivityIcon,
  type OrchestrationV2CommandAction,
  type OrchestrationV2TurnItem,
  type ThreadId,
} from "@goat/contracts";
import type { ToolCallVisibility } from "@goat/contracts/settings";
import {
  resolveGoatMcpToolDefinition,
  resolveGoatMcpItemCall,
  type GoatMcpToolDefinition,
  type GoatMcpToolSummaryAction,
} from "@goat/shared/goatMcpToolPresentation";
import { classifyMarkdownImageSource } from "@goat/client-runtime/markdown-images";
import { resolveMediaSource } from "@goat/client-runtime/media-source";
import { sourceControlClients } from "@goat/client-runtime/source-control-clients";
import { isWorkspaceImagePreviewPath } from "@goat/shared/mediaPreview";
import { formatTokens } from "@goat/shared/usageFormat";
import {
  classifyToolActivity,
  collectToolFilePaths,
  formatReadToolLabel,
  formatSearchToolLabel,
} from "@goat/shared/toolActivity";
import { toolOutputIndicatesFailure } from "@goat/shared/toolOutput";

import {
  summarizeGoatToolCalls,
  goatToolResultIndicatesFailure,
  type GoatToolSummaryCall,
} from "@goat/client-runtime/goatToolSummary";

import { computerUseDisplayInput } from "./computerUse.ts";

export type WorkLogToolLifecycleStatus = RuntimeItemStatus | "stopped" | "idle";

export function toolItemForDisplay(item: OrchestrationV2TurnItem): OrchestrationV2TurnItem {
  switch (item.type) {
    case "command_execution": {
      const { output: _output, ...displayItem } = item;
      return displayItem;
    }
    case "dynamic_tool": {
      const { output: _output, ...displayItem } = item;
      return { ...displayItem, input: computerUseDisplayInput(item.toolName, item.input) };
    }
    case "file_change": {
      const { diffStr, oldStr: _oldStr, newStr: _newStr, ...displayItem } = item;
      // A failed edit's diffStr holds the provider's error, not a diff.
      return item.status === "failed" && diffStr?.trim()
        ? { ...displayItem, diffStr }
        : displayItem;
    }
    default:
      return item;
  }
}

type CompactionLabelItem = Pick<
  Extract<OrchestrationV2TurnItem, { type: "compaction" }>,
  "status" | "beforeTokenCount" | "afterTokenCount"
>;

export function contextCompactionTokenCounts(
  item: CompactionLabelItem,
): { readonly before: string; readonly after: string } | null {
  if (
    item.status === "running" ||
    item.beforeTokenCount === undefined ||
    item.afterTokenCount === undefined
  ) {
    return null;
  }
  return { before: formatTokens(item.beforeTokenCount), after: formatTokens(item.afterTokenCount) };
}

export function contextCompactionLabel(item: CompactionLabelItem): string {
  if (item.status === "failed") return "Context compaction failed";
  if (item.status === "cancelled" || item.status === "interrupted")
    return "Context compaction stopped";
  if (isOrchestrationV2WorkActive(item.status)) return "Compacting context";
  const tokens = contextCompactionTokenCounts(item);
  return tokens
    ? `Context compacted ${tokens.before} → ${tokens.after} tokens`
    : "Context compacted";
}

export interface WorkLogPresentationEntry {
  readonly questionAnswer?: import("@goat/contracts").UserInputAttachmentAnswerPayload;
  readonly id: string;
  readonly createdAt: string;
  readonly label: string;
  readonly tone: "thinking" | "tool" | "info" | "error";
  readonly command?: string;
  readonly rawCommand?: string;
  readonly detail?: string;
  readonly viewedImagePath?: string;
  readonly changedFiles?: ReadonlyArray<string>;
  readonly toolTitle?: string;
  readonly toolData?: unknown;
  readonly requestKind?: string;
  readonly itemType?: OrchestrationV2TurnItem["type"];
  readonly toolLifecycleStatus?: WorkLogToolLifecycleStatus;
  readonly structuredPayload?: OrchestrationV2TurnItem;
  readonly toolSource?: ToolActivitySource;
  readonly toolSurface?: ToolActivitySurface;
  readonly toolIcon?: ToolActivityIcon;
}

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

/** The read, list, and search steps of a command row that only inspects files. */
export function workEntryCommandActions(
  entry: Pick<WorkLogPresentationEntry, "structuredPayload">,
): ReadonlyArray<OrchestrationV2CommandAction> | null {
  const item = entry.structuredPayload;
  return item?.type === "command_execution" && item.commandActions?.length
    ? item.commandActions
    : null;
}

const COMMAND_ACTION_GROUP = {
  read: "read",
  list: "list",
  search: "code-search",
} as const satisfies Record<OrchestrationV2CommandAction["type"], ToolGroupAction>;

function commandActionsGroupActions(
  actions: ReadonlyArray<OrchestrationV2CommandAction>,
): ReadonlyArray<ToolGroupAction> {
  return [...new Set(actions.map((action) => COMMAND_ACTION_GROUP[action.type]))];
}

/** A row's single kind; a command mixing kinds is filed under search. */
function commandActionsGroupAction(
  actions: ReadonlyArray<OrchestrationV2CommandAction>,
): ToolGroupAction {
  const kinds = commandActionsGroupActions(actions);
  return kinds.length === 1 ? kinds[0]! : "code-search";
}

function commandActionPhrase(
  run: ReadonlyArray<OrchestrationV2CommandAction>,
  formatPath: (path: string) => string,
  active: boolean,
): string {
  const first = run[0]!;
  // Providers report list and search paths as short display names; only read paths are full.
  const targets = [
    ...new Set(
      run.flatMap((action) => {
        const path = action.path?.trim();
        if (!path || path === "." || path === "./") return [];
        return [action.type === "read" ? formatPath(path) : path];
      }),
    ),
  ];
  const more = (count: number) => (count > 0 ? ` +${count} more` : "");
  switch (first.type) {
    case "read": {
      const label = formatReadToolLabel(targets[0] ?? "", Math.max(0, targets.length - 1));
      return active ? label.replace(/^Read\b/u, "Reading") : label;
    }
    case "list":
      return `${active ? "Listing" : "Listed"} ${targets[0] ?? "files"}${more(targets.length - 1)}`;
    case "search": {
      const label =
        formatSearchToolLabel({ input: { query: first.query, path: first.path } }) ??
        "Searched files";
      return `${active ? label.replace(/^Searched\b/u, "Searching") : label}${more(run.length - 1)}`;
    }
  }
}

/**
 * One-line label for a command that only inspects files, such as
 * "Read a.ts +1 more" or "Searched foo in src, read a.ts". Consecutive steps
 * of one kind share a phrase.
 */
export function formatCommandActionsLabel(
  actions: ReadonlyArray<OrchestrationV2CommandAction>,
  options: { readonly active?: boolean; readonly formatPath?: (path: string) => string } = {},
): string {
  const formatPath = options.formatPath ?? ((path: string) => path);
  const phrases: string[] = [];
  for (let start = 0; start < actions.length;) {
    let end = start + 1;
    while (end < actions.length && actions[end]!.type === actions[start]!.type) end += 1;
    phrases.push(
      commandActionPhrase(actions.slice(start, end), formatPath, options.active === true),
    );
    start = end;
  }
  return [...new Set(phrases)]
    .map((phrase, index) =>
      index === 0 ? phrase : phrase.charAt(0).toLowerCase() + phrase.slice(1),
    )
    .join(", ");
}

/** The tool an entry ran and its arguments; a goat_call reads as the tool its path names. */
function workEntryCall(
  entry: Pick<WorkLogPresentationEntry, "label" | "toolTitle" | "toolData" | "structuredPayload">,
): { readonly toolName: string | null | undefined; readonly input: unknown } {
  const item = entry.structuredPayload;
  const data = asRecord(entry.toolData);
  const input =
    item?.type === "dynamic_tool" ? item.input : (data?.arguments ?? data?.input ?? data?.rawInput);
  const toolName =
    item?.type === "dynamic_tool" && item.toolName
      ? item.toolName
      : typeof data?.server === "string" && typeof data.tool === "string"
        ? `${data.server}.${data.tool}`
        : typeof data?.toolName === "string"
          ? data.toolName
          : resolveGoatMcpToolDefinition(entry.toolTitle)
            ? entry.toolTitle
            : entry.label;
  return resolveGoatMcpItemCall({ toolName, input });
}

function workEntryToolName(
  entry: Pick<WorkLogPresentationEntry, "label" | "toolTitle" | "toolData" | "structuredPayload">,
): string | null | undefined {
  return workEntryCall(entry).toolName;
}

function workEntryToolOutput(
  entry: Pick<WorkLogPresentationEntry, "toolData" | "structuredPayload">,
): unknown {
  const item = entry.structuredPayload;
  const data = asRecord(entry.toolData);
  return item?.type === "dynamic_tool"
    ? item.output
    : (data?.output ?? data?.result ?? data?.rawOutput ?? data?.content);
}

function resolveGoatMcpToolPresentation(
  definition: GoatMcpToolDefinition | null,
  status: string | undefined,
  data?: unknown,
) {
  if (!definition) return null;
  const [action, running, completed, detail] = definition.labels;
  const verb =
    status === "inProgress"
      ? running
      : status === "completed"
        ? completed
        : status === "failed"
          ? `Failed to ${action.toLowerCase()}`
          : status === "declined"
            ? `Declined to ${action.toLowerCase()}`
            : status === "stopped"
              ? `Stopped ${running.toLowerCase()}`
              : running;

  const actionKind =
    definition.summaryAction === "link-pr" ||
    definition.summaryAction === "unlink-pr" ||
    definition.summaryAction === "list-prs" ||
    definition.summaryAction === "watch-pr" ||
    definition.summaryAction === "unwatch-pr"
      ? definition.summaryAction
      : undefined;
  const payload = asRecord(data);
  const input =
    asRecord(payload?.arguments) ?? asRecord(payload?.input) ?? asRecord(payload?.rawInput);
  const urlTarget =
    typeof input?.url === "string" ? sourceControlClients.parseChangeRequestUrl(input.url) : null;
  const number = urlTarget?.link.number ?? input?.number;
  const { shortLabel } = (urlTarget?.definition ?? sourceControlClients.get(undefined))
    .changeRequest;
  const target =
    actionKind !== undefined &&
    actionKind !== "list-prs" &&
    typeof number === "number" &&
    Number.isSafeInteger(number) &&
    number > 0
      ? `${shortLabel} #${number}`
      : detail;
  return {
    displayName: `${verb} ${target}`,
    icon: definition.icon,
    ...(actionKind === undefined ? {} : { action: actionKind }),
  };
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

export function commandlessCommandLabel(
  entry: Pick<
    WorkLogPresentationEntry,
    "itemType" | "command" | "toolTitle" | "label" | "structuredPayload"
  >,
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

export function resolveWorkEntryToolPresentation(
  entry: Pick<
    WorkLogPresentationEntry,
    "label" | "toolTitle" | "toolData" | "toolLifecycleStatus" | "structuredPayload"
  >,
  fallbackStatus?: "inProgress" | "completed",
) {
  const call = workEntryCall(entry);
  const definition = resolveGoatMcpToolDefinition(call.toolName);
  const status = entry.toolLifecycleStatus ?? fallbackStatus;
  return resolveGoatMcpToolPresentation(
    definition,
    definition && goatToolResultIndicatesFailure(workEntryToolOutput(entry)) ? "failed" : status,
    { input: call.input },
  );
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function workLogEntryIsToolLike(entry: WorkLogPresentationEntry): boolean {
  if (entry.tone === "tool" || entry.tone === "thinking" || entry.tone === "error") return true;
  if (entry.command !== undefined && entry.command.trim().length > 0) return true;
  if (entry.requestKind !== undefined) return true;
  return entry.itemType !== undefined && isToolLifecycleItemType(entry.itemType);
}

function workEntryIndicatesToolFailureFromOutput(
  entry: WorkLogPresentationEntry,
  includeCommand: boolean,
): boolean {
  if (
    entry.tone === "error" ||
    entry.toolLifecycleStatus === "failed" ||
    entry.toolLifecycleStatus === "declined"
  ) {
    return true;
  }
  // Reasoning detail is the model's own prose (often tens of KB), not tool
  // output: scanning it is slow on long threads and misreads phrases like
  // "that exit code 2 is expected" as a failed tool.
  if (!workLogEntryIsToolLike(entry) || entry.itemType === "reasoning") return false;
  if (
    resolveGoatMcpToolDefinition(workEntryToolName(entry)) &&
    goatToolResultIndicatesFailure(workEntryToolOutput(entry))
  ) {
    return true;
  }
  const item = entry.structuredPayload;
  if (item?.type === "command_execution") {
    // The exit code outranks text in the output or the command itself.
    if (item.exitCode !== undefined) return item.exitCode !== 0;
    if (item.outputIndicatesFailure) return true;
    if (item.output && toolOutputIndicatesFailure(item.output.slice(0, 32_768))) {
      return true;
    }
  }
  const output = includeCommand
    ? [entry.detail, entry.command].filter(Boolean).join("\n")
    : (entry.detail ?? "");
  return output.length > 0 && toolOutputIndicatesFailure(output);
}

const entryChecks = new WeakMap<
  WorkLogPresentationEntry,
  { failure?: boolean; displayFailure?: boolean; action?: ToolGroupAction }
>();

function checksFor(entry: WorkLogPresentationEntry) {
  let checks = entryChecks.get(entry);
  if (!checks) {
    checks = {};
    entryChecks.set(entry, checks);
  }
  return checks;
}

export function workEntryIndicatesToolFailure(entry: WorkLogPresentationEntry): boolean {
  return (checksFor(entry).failure ??= workEntryIndicatesToolFailureFromOutput(entry, true));
}

export function workEntryDisplayIndicatesToolFailure(entry: WorkLogPresentationEntry): boolean {
  return (checksFor(entry).displayFailure ??= workEntryIndicatesToolFailureFromOutput(
    entry,
    false,
  ));
}

export function workEntryIndicatesToolSuccess(entry: WorkLogPresentationEntry): boolean {
  return (
    workLogEntryIsToolLike(entry) &&
    !workEntryIndicatesToolFailure(entry) &&
    entry.tone !== "thinking" &&
    entry.toolLifecycleStatus !== "idle" &&
    entry.toolLifecycleStatus !== "inProgress" &&
    entry.toolLifecycleStatus !== "stopped"
  );
}

const HIDEABLE_TOOL_CALL_ITEM_TYPES: ReadonlySet<WorkLogPresentationEntry["itemType"]> = new Set([
  "command_execution",
  "file_change",
  "file_search",
  "web_search",
  "dynamic_tool",
]);

export function workEntryHiddenByToolCallVisibility(
  entry: WorkLogPresentationEntry,
  visibility: ToolCallVisibility,
): boolean {
  if (visibility === "showAll" || !HIDEABLE_TOOL_CALL_ITEM_TYPES.has(entry.itemType)) return false;
  if (visibility !== "hideSuccessful") return true;
  return entry.toolLifecycleStatus === "completed" && !workEntryDisplayIndicatesToolFailure(entry);
}

function workLogEntryIsLocalCodeSearch(entry: WorkLogPresentationEntry): boolean {
  return (
    entry.itemType === "file_search" ||
    (entry.itemType === "web_search" &&
      /\bgrep\b/i.test(normalizeCompactToolLabel(entry.toolTitle ?? entry.label)))
  );
}

export function toolGroupAction(entry: WorkLogPresentationEntry): ToolGroupAction {
  return (checksFor(entry).action ??= computeToolGroupAction(entry));
}

function computeToolGroupAction(entry: WorkLogPresentationEntry): ToolGroupAction {
  if (entry.itemType === "thread_created") return "thread-create";
  const commandActions = workEntryCommandActions(entry);
  if (commandActions) return commandActionsGroupAction(commandActions);
  const presentation = resolveWorkEntryToolPresentation(entry);
  if (presentation?.action !== undefined) return presentation.action;
  if (presentation?.icon === "browser") return "browser";
  if (presentation?.icon === "device") return "device";
  if (entry.requestKind === "file-read" || entry.viewedImagePath !== undefined) return "read";
  if (entry.itemType === "approval_request" || entry.itemType === "user_input_request") {
    return workLogEntryIsToolLike(entry) ? "other" : "update";
  }
  const data = asRecord(entry.toolData) ?? {};
  const toolName =
    entry.structuredPayload?.type === "dynamic_tool"
      ? entry.structuredPayload.toolName
      : typeof data.toolName === "string"
        ? data.toolName
        : entry.toolTitle;
  const classified = classifyToolActivity({
    itemType:
      entry.itemType === "command_execution" ||
      entry.itemType === "file_change" ||
      entry.itemType === "web_search"
        ? entry.itemType
        : entry.itemType === "dynamic_tool"
          ? "dynamic_tool_call"
          : undefined,
    title: entry.toolTitle ?? entry.label,
    data: {
      ...data,
      ...(toolName ? { toolName } : {}),
    },
  });
  if (classified === "read") return "read";
  if (classified === "file_change" || entry.itemType === "file_change") return "edit";
  if (classified === "command" || entry.itemType === "command_execution" || entry.command) {
    return "command";
  }
  if (classified === "search") {
    return entry.itemType === "web_search" && !workLogEntryIsLocalCodeSearch(entry)
      ? "search"
      : "code-search";
  }
  if (workLogEntryIsLocalCodeSearch(entry)) return "code-search";
  if (entry.itemType === "web_search") return "search";
  if ((entry.changedFiles?.length ?? 0) > 0) return "edit";
  return workLogEntryIsToolLike(entry) ? "other" : "update";
}

/** Every kind a row counts toward in a summary: `ls && cat a.ts` is a listing and a read. */
function toolGroupActions(entry: WorkLogPresentationEntry): ReadonlyArray<ToolGroupAction> {
  const commandActions = workEntryCommandActions(entry);
  return commandActions ? commandActionsGroupActions(commandActions) : [toolGroupAction(entry)];
}

export function workEntryViewedImagePath(entry: WorkLogPresentationEntry): string | null {
  // The file may not exist until the call runs, and an open row never retries a failed asset URL.
  return entry.toolLifecycleStatus === "failed" || entry.toolLifecycleStatus === "inProgress"
    ? null
    : viewedImagePathOf(entry);
}

function viewedImagePathOf(entry: WorkLogPresentationEntry): string | null {
  const viewedImagePath = entry.viewedImagePath?.trim();
  if (
    viewedImagePath !== undefined &&
    !/[\r\n]/.test(viewedImagePath) &&
    isWorkspaceImagePreviewPath(viewedImagePath)
  ) {
    return viewedImagePath;
  }
  const detail = entry.detail?.trim();
  return toolGroupAction(entry) === "read" &&
    detail !== undefined &&
    !/[\r\n]/.test(detail) &&
    isWorkspaceImagePreviewPath(detail)
    ? detail
    : null;
}

/** Distinct images the agent opened across a tool group, in viewing order. */
export function workEntriesViewedImagePaths(
  entries: ReadonlyArray<WorkLogPresentationEntry>,
): string[] {
  return workEntriesViewedImages(entries).flatMap(({ path, pending }) => (pending ? [] : path));
}

export interface ViewedImage {
  readonly path: string;
  /** Only running Reads opened it, so its file may not exist yet; show a placeholder, not a request. */
  readonly pending: boolean;
}

/** {@link workEntriesViewedImagePaths}, plus the images a running Read is opening. */
export function workEntriesViewedImages(
  entries: ReadonlyArray<WorkLogPresentationEntry>,
): ViewedImage[] {
  const pendingByPath = new Map<string, boolean>();
  for (const entry of entries) {
    if (entry.toolLifecycleStatus === "failed") continue;
    const path = viewedImagePathOf(entry);
    if (path === null) continue;
    const pending = entry.toolLifecycleStatus === "inProgress";
    pendingByPath.set(path, (pendingByPath.get(path) ?? true) && pending);
  }
  return [...pendingByPath].map(([path, pending]) => ({ path, pending }));
}

export interface ViewedImageAsset {
  readonly resource: Extract<AssetResource, { readonly _tag: "media-file" }>;
  readonly alt: string;
  readonly srcFragment: string;
}

/**
 * A tool reports the literal path it read, not a markdown destination. Escape what markdown
 * resolution would decode or split off, so a name like Grok's `sessions/%2FUsers...` survives.
 */
export function viewedImageMarkdownSource(path: string): string {
  return /^file:/i.test(path) ? path : path.replace(/[%#?]/g, encodeURIComponent);
}

export function resolveViewedImageAsset(
  path: string,
  input: {
    readonly threadId: ThreadId;
    readonly workspaceRoot?: string | null | undefined;
  },
): ViewedImageAsset | null {
  const source = viewedImageMarkdownSource(path);
  const imageSource = classifyMarkdownImageSource(source, input.workspaceRoot ?? ".");
  if (imageSource._tag !== "WorkspaceFile") return null;
  const resolvedFilePath =
    input.workspaceRoot == null && imageSource.path.startsWith("./")
      ? imageSource.path.slice(2)
      : imageSource.path;

  const media = resolveMediaSource(source, {
    threadId: input.threadId,
    workspaceRoot: input.workspaceRoot,
    resolvedFilePath,
  });
  if (media === null || media.access !== "environment") return null;
  return { resource: media.resource, alt: media.name, srcFragment: media.srcFragment };
}

function toolGroupEntryFiles(
  action: "edit" | "read",
  entry: WorkLogPresentationEntry,
): ReadonlyArray<string> {
  if (action === "edit") return entry.changedFiles ?? [];
  const item = entry.structuredPayload;
  return collectToolFilePaths(
    item?.type === "dynamic_tool" ? { input: item.input } : entry.toolData,
  );
}

function toolGroupActionCount(
  action: ToolGroupAction,
  entries: ReadonlyArray<WorkLogPresentationEntry>,
): number {
  if (action === "list" || action === "code-search") {
    // A command counts each listing or search it ran.
    const type = action === "list" ? "list" : "search";
    return entries.reduce((count, entry) => {
      const actions = workEntryCommandActions(entry);
      if (actions === null) return count + 1;
      return count + actions.filter((commandAction) => commandAction.type === type).length;
    }, 0);
  }
  if (action !== "edit" && action !== "read") return entries.length;
  const files = new Set<string>();
  let entriesWithoutFiles = 0;
  for (const entry of entries) {
    if (action === "read") {
      // One command can read several files, and agents often reread a file.
      const actions = workEntryCommandActions(entry);
      if (actions !== null) {
        for (const commandAction of actions) {
          if (commandAction.type === "read") files.add(commandAction.path ?? "");
        }
        continue;
      }
    }
    const entryFiles = toolGroupEntryFiles(action, entry);
    if (entryFiles.length === 0) {
      entriesWithoutFiles += 1;
    } else {
      for (const file of entryFiles) files.add(file);
    }
  }
  return files.size + entriesWithoutFiles;
}

function toolGroupActionLabel(action: ToolGroupAction, count: number): string {
  switch (action) {
    case "link-pr":
      return `Linked ${count} ${count === 1 ? "pull request" : "pull requests"}`;
    case "unlink-pr":
      return `Unlinked ${count} ${count === 1 ? "pull request" : "pull requests"}`;
    case "watch-pr":
      return `Watching ${count} ${count === 1 ? "pull request" : "pull requests"}`;
    case "unwatch-pr":
      return `Stopped watching ${count} ${count === 1 ? "pull request" : "pull requests"}`;
    case "list-prs":
      return count === 1
        ? "Checked linked pull requests"
        : `Checked linked pull requests ${count} times`;
    case "read":
      return `Read ${count} ${count === 1 ? "file" : "files"}`;
    case "list":
      return `Listed files ${count} ${count === 1 ? "time" : "times"}`;
    case "edit":
      return `Changed ${count} ${count === 1 ? "file" : "files"}`;
    case "command":
      return `Ran ${count} ${count === 1 ? "command" : "commands"}`;
    case "thread-create":
      return `Created ${count} ${count === 1 ? "thread" : "threads"}`;
    case "device":
      return `Used device controls ${count} ${count === 1 ? "time" : "times"}`;
    case "browser":
      return `Used browser ${count} ${count === 1 ? "time" : "times"}`;
    case "search":
      return `Searched the web ${count} ${count === 1 ? "time" : "times"}`;
    case "code-search":
      return `Searched code ${count} ${count === 1 ? "time" : "times"}`;
    case "other":
      return `Used ${count} ${count === 1 ? "tool" : "tools"}`;
    case "update":
      return `Received ${count} ${count === 1 ? "update" : "updates"}`;
  }
}

/** Reads, listings, and searches read as one exploration step, as in Codex. */
const EXPLORE_ACTIONS: ReadonlySet<ToolGroupAction> = new Set(["read", "list", "code-search"]);

function exploreSummaryLabel(
  groups: ReadonlyArray<{
    readonly action: ToolGroupAction;
    readonly entries: ReadonlyArray<WorkLogPresentationEntry>;
  }>,
): string {
  const order = ["read", "code-search", "list"];
  const sorted = [...groups].sort((a, b) => order.indexOf(a.action) - order.indexOf(b.action));
  const parts = sorted.map(({ action, entries }) => {
    const count = toolGroupActionCount(action, entries);
    if (action === "read") return `${count} ${count === 1 ? "file" : "files"}`;
    if (action === "list") return `${count} ${count === 1 ? "list" : "lists"}`;
    return `${count} ${count === 1 ? "search" : "searches"}`;
  });
  return `Explored ${parts.join(", ")}`;
}

function goatToolSummaryCall(entry: WorkLogPresentationEntry): GoatToolSummaryCall {
  return {
    input: workEntryCall(entry).input,
    output: workEntryToolOutput(entry),
    outcome:
      entry.toolLifecycleStatus === "failed" ||
      entry.toolLifecycleStatus === "declined" ||
      entry.tone === "error"
        ? "failed"
        : entry.toolLifecycleStatus === "completed"
          ? "completed"
          : "unfinished",
  };
}

function summaryActionPriority(action: ToolGroupAction | GoatMcpToolSummaryAction): number {
  switch (action) {
    case "command":
    case "edit":
    case "delegate":
    case "task-cancel":
    case "thread-create":
    case "thread-send":
    case "thread-interrupt":
    case "workflow-stop":
    case "background-wait":
    case "schedule-create":
    case "schedule-update":
    case "schedule-delete":
    case "schedule-run":
    case "thread-configure":
    case "thread-fork":
    case "thread-merge":
    case "thread-organize":
    case "thread-update":
    case "queue-edit":
    case "queue-cancel":
    case "queue-reorder":
    case "queue-steer":
    case "question-respond":
    case "worktree-handoff":
    case "project-create":
    case "project-update":
    case "project-delete":
    case "project-clone":
    case "environment-update":
    case "connection-add":
    case "connection-remove":
    case "attachment-prepare":
    case "attachment-discard":
    case "attachment-send":
      return 0;
    case "other":
    case "update":
      return 2;
    default:
      return 1;
  }
}

function localizedGoatSummary(
  action: GoatMcpToolSummaryAction,
  calls: ReadonlyArray<GoatToolSummaryCall>,
  localization?: {
    readonly goat: (action: "browser" | "device", count: number, completed: boolean) => string;
    readonly goatAction?: (action: string, count: number, englishLabel: string) => string;
  },
) {
  const result = summarizeGoatToolCalls(action, calls);
  if (!localization) return result;
  const completed = calls.filter((call) => call.outcome === "completed" && !goatToolResultIndicatesFailure(call.output));
  const count = completed.length || calls.length;
  if (action === "browser" || action === "device") return { ...result, label: localization.goat(action, count, completed.length > 0) };
  // GOAT 2 (UX audit R1b): every other GOAT tool reads its phrase from the catalogs; the English label decides done or tried.
  return localization.goatAction ? { ...result, label: localization.goatAction(action, count, result.label) } : result;
}

export function summarizeToolGroup(entries: ReadonlyArray<WorkLogPresentationEntry>, localization?: {
  readonly action: (action: ToolGroupAction, count: number) => string;
  readonly list: (labels: string[]) => string;
  /** Joins the summary's phrases into one sentence (defaults to `list`). */
  readonly sentence?: (labels: string[]) => string;
  readonly goat: (action: "browser" | "device", count: number, completed: boolean) => string;
  readonly goatAction?: (action: string, count: number, englishLabel: string) => string;
  readonly extra: (kind: "thought" | "remaining" | "sources" | "integration" | "explored", value: number | string, count?: number) => string;
}): {
  summary: string;
  hasFailure: boolean;
} {
  const toolEntries = entries.filter((entry) => entry.itemType !== "reasoning");
  if (entries.length > 0 && toolEntries.length === 0) {
    return {
      summary: localization ? localization.extra("thought", entries.length) : entries.length === 1 ? "Thought" : `Thought (×${entries.length})`,
      hasFailure: false,
    };
  }
  entries = toolEntries;
  const groups = new Map<
    ToolGroupAction | GoatMcpToolSummaryAction,
    {
      action: ToolGroupAction;
      goatAction: GoatMcpToolSummaryAction | null;
      entries: WorkLogPresentationEntry[];
    }
  >();
  const sources = new Map<string, ToolActivitySource>();
  for (const entry of entries) {
    const goatAction =
      resolveGoatMcpToolDefinition(workEntryToolName(entry))?.summaryAction ?? null;
    if (entry.toolSource && goatAction === null) {
      sources.set(entry.toolSource.key, entry.toolSource);
      continue;
    }
    for (const action of goatAction === null ? toolGroupActions(entry) : [toolGroupAction(entry)]) {
      const key = goatAction ?? action;
      const group = groups.get(key);
      if (group) group.entries.push(entry);
      else groups.set(key, { action, goatAction, entries: [entry] });
    }
  }
  // Two or more exploration kinds share one "Explored …" phrase so they never
  // crowd a real command or edit out of the three-category summary.
  const exploreGroups = [...groups.values()].filter(
    (group) => group.goatAction === null && EXPLORE_ACTIONS.has(group.action),
  );
  const mergeExplore = exploreGroups.length > 1;
  const summaries = [...groups].flatMap(([action, group], index) => {
    if (mergeExplore && exploreGroups.includes(group)) {
      if (group !== exploreGroups[0]) return [];
      // A command that both lists and reads sits in two exploration groups; count each input once.
      const exploreMembers = new Set(exploreGroups.flatMap((explore) => explore.entries));
      const exploreEntries = entries.filter((entry) => exploreMembers.has(entry));
      return [
        {
          index,
          entries: exploreEntries,
          priority: summaryActionPriority(action),
          label: localization ? localization.extra("explored", localization.list(exploreGroups.map(({ action, entries }) => localization.action(action, toolGroupActionCount(action, entries))))) : exploreSummaryLabel(exploreGroups),
          failedCount: exploreEntries.filter(workEntryDisplayIndicatesToolFailure).length,
        },
      ];
    }
    return [
      {
        index,
        entries: group.entries,
        priority: summaryActionPriority(action),
        ...(group.goatAction
          ? localizedGoatSummary(group.goatAction, group.entries.map(goatToolSummaryCall), localization)
          : {
              label: localization
                ? localization.action(group.action, toolGroupActionCount(group.action, group.entries))
                : toolGroupActionLabel(group.action, toolGroupActionCount(group.action, group.entries)),
              failedCount: group.entries.filter(workEntryDisplayIndicatesToolFailure).length,
            }),
      },
    ];
  });
  const selected = [...summaries]
    .sort((a, b) => a.priority - b.priority || a.index - b.index)
    .slice(0, 3)
    .sort((a, b) => a.index - b.index);
  const labels = selected.map(({ label }) => label);
  if (sources.size > 0) {
    const sourceValues = [...sources.values()];
    const sourceNames = [...new Set(sourceValues.map((source) => source.name))];
    const formattedNames =
      sourceNames.length < 2
        ? sourceNames[0]!
        : sourceNames.length === 2
          ? sourceNames.join(" and ")
          : `${sourceNames.slice(0, -1).join(", ")}, and ${sourceNames.at(-1)}`;
    const allIntegrations = sourceValues.every((source) => source.kind === "integration");
    labels.unshift(
      localization
        ? localization.extra(allIntegrations ? "integration" : "sources", localization.list(sourceNames), sourceNames.length)
        : `Used ${formattedNames}${allIntegrations ? ` ${sourceNames.length === 1 ? "integration" : "integrations"}` : ""}`,
    );
  }
  const sourcedCount = entries.filter(
    (entry) =>
      entry.toolSource !== undefined &&
      resolveGoatMcpToolDefinition(workEntryToolName(entry)) === null,
  ).length;
  const summarizedMembers = new Set(selected.flatMap((group) => group.entries));
  const summarizedCount = entries.filter((entry) => summarizedMembers.has(entry)).length;
  const remainingCount = entries.length - sourcedCount - summarizedCount;
  if (remainingCount > 0) {
    labels.push(localization ? localization.extra("remaining", remainingCount) : `Performed ${remainingCount} other ${remainingCount === 1 ? "action" : "actions"}`);
  }
  const sentenceLabels = labels.map((label, index) =>
    index === 0 ? label : label.charAt(0).toLowerCase() + label.slice(1),
  );
  const summary = localization
    ? (localization.sentence ?? localization.list)(labels)
    : sentenceLabels.length < 3
      ? sentenceLabels.join(" and ")
      : `${sentenceLabels.slice(0, -1).join(", ")}, and ${sentenceLabels.at(-1)}`;
  return { summary, hasFailure: summaries.some((group) => group.failedCount > 0) };
}

export function toolGroupSummaryKind(
  entries: ReadonlyArray<WorkLogPresentationEntry>,
): ToolGroupSummaryKind {
  const toolEntries = entries.filter((entry) => entry.itemType !== "reasoning");
  if (entries.length > 0 && toolEntries.length === 0) return "reasoning";
  entries = toolEntries;
  if (
    entries.length > 0 &&
    entries.every((entry) => resolveWorkEntryToolPresentation(entry)?.icon === "pull-request")
  )
    return "pull-request";
  const actions = new Set(entries.map(toolGroupAction));
  if (actions.size > 1 && [...actions].every((action) => EXPLORE_ACTIONS.has(action))) {
    return "code-search";
  }
  if (actions.size !== 1) return "mixed";
  const action = actions.values().next().value!;
  if (action !== "other") return action;
  const fallbackKinds = new Set(
    entries.map((entry): ToolGroupSummaryKind => {
      if (entry.itemType === "dynamic_tool") return "dynamic-tool";
      if (entry.itemType === "subagent") return "agent-tool";
      if (entry.tone === "thinking") return "agent-tool";
      if (entry.tone === "tool") return "tone-tool";
      return "other";
    }),
  );
  return fallbackKinds.size === 1 ? fallbackKinds.values().next().value! : "mixed";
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
