import { webT, type WebLocale } from "~/timeline/webI18n";
import { parseCommandRowLabel } from "@goat2/client/work-log";
import { commandProgramName } from "@goat2/client/work-log";
import {
  commandlessCommandLabel,
  liveActivityToolStatus,
  normalizeCompactToolLabel,
} from "@goat2/client/work-log";
import {
  formatCommandActionsLabel,
  resolveWorkEntryToolPresentation,
  toolGroupAction,
  workEntryCommandActions,
} from "@goat2/client/runtime/work-log/presentation";
import type { RunId } from "@goat2/contracts";
import { resolveGoatMcpItemCall } from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import { isHostPath } from "@goat2/client/path";
import {
  collectToolFilePaths,
  formatReadToolLabel,
  formatSearchToolLabel,
} from "@goat2/client/runtime/shared/toolActivityLabels";
import { dynamicToolTitle } from "@goat2/client/runtime/shared/toolActivity";
import { formatWorkspaceRelativePath } from "../../filePathDisplay";
import {
  workEntryIndicatesToolNeutralStatus,
  workLogEntryIsToolLike,
  type TimelineEntry,
  type WorkLogEntry,
} from "../../session-logic";
import type { ThreadShell } from "../../types";

export function timelineEntryRunId(entry: TimelineEntry): RunId | null {
  if (entry.kind === "message") {
    return entry.message.role === "assistant" ? (entry.message.runId ?? null) : null;
  }
  if (entry.kind === "proposed-plan") {
    return entry.proposedPlan.runId;
  }
  if (entry.kind === "html-render" || entry.kind === "mcp-app" || entry.kind === "sent-message")
    return entry.runId;
  return entry.kind === "work" ? (entry.entry.runId ?? null) : null;
}

export function workEntryIsActiveTurnActivity(entry: WorkLogEntry): boolean {
  return (
    entry.toolLifecycleStatus === "inProgress" ||
    (entry.toolLifecycleStatus === undefined &&
      (entry.sourceActivityKind === "task.progress" || workLogEntryIsToolLike(entry)))
  );
}

export function singleToolCallLabel(entry: WorkLogEntry): string {
  if (entry.itemType === "reasoning") return entry.detail?.trim().replace(/\s+/g, " ") || "Thought";
  const toolPresentation = resolveWorkEntryToolPresentation(entry, "completed");
  if (toolPresentation) return toolPresentation.displayName;
  const item = entry.structuredPayload;
  const title =
    item?.type === "dynamic_tool" ? dynamicToolTitle(item.toolName, item.input, item.title) : null;
  if (title) return title;
  if (entry.itemType === "web_search") return entry.toolTitle ?? "Web search";
  return workEntryDisplayLabel(entry, undefined);
}

function workEntryToolDataRecord(entry: WorkLogEntry): Record<string, unknown> | undefined {
  return entry.toolData !== null &&
    typeof entry.toolData === "object" &&
    !Array.isArray(entry.toolData)
    ? (entry.toolData as Record<string, unknown>)
    : undefined;
}

function workEntryReadRawPaths(entry: WorkLogEntry): readonly string[] {
  const fromChanged = entry.changedFiles ?? [];
  if (fromChanged.length > 0) return fromChanged;
  const structured = entry.structuredPayload;
  if (structured?.type === "dynamic_tool") {
    const structuredPaths = collectToolFilePaths({ input: structured.input });
    if (structuredPaths.length > 0) return structuredPaths;
  }
  return collectToolFilePaths(workEntryToolDataRecord(entry));
}

function workEntryReadPaths(entry: WorkLogEntry, workspaceRoot: string | undefined): string[] {
  return workEntryReadRawPaths(entry).map((filePath) =>
    formatWorkspaceRelativePath(filePath, workspaceRoot),
  );
}

function commandLabel(status: ReturnType<typeof liveActivityToolStatus>, command: string, locale?: WebLocale): string {
  const key = status === "inProgress" ? "ux.runtime.commandRunning"
    : status === "failed" ? "ux.runtime.commandFailed"
      : status === "declined" ? "ux.runtime.commandDeclined"
        : status === "stopped" ? "ux.runtime.commandStopped" : "ux.runtime.commandRan";
  return webT(key, { command }, locale);
}

function normalizeDirectoryPath(raw: string): string {
  const slashes = raw.trim().replaceAll("\\", "/");
  if (!slashes) return "";
  if (/^\/+$/u.test(slashes)) return "/";
  const trimmed = slashes.replace(/(?:\/+\.?)+$/u, "");
  return trimmed || (slashes.startsWith("/") ? "/" : "");
}

function formatCommandDirectorySuffix(
  directory: string | null,
  workspaceRoot: string | undefined,
): string | null {
  if (!directory) return null;
  const trimmed = normalizeDirectoryPath(directory);
  if (!trimmed || trimmed === ".") return null;
  if (workspaceRoot) {
    const normalizedRoot = normalizeDirectoryPath(workspaceRoot);
    if (normalizedRoot) {
      if (trimmed === normalizedRoot) return null;
      if (trimmed.startsWith(`${normalizedRoot}/`)) {
        const relative = normalizeDirectoryPath(trimmed.slice(normalizedRoot.length + 1));
        const cleanedRelative = relative.replace(/^(?:\.\/+)+/u, "");
        return !cleanedRelative || cleanedRelative === "." ? null : cleanedRelative;
      }
    }
  }
  const stripped = trimmed.replace(/^(?:\.\/+)+/u, "");
  return !stripped || stripped === "." ? null : stripped;
}

export interface WorkEntryCommandDisplayParts {
  readonly text: string;
  readonly directory: string | null;
}

export function workEntryCommandDisplayParts(
  entry: WorkLogEntry,
  workspaceRoot: string | undefined,
  locale?: WebLocale,
): WorkEntryCommandDisplayParts | null {
  if (entry.itemType === "system_notice" || entry.itemType === "reasoning" || entry.tone === "thinking") {
    return null;
  }
  if (resolveWorkEntryToolPresentation(entry) || workEntryCommandActions(entry)) {
    return null;
  }
  if (!entry.command?.trim()) return null;
  const parsed = parseCommandRowLabel(entry.command);
  const text =
    entry.itemType === "command_execution"
      ? commandLabel(liveActivityToolStatus(entry.toolLifecycleStatus, false), parsed.command, locale)
      : parsed.command;
  return {
    text,
    directory: formatCommandDirectorySuffix(parsed.directory, workspaceRoot),
  };
}

export function workEntryDisplayLabel(entry: WorkLogEntry, workspaceRoot: string | undefined) {
  if (entry.itemType === "system_notice") return entry.label;
  if (entry.itemType === "reasoning" || entry.tone === "thinking") {
    const thought = entry.detail?.trim().replace(/\s+/g, " ");
    return thought || entry.label;
  }
  const toolPresentation = resolveWorkEntryToolPresentation(entry);
  if (toolPresentation) return toolPresentation.displayName;
  const commandActions = workEntryCommandActions(entry);
  if (commandActions) {
    return formatCommandActionsLabel(commandActions, {
      formatPath: (path) => formatWorkspaceRelativePath(path, workspaceRoot),
    });
  }
  const commandParts = workEntryCommandDisplayParts(entry, workspaceRoot);
  if (commandParts) {
    return commandParts.directory
      ? `${commandParts.text} in ${commandParts.directory}`
      : commandParts.text;
  }
  const commandless = commandlessCommandLabel(
    entry,
    liveActivityToolStatus(entry.toolLifecycleStatus, false),
  );
  if (commandless) return commandless;
  const action = toolGroupAction(entry);
  if (action === "code-search" || action === "search") {
    const searchLabel =
      entry.itemType === "file_search"
        ? entry.label
        : formatSearchToolLabel(workEntryToolDataRecord(entry));
    if (searchLabel) return searchLabel;
  }
  const readPaths = action === "read" ? workEntryReadPaths(entry, workspaceRoot) : [];
  if (action === "read" && readPaths[0]) {
    return formatReadToolLabel(readPaths[0], readPaths.length - 1);
  }
  const providerRetry =
    entry.projectedItem?.item.type === "error" && entry.projectedItem.item.retry !== undefined;
  const item = entry.structuredPayload;
  const title =
    item?.type === "dynamic_tool" ? dynamicToolTitle(item.toolName, item.input, item.title) : null;
  if (title) return title;
  const compactDetail = entry.detail?.trim();
  const detailIsSearchOutput =
    (action === "code-search" || action === "search") && /[\r\n]/.test(compactDetail ?? "");
  if (compactDetail && !providerRetry && action !== "read" && !detailIsSearchOutput) {
    return compactDetail;
  }
  const [firstPath] = entry.changedFiles ?? [];
  if (firstPath) {
    const path = formatWorkspaceRelativePath(firstPath, workspaceRoot);
    return entry.changedFiles!.length === 1
      ? path
      : `${path} +${entry.changedFiles!.length - 1} more`;
  }
  if (action === "read" && !entry.viewedImagePath) {
    return "Read file";
  }
  const heading = normalizeCompactToolLabel(entry.toolTitle || entry.label);
  return `${heading.charAt(0).toUpperCase()}${heading.slice(1)}`;
}

export function threadReadTargetId(entry: Pick<WorkLogEntry, "structuredPayload">) {
  const item = entry.structuredPayload;
  if (item?.type !== "dynamic_tool") return null;
  if (resolveGoatMcpItemCall(item).definition?.summaryAction !== "thread-read") return null;
  const { input } = resolveGoatMcpItemCall(item);
  const threadId =
    input !== null && typeof input === "object" && "threadId" in input ? input.threadId : null;
  return typeof threadId === "string" && threadId.trim().length > 0 ? threadId.trim() : null;
}
const THREAD_READ_OBJECT = " a GOAT thread";
export function threadReadTargetTitle(
  shell: Pick<ThreadShell, "title" | "archivedAt" | "deletedAt"> | null,
) {
  if (!shell || shell.archivedAt !== null || shell.deletedAt !== null) return null;
  return shell.title.trim() || null;
}

export function threadReadLabelPrefix(label: string) {
  return label.endsWith(THREAD_READ_OBJECT)
    ? `${label.slice(0, -THREAD_READ_OBJECT.length)} thread`
    : null;
}

export function workEntryReadOutput(
  entry: Pick<
    WorkLogEntry,
    "changedFiles" | "detail" | "viewedImagePath" | "structuredPayload" | "toolData"
  >,
  workspaceRoot: string | undefined,
): string | null {
  const paths = [
    ...new Set(
      workEntryReadRawPaths(entry as WorkLogEntry)
        .map((path) => {
          const trimmed = path.trim().replaceAll("\\", "/");
          if (!workspaceRoot || isHostPath(trimmed)) {
            return trimmed;
          }
          const root = workspaceRoot.replaceAll("\\", "/").replace(/\/+$/, "");
          const relative = trimmed.replace(/^\.\//, "").replace(/^\/+/, "");
          return `${root}/${relative}`;
        })
        .filter((path) => path.length > 0),
    ),
  ];
  if (paths.length > 0) {
    return paths.join("\n");
  }
  return null;
}

export function liveWorkEntryLabel(
  entry: WorkLogEntry,
  workspaceRoot: string | undefined,
  active: boolean,
  locale?: WebLocale,
) {
  const status = liveActivityToolStatus(entry.toolLifecycleStatus, active);
  if (entry.itemType === "reasoning") {
    return (
      entry.detail?.trim().replace(/\s+/g, " ") ||
      (status === "inProgress" ? "Thinking" : "Thought")
    );
  }
  const toolPresentation = resolveWorkEntryToolPresentation({
    ...entry,
    toolLifecycleStatus: status,
  });
  if (toolPresentation) return toolPresentation.displayName;
  const commandActions = workEntryCommandActions(entry);
  if (commandActions) {
    return formatCommandActionsLabel(commandActions, {
      active: status === "inProgress",
      formatPath: (path) => formatWorkspaceRelativePath(path, workspaceRoot),
    });
  }
  const command = entry.command?.trim();
  if (command) {
    return commandLabel(status, commandProgramName(command) ?? "command", locale);
  }
  return commandlessCommandLabel(entry, status) ?? workEntryDisplayLabel(entry, workspaceRoot);
}

export function workEntryIsVisibleInGroup(
  entry: WorkLogEntry,
  expandedToolGroupEntry = false,
): boolean {
  if (entry.itemType === "reasoning") return Boolean(entry.detail?.trim());
  return (
    (expandedToolGroupEntry &&
      (entry.toolLifecycleStatus === "inProgress" ||
        entry.sourceActivityKind === "task.progress")) ||
    entry.toolLifecycleStatus === "stopped" ||
    !workEntryIndicatesToolNeutralStatus(entry)
  );
}
