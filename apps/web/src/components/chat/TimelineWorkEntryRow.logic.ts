import * as DateTime from "effect/DateTime";
import type { PluggableList } from "unified";
import type { Root, RootContent } from "mdast";
import { computerUseAppToolIcon, computerUseObservedApp } from "@goat2/client/work-log";
import { computerUseRun } from "@goat2/client/runtime/work-log/computerUse";
import { notificationChildThreadId } from "@goat2/client/runtime/state/threadExecution";
import { resolveWorkEntryToolPresentation } from "@goat2/client/runtime/work-log/presentation";
import { formatDuration } from "@goat2/client/orchestration-timing";
import { localizeDurationText } from "../../durationText.ts";
import type { WebLocale } from "../../i18n/index.ts";
import { isJavaScriptReplTool } from "@goat2/client/runtime/shared/toolSurface";
import {
  workEntryDisplayIndicatesToolFailure,
  workEntrySignalsSevereFailure,
  workLogEntryIsToolLike,
} from "../../session-logic";
import type { ToolRowDecoration } from "../../timeline/toolRowDecorations";
import { toolGroupAction } from "./MessagesTimeline.logic";
import { formatWorkspaceRelativePath } from "../../filePathDisplay";
import { splitsSurrogatePair } from "@goat2/client/linear-text";
import { type TimelineWorkEntry, type TimelineRow } from "./timelineRowContext";
import {
  workIconNameToGlyphKind,
  type WorkEntryIconName,
  type WorkLogGlyphKind,
} from "./TimelineToolActivityIcon";

export function toolGroupSummaryIconName(
  kind: Extract<TimelineRow, { kind: "work-toggle" }>["summaryKind"],
): WorkEntryIconName {
  switch (kind) {
    case "pull-request":
    case "link-pr":
    case "unlink-pr":
    case "list-prs":
    case "watch-pr":
    case "unwatch-pr":
      return "pull-request";
    case "read":
      return "eye";
    case "list":
      return "folder";
    case "edit":
      return "square-pen";
    case "command":
      return "terminal";
    case "thread-create":
      return "goat2";
    case "browser":
      return "browser";
    case "device":
      return "device";
    case "search":
      return "globe";
    case "code-search":
      return "search";
    case "other":
      return "wrench";
    case "dynamic-tool":
      return "hammer";
    case "reasoning":
      return "brain";
    case "agent-tool":
      return "bot";
    case "tone-tool":
      return "zap";
    case "update":
    case "mixed":
      return "hammer";
  }
}

export function workToneIcon(tone: TimelineWorkEntry["tone"]): {
  iconName: WorkEntryIconName;
  className: string;
} {
  if (tone === "error") {
    return {
      iconName: "circle-alert",
      className: "text-foreground/92",
    };
  }
  if (tone === "thinking") {
    return {
      iconName: "brain",
      className: "text-icon-muted",
    };
  }
  if (tone === "info") {
    return {
      iconName: "check",
      className: "text-muted-foreground",
    };
  }
  return {
    iconName: "zap",
    className: "text-foreground/92",
  };
}

export function workEntryRawCommand(
  workEntry: Pick<TimelineWorkEntry, "command" | "rawCommand">,
): string | null {
  const rawCommand = workEntry.rawCommand?.trim();
  if (!rawCommand || !workEntry.command) {
    return null;
  }
  return rawCommand === workEntry.command.trim() ? null : rawCommand;
}

export function buildToolCallExpandedBody(
  workEntry: TimelineWorkEntry,
  workspaceRoot: string | undefined,
  visibleLabel: string,
  viewedImagePath: string | null,
): string | null {
  const blocks: string[] = [];
  const seen = new Set<string>([visibleLabel.trim()]);
  const addBlock = (value: string | null | undefined) => {
    const text = value?.trim();
    if (!text || seen.has(text)) return;
    seen.add(text);
    blocks.push(text);
  };
  if (workEntry.itemType === "dynamic_tool" && workEntry.toolData !== undefined) {
    const input =
      workEntry.structuredPayload?.type === "dynamic_tool"
        ? workEntry.structuredPayload.input
        : workEntry.toolData !== null &&
            typeof workEntry.toolData === "object" &&
            "input" in workEntry.toolData
          ? workEntry.toolData.input
          : undefined;
    if (input !== undefined) addBlock(`Tool input\n${JSON.stringify(input, null, 2)}`);
  }
  const command = workEntry.command?.trim();
  const raw = workEntryRawCommand(workEntry);
  if (command === visibleLabel.trim()) {
    seen.add(command);
  } else {
    addBlock(raw ?? command);
  }
  const detail = workEntry.detail?.trim();
  if (detail !== viewedImagePath?.trim()) {
    addBlock(detail);
  }
  const viewedImagePaths = new Set(
    viewedImagePath
      ? [viewedImagePath.trim(), formatWorkspaceRelativePath(viewedImagePath, workspaceRoot)]
      : [],
  );
  const changedFiles = (workEntry.changedFiles ?? []).flatMap((filePath) => {
    const formattedPath = formatWorkspaceRelativePath(filePath, workspaceRoot);
    return viewedImagePaths.has(filePath) ||
      viewedImagePaths.has(formattedPath) ||
      filePath.trim() === detail ||
      formattedPath === detail
      ? []
      : [formattedPath];
  });
  if (changedFiles.length > 0) {
    addBlock([...new Set(changedFiles)].join("\n"));
  }
  return blocks.length > 0 ? blocks.join("\n\n") : null;
}

export function workEntryIconName(workEntry: TimelineWorkEntry): WorkEntryIconName {
  if (workEntry.structuredPayload?.type === "notification") {
    if (workEntry.structuredPayload.outcome === "failed") return "circle-alert";
    const source = workEntry.structuredPayload.source;
    switch (source.kind) {
      case "subagent":
      case "delegated_task":
        return "bot";
      case "command":
        return "terminal";
      case "monitor":
        return "eye";
      case "question":
        return "message-circle";
      case "background_task":
        return "zap";
      case "system":
        return "goat2";
      case "goat_bot_event":
        return "bot";
      default:
        source satisfies never;
        return "zap";
    }
  }
  if (workEntry.itemType === "user_input_request" || workEntry.itemType === "approval_request") {
    return "message-circle";
  }
  // A server status line, such as a host's resource pressure, reads as monitoring.
  if (workEntry.itemType === "system_notice") return "eye";
  if (workEntry.toolSurface) return workEntry.toolSurface;
  if (
    workEntry.structuredPayload?.type === "dynamic_tool" &&
    isJavaScriptReplTool(workEntry.structuredPayload.toolName)
  )
    return "code";
  const toolPresentation = resolveWorkEntryToolPresentation(workEntry);
  if (toolPresentation) return toolPresentation.icon;
  const action = toolGroupAction(workEntry);
  if (action !== "other") return toolGroupSummaryIconName(action);

  switch (workEntry.itemType) {
    case "dynamic_tool":
      return "wrench";
    case "subagent":
      return "bot";
  }

  return workToneIcon(workEntry.tone).iconName;
}

// Look past the visible label so long destinations and inline delimiters can close.
// This is bounded lookahead, not document-wide Markdown parity: a closing delimiter
// or reference definition beyond this prefix remains unresolved by the parser.
export const THOUGHT_PREVIEW_SOURCE_MAX_LENGTH = 8_192;
export const THOUGHT_PREVIEW_MAX_LENGTH = 2_048;

export function sliceThoughtPreviewSource(text: string): string {
  return text.slice(
    0,
    splitsSurrogatePair(text, THOUGHT_PREVIEW_SOURCE_MAX_LENGTH)
      ? THOUGHT_PREVIEW_SOURCE_MAX_LENGTH - 1
      : THOUGHT_PREVIEW_SOURCE_MAX_LENGTH,
  );
}

/** Compact reasoning keeps formulas while flattening other Markdown into label text. */
export function remarkThoughtPreview(fallback: string) {
  return (tree: Root) => {
    const children: RootContent[] = [];
    let remaining = THOUGHT_PREVIEW_MAX_LENGTH;
    let fragments: string[] = [];
    const flush = () => {
      if (fragments.length === 0) return;
      children.push({ type: "text", value: fragments.join("").replace(/\s+/g, " ") });
      fragments = [];
    };
    const take = (value: string) => {
      const text = value.slice(0, remaining);
      remaining = text.length < value.length ? 0 : remaining - text.length;
      // A cut here or at the source limit must not leave half a surrogate pair.
      return text.replace(/[\uD800-\uDBFF]$/, "");
    };
    const append = (value: string) => {
      fragments.push(take(value));
    };
    const visit = (node: Root | RootContent) => {
      if (remaining === 0 || node.type === "html" || node.type === "definition") return;
      if (node.type === "math" || node.type === "inlineMath") {
        flush();
        const value = take(node.value);
        children.push({
          type: "inlineMath",
          value,
          position: node.position,
          data: {
            hName: "code",
            hProperties: { className: ["language-math", "math-inline"] },
            hChildren: [{ type: "text", value }],
          },
        });
      } else if ("alt" in node) append(node.alt ?? "");
      else if ("value" in node) append(node.value);
      else if ("children" in node) {
        for (const [index, child] of node.children.entries()) {
          if (remaining === 0) break;
          if (
            index &&
            ["root", "blockquote", "list", "listItem", "table", "tableRow"].includes(node.type)
          )
            append(" ");
          visit(child);
        }
      } else if (node.type === "break") append(" ");
    };
    visit(tree);
    flush();
    const first = children[0];
    const last = children.at(-1);
    if (first?.type === "text") first.value = first.value.trimStart();
    if (last?.type === "text") last.value = last.value.trimEnd();
    tree.children = children.some((child) => child.type !== "text" || child.value)
      ? children
      : [{ type: "text", value: fallback }];
  };
}

const thoughtPreviewPlugins = new Map<string, PluggableList>();

/** The preview of a thought, reading fallback when it has no text. One list per word, so a row keeps its plugins. */
export function thoughtPreviewPluginsFor(fallback: string): PluggableList {
  let plugins = thoughtPreviewPlugins.get(fallback);
  if (plugins === undefined) {
    plugins = [[remarkThoughtPreview, fallback]];
    thoughtPreviewPlugins.set(fallback, plugins);
  }
  return plugins;
}

/** Phase 10: omit sub-5s work-log duration noise (`3ms`, `1s`, `4.9s`). */
export const WORK_LOG_MIN_DURATION_MS = 5_000;

function toEpochMs(value: unknown): number | null {
  if (value === null || value === undefined) return null;
  if (DateTime.isDateTime(value)) {
    const ms = DateTime.toEpochMillis(value);
    return Number.isFinite(ms) ? ms : null;
  }
  if (typeof value === "string") {
    const ms = Date.parse(value);
    return Number.isFinite(ms) ? ms : null;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : null;
  }
  return null;
}

/** Format a work-log duration only when it is at least 5 seconds; otherwise omit noise. */
export function formatWorkLogDuration(durationMs: number | null | undefined, locale?: WebLocale): string | null {
  if (durationMs === null || durationMs === undefined || !Number.isFinite(durationMs)) {
    return null;
  }
  if (durationMs < WORK_LOG_MIN_DURATION_MS) return null;
  return localizeDurationText(formatDuration(durationMs), locale);
}

/** Elapsed milliseconds of a completed work-log entry from its projected item timestamps. */
export function workEntryDurationMs(workEntry: TimelineWorkEntry): number | null {
  if (workEntry.toolLifecycleStatus === "inProgress") return null;
  const item = workEntry.projectedItem?.item;
  if (!item) return null;
  const startedAt = toEpochMs(item.startedAt);
  const completedAt = toEpochMs(item.completedAt);
  if (startedAt === null || completedAt === null) return null;
  return Math.max(0, completedAt - startedAt);
}

/** Elapsed milliseconds across a work group, using completed item bounds when available. */
export function workGroupDurationMs(
  entries: ReadonlyArray<TimelineWorkEntry>,
): number | undefined {
  let minStart: number | null = null;
  let maxEnd: number | null = null;
  for (const entry of entries) {
    if (entry.toolLifecycleStatus === "inProgress") return undefined;
    const item = entry.projectedItem?.item;
    const startedAt = toEpochMs(item?.startedAt);
    const completedAt = toEpochMs(item?.completedAt);
    if (startedAt === null || completedAt === null) continue;
    if (minStart === null || startedAt < minStart) minStart = startedAt;
    if (maxEnd === null || completedAt > maxEnd) maxEnd = completedAt;
  }
  if (minStart === null || maxEnd === null) return undefined;
  return Math.max(0, maxEnd - minStart);
}

/** Resolve a work-log entry to one of the 6 canonical micro-glyph kinds (`INV-09`), or null if non-dedupable. */
export function workEntryGlyphKind(workEntry: TimelineWorkEntry): WorkLogGlyphKind | null {
  if (workEntry.id.startsWith("session_cleared:")) return null;
  const item = workEntry.projectedItem?.item;
  if (item?.type === "error" && item.status === "failed") return null;
  if (item?.type === "notification" && notificationChildThreadId(item.source) !== undefined) {
    return null;
  }
  if (workEntry.sourceActivityKind === "runtime.warning") return null;
  if (workEntryDisplayIndicatesToolFailure(workEntry)) return null;
  if (workEntrySignalsSevereFailure(workEntry) && !workLogEntryIsToolLike(workEntry)) return null;
  return workIconNameToGlyphKind(workEntryIconName(workEntry));
}

function workEntryHasCustomVisualIcon(
  workEntry: TimelineWorkEntry,
  decorations: ReadonlyMap<string, ToolRowDecoration>,
): boolean {
  const item = workEntry.projectedItem?.item;
  if (item && decorations.get(item.id)?.screenRun !== undefined) return true;
  if (workEntry.toolIcon !== undefined || workEntry.toolSource?.icon !== undefined) return true;
  const computerUse = computerUseRun(item);
  if (!computerUse) return false;
  const observedApp =
    item?.type === "dynamic_tool" ? computerUseObservedApp(item.output) : null;
  return computerUseAppToolIcon(computerUse.app, observedApp) !== undefined;
}

/**
 * Phase 09 same-kind run deduplication (`INV-09`):
 * Returns the set of entry IDs whose leading glyph should collapse into a centered 3px mid-dot
 * because the immediately preceding row renders the exact same micro-glyph kind, neither row has
 * a custom icon/screenRun/error/warning/Needs-you state, and the predecessor is not expanded.
 */
export function computeDeduplicatedWorkEntryIds(
  entries: ReadonlyArray<TimelineWorkEntry>,
  decorations: ReadonlyMap<string, ToolRowDecoration>,
  expandedEntryIds?: ReadonlySet<string>,
): ReadonlySet<string> {
  const dedup = new Set<string>();
  let previousKind: WorkLogGlyphKind | null = null;
  for (const entry of entries) {
    const hasCustomIcon = workEntryHasCustomVisualIcon(entry, decorations);
    const kind = hasCustomIcon ? null : workEntryGlyphKind(entry);
    if (kind !== null && previousKind !== null && kind === previousKind) {
      dedup.add(entry.id);
    }
    previousKind = expandedEntryIds?.has(entry.id) ? null : kind;
  }
  return dedup;
}
