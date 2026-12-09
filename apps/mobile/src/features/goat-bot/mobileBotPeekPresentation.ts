import { commandDisplayText } from "@goat/client-runtime/work-log/command-label";
import type {
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2TurnItem,
} from "@goat/contracts";
import {
  resolveGoatMcpItemCall,
  resolveGoatMcpShippedToolId,
} from "@goat/shared/goatMcpToolPresentation";
import * as DateTime from "effect/DateTime";

export interface MobilePeekStep {
  readonly key: string;
  readonly label: string;
  readonly kind: "read" | "edit" | "run" | "failed";
  readonly active: boolean;
}

export interface MobilePeekWorkBlock {
  readonly kind: "work";
  readonly key: string;
  readonly completedSteps: ReadonlyArray<MobilePeekStep>;
  readonly runningSteps: ReadonlyArray<MobilePeekStep>;
  readonly isRunning: boolean;
  readonly interrupted: boolean;
  readonly durationLabel: string | null;
}

export interface MobilePeekMessageEntry {
  readonly kind: "message";
  readonly key: string;
  readonly text: string;
}

export type MobilePeekActivityEntry = MobilePeekWorkBlock | MobilePeekMessageEntry;

/** Tools that report task outcomes back to the bot; excluded from peek tool folds (GOAT 1 parity). */
const REPORT_TOOLS = new Set([
  "goat_thread_report_result",
  "channel_task_report",
  "goat_channel_task_report",
]);

const CODE_MODE_TOOLS = new Set(["goat_run", "goat_code_run", "code.run"]);

const KNOWN_NATIVE_TOOL_LABELS: Readonly<
  Record<string, { readonly active: string; readonly done: string; readonly kind: "read" | "edit" | "run" }>
> = {
  read_file: { active: "Reading file", done: "Read file", kind: "read" },
  view_file: { active: "Reading file", done: "Read file", kind: "read" },
  view_file_outline: { active: "Inspecting file outline", done: "Inspected file outline", kind: "read" },
  view_code_item: { active: "Inspecting code item", done: "Inspected code item", kind: "read" },
  list_dir: { active: "Listing folder", done: "Listed folder", kind: "read" },
  find_by_name: { active: "Finding files", done: "Found files", kind: "read" },
  grep_search: { active: "Searching files", done: "Searched files", kind: "read" },
  search_web: { active: "Searching the web", done: "Searched the web", kind: "read" },
  read_url_content: { active: "Reading web page", done: "Read web page", kind: "read" },
  edit_file: { active: "Editing file", done: "Edited file", kind: "edit" },
  replace_file_content: { active: "Editing file", done: "Edited file", kind: "edit" },
  multi_replace_file_content: { active: "Editing file", done: "Edited file", kind: "edit" },
  write_file: { active: "Writing file", done: "Wrote file", kind: "edit" },
  write_to_file: { active: "Writing file", done: "Wrote file", kind: "edit" },
  run_command: { active: "Running command", done: "Ran command", kind: "run" },
  command_status: { active: "Checking command status", done: "Checked command status", kind: "read" },
  send_command_input: { active: "Sending command input", done: "Sent command input", kind: "run" },
  invoke_subagent: { active: "Starting subagent", done: "Started subagent", kind: "run" },
  start_subagent: { active: "Starting subagent", done: "Started subagent", kind: "run" },
  define_subagent: { active: "Defining subagent", done: "Defined subagent", kind: "run" },
  send_message: { active: "Sending message", done: "Sent message", kind: "run" },
  update_steps: { active: "Updating checklist", done: "Updated checklist", kind: "run" },
  ask_question: { active: "Asking a question", done: "Asked a question", kind: "run" },
  call_mcp_tool: { active: "Calling tool", done: "Called tool", kind: "run" },
  list_resources: { active: "Listing resources", done: "Listed resources", kind: "read" },
  read_resource: { active: "Reading resource", done: "Read resource", kind: "read" },
};

const RAW_WIRE_ID_RE =
  /^(?:mcp__[a-z0-9_-]+__|(?:goat[-_]?direct|goat|t3[-_]?code)[.:/][a-z0-9_.-]+|[a-z0-9_-]+:[a-z0-9_.-]+|[a-z0-9_-]+\.[a-z][a-z0-9_-]*_[a-z0-9_.-]+|[a-z][a-z0-9]*(?:_[a-z0-9]+)+)$/iu;
const SHELL_WRAPPER_RE =
  /^(?:\/(?:usr\/)?bin\/)?(?:zsh|bash|sh|dash|fish|pwsh|powershell|cmd(?:\.exe)?)\s+(?:-[a-z]*c|-command|\/c)\b/iu;

function isRawWireIdentifier(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed || /\s/u.test(trimmed)) return false;
  return RAW_WIRE_ID_RE.test(trimmed);
}

function stripOutputBoilerplate(text: string): string {
  let rest = text;
  for (let i = 0; i < 4; i += 1) {
    const trimmed = rest.trimStart();
    if (trimmed.startsWith("Created At:") || trimmed.startsWith("Completed At:")) {
      const nl = trimmed.indexOf("\n");
      if (nl === -1) return "";
      rest = trimmed.slice(nl + 1);
    } else {
      break;
    }
  }
  return rest.trim();
}

function shortPath(path: string): string {
  const trimmed = path.trim().replace(/^['"]|['"]$/gu, "").replace(/[\\/]+$/u, "");
  if (!trimmed) return path;
  const parts = trimmed.split(/[\\/]/u);
  return parts.length <= 2 ? trimmed : parts.slice(-2).join("/");
}

function stripLeadingCd(command: string): string {
  let current = command.trim();
  for (let i = 0; i < 3; i += 1) {
    const match = /^cd\s+(?:"[^"]*"|'[^']*'|\S+)\s*(?:&&|;)\s*(.+)$/su.exec(current);
    if (!match?.[1]) break;
    current = match[1].trim();
  }
  return current;
}

function sentenceCaseWords(raw: string): string {
  const cleaned = raw
    .replace(/^mcp__.+?__/iu, "")
    .replace(/^(?:goat[-_]direct|goatdirect|goat|t3[-_]?code)[.:/_-]/iu, "")
    .replace(/^[a-z0-9_-]+[.:/]/iu, "")
    .replace(/([a-z0-9])([A-Z])/gu, "$1 $2")
    .replace(/[_-]+/gu, " ")
    .replace(/\s+/gu, " ")
    .trim();
  if (!cleaned) return "Tool";
  return cleaned.charAt(0).toUpperCase() + cleaned.slice(1).toLowerCase();
}

function resolveCodeModeCall(
  toolName: string,
  input: unknown,
  active: boolean,
): { readonly label: string; readonly kind: "run" } | null {
  const normalized = toolName.trim().toLowerCase();
  const bare = normalized.replace(/^mcp__.+?__/u, "").replace(/^(?:goat[-_]?direct|goat)[.:/]/u, "");
  if (CODE_MODE_TOOLS.has(bare)) {
    return { label: active ? "Running code mode" : "Ran code mode", kind: "run" };
  }
  if ((bare === "goat_call" || bare === "call") && typeof input === "object" && input !== null) {
    const rawTarget =
      "path" in input && typeof (input as { readonly path?: unknown }).path === "string"
        ? (input as { readonly path: string }).path
        : "name" in input && typeof (input as { readonly name?: unknown }).name === "string"
          ? (input as { readonly name: string }).name
          : "";
    if (CODE_MODE_TOOLS.has(rawTarget.trim().toLowerCase())) {
      return { label: active ? "Running code mode" : "Ran code mode", kind: "run" };
    }
  }
  return null;
}

function presentMcpToolCall(input: {
  readonly toolName: string | null | undefined;
  readonly input?: unknown;
  readonly active: boolean;
}): { readonly label: string; readonly kind: "read" | "edit" | "run" } | null {
  if (!input.toolName) return null;
  const codeMode = resolveCodeModeCall(input.toolName, input.input, input.active);
  if (codeMode) return codeMode;

  const resolved = resolveGoatMcpItemCall({ toolName: input.toolName, input: input.input });
  const def = resolved.definition;
  if (!def) return null;
  const [, runningVerb, completedVerb, detail] = def.labels;
  const verb = input.active ? runningVerb : completedVerb;
  const label = `${verb} ${detail}`.trim();
  const isRead =
    def.summaryAction.startsWith("read-") ||
    def.summaryAction.endsWith("-read") ||
    def.summaryAction.endsWith("-list") ||
    def.summaryAction.endsWith("-status") ||
    def.summaryAction === "capabilities" ||
    def.summaryAction === "search-prs" ||
    def.summaryAction === "list-prs";
  return { label, kind: isRead ? "read" : "run" };
}

function classifySimpleReadCommand(
  command: string,
  active: boolean,
): { readonly label: string; readonly kind: "read" } | null {
  if (/[|;&<>]/u.test(command)) return null;
  const catMatch = /^(?:cat|head|tail|bat)\s+(?:-\S+\s+)*([^\s-]\S*)$/u.exec(command);
  if (catMatch?.[1]) {
    return { label: `${active ? "Reading" : "Read"} ${shortPath(catMatch[1])}`, kind: "read" };
  }
  const searchMatch = /^(?:rg|grep|ag)\s+(?:-[^\s]+\s+)*(?:"([^"]+)"|'([^']+)'|([^\s-]\S*))/u.exec(
    command,
  );
  if (searchMatch) {
    const pattern = searchMatch[1] ?? searchMatch[2] ?? searchMatch[3] ?? "";
    if (pattern) {
      return {
        label: `${active ? "Searching" : "Searched"} ${pattern.length > 40 ? `${pattern.slice(0, 37)}…` : pattern}`,
        kind: "read",
      };
    }
  }
  const listMatch = /^(?:ls|tree)\s*(?:-\S+\s*)*([^\s-]\S*)?$/u.exec(command);
  if (listMatch) {
    const target = listMatch[1] ? ` ${shortPath(listMatch[1])}` : " files";
    return { label: `${active ? "Listing" : "Listed"}${target}`, kind: "read" };
  }
  return null;
}

function presentCommand(
  command: string,
  options: { readonly active: boolean; readonly failed: boolean },
): { readonly label: string; readonly kind: "read" | "run" } {
  const trimmed = command.trim();
  if (!trimmed) {
    return {
      label: options.failed ? "Command failed" : options.active ? "Running command" : "Ran command",
      kind: "run",
    };
  }
  const unwrapped = stripLeadingCd(commandDisplayText(trimmed).replace(/\s+/gu, " ").trim());
  if (!options.failed) {
    const readStep = classifySimpleReadCommand(unwrapped, options.active);
    if (readStep) return readStep;
  }
  const verb = options.failed ? "Failed" : options.active ? "Running" : "Ran";
  return { label: `${verb} ${unwrapped || trimmed}`.trim(), kind: "run" };
}

/** Humanizes any raw tool name (GOAT MCP, generic MCP, or snake_case built-in). */
export function humanizeMobileToolName(
  toolName: string | null | undefined,
  options: { readonly input?: unknown; readonly active?: boolean } = {},
): { readonly label: string; readonly kind: "read" | "edit" | "run" } {
  const active = options.active === true;
  const trimmed = (toolName ?? "").trim();
  if (!trimmed) return { label: active ? "Running tool" : "Ran tool", kind: "run" };

  const goatMcp = presentMcpToolCall({ toolName: trimmed, input: options.input, active });
  if (goatMcp) return goatMcp;

  const known = KNOWN_NATIVE_TOOL_LABELS[trimmed.toLowerCase()];
  if (known) {
    return { label: active ? known.active : known.done, kind: known.kind };
  }

  if (!isRawWireIdentifier(trimmed) && !trimmed.includes("__")) {
    return { label: trimmed, kind: "run" };
  }

  return { label: sentenceCaseWords(trimmed), kind: "run" };
}

type TurnItemStatus = OrchestrationV2TurnItem["status"];

function isStatusActive(status: TurnItemStatus | undefined): boolean {
  return status === "pending" || status === "running" || status === "waiting";
}

function isStatusInterrupted(status: TurnItemStatus | undefined): boolean {
  return status === "cancelled" || status === "interrupted";
}

function stepKey(item: Pick<OrchestrationV2TurnItem, "id" | "runId">): string {
  return item.runId ? `${item.runId}/${item.id}` : item.id;
}

function isExcludedReportTool(
  toolName: string | null | undefined,
  input: unknown,
): boolean {
  if (!toolName) return false;
  const resolved = resolveGoatMcpItemCall({ toolName, input });
  const shippedId = resolveGoatMcpShippedToolId(resolved.toolName);
  if (shippedId && REPORT_TOOLS.has(shippedId)) return true;
  const bare = (resolved.toolName ?? toolName)
    .trim()
    .toLowerCase()
    .replace(/^mcp__.+?__/u, "")
    .replace(/^(?:goat[-_]?direct|goat)[.:/]/u, "");
  if (REPORT_TOOLS.has(bare)) return true;
  if ((bare === "goat_call" || bare === "call") && typeof input === "object" && input !== null) {
    const rawTarget =
      "path" in input && typeof (input as { readonly path?: unknown }).path === "string"
        ? (input as { readonly path: string }).path
        : "name" in input && typeof (input as { readonly name?: unknown }).name === "string"
          ? (input as { readonly name: string }).name
          : "";
    const normalized = rawTarget.trim().toLowerCase().replaceAll(".", "_");
    if (
      REPORT_TOOLS.has(normalized) ||
      normalized === "thread_report_result" ||
      REPORT_TOOLS.has(`goat_${normalized}`)
    ) {
      return true;
    }
  }
  return false;
}

/** Converts an `OrchestrationV2TurnItem` into a humanized peek step, or null if non-tool/excluded. */
export function presentMobilePeekStep(
  item: OrchestrationV2TurnItem,
  options: { readonly active?: boolean } = {},
): MobilePeekStep | null {
  const key = stepKey(item);
  const active = options.active ?? isStatusActive(item.status);

  switch (item.type) {
    case "command_execution": {
      const failed =
        !active &&
        (item.status === "failed" ||
          item.outputIndicatesFailure === true ||
          (item.exitCode !== undefined && item.exitCode !== 0));
      const firstAction = item.commandActions?.[0];
      const actionStep =
        firstAction === undefined
          ? null
          : firstAction.type === "read"
            ? {
                label: `${active ? "Reading" : "Read"} ${shortPath(firstAction.path)}`,
                kind: "read" as const,
              }
            : firstAction.type === "list"
              ? {
                  label: `${active ? "Listing" : "Listed"}${firstAction.path ? ` ${shortPath(firstAction.path)}` : " files"}`,
                  kind: "read" as const,
                }
              : {
                  label: `${active ? "Searching" : "Searched"} ${firstAction.query ?? (firstAction.path ? shortPath(firstAction.path) : "files")}`,
                  kind: "read" as const,
                };
      if (!failed && actionStep !== null) {
        return {
          key,
          label: actionStep.label,
          kind: actionStep.kind,
          active,
        };
      }
      const rawCommand = item.input?.trim() || item.title?.trim() || "";
      const title = item.title?.trim() ?? "";
      if (
        title &&
        title !== item.input &&
        !SHELL_WRAPPER_RE.test(title) &&
        !isRawWireIdentifier(title)
      ) {
        const prefix = failed ? "Failed" : active ? "Running" : "Ran";
        const alreadyPrefixed =
          /^(?:ran|running|failed|read|reading|searched|searching|listed|listing)\b/iu.test(title);
        return {
          key,
          label: alreadyPrefixed ? title : `${prefix} ${title}`,
          kind: failed ? "failed" : "run",
          active,
        };
      }
      const presented = presentCommand(rawCommand, { active, failed });
      return {
        key,
        label: presented.label,
        kind: failed ? "failed" : presented.kind,
        active,
      };
    }
    case "file_change": {
      const verb = active ? "Editing" : "Edited";
      const label =
        item.changes !== undefined && item.changes.length > 1
          ? `${verb} ${item.changes.length} files`
          : `${verb} ${shortPath(item.fileName || "file")}`.trim();
      return {
        key,
        label,
        kind: !active && item.status === "failed" ? "failed" : "edit",
        active,
      };
    }
    case "file_search": {
      const verb = active ? "Searching" : "Searched";
      const pattern = (item.pattern ?? item.title ?? "").trim();
      return {
        key,
        label: pattern ? `${verb} ${pattern}` : `${verb} files`,
        kind: !active && item.status === "failed" ? "failed" : "read",
        active,
      };
    }
    case "web_search": {
      const verb = active ? "Searching" : "Searched";
      const query = (item.title?.trim() || (item.patterns ?? []).join(", ").trim());
      return {
        key,
        label: query ? `${verb} ${query}` : `${verb} the web`,
        kind: !active && item.status === "failed" ? "failed" : "read",
        active,
      };
    }
    case "dynamic_tool": {
      if (isExcludedReportTool(item.toolName, item.input)) return null;
      const failed = !active && item.status === "failed";
      const goatMcp = presentMcpToolCall({
        toolName: item.toolName,
        input: item.input,
        active,
      });
      const rawSummary = (item.toolSummary ?? item.title ?? "").trim();
      const cleanedSummary = stripOutputBoilerplate(rawSummary).split(/\r?\n/u)[0]?.trim() ?? "";
      const usableSummary =
        cleanedSummary.length > 0 &&
        !isRawWireIdentifier(cleanedSummary) &&
        !SHELL_WRAPPER_RE.test(cleanedSummary)
          ? cleanedSummary
          : "";

      if (goatMcp) {
        const label =
          usableSummary && usableSummary.toLowerCase() !== goatMcp.label.toLowerCase()
            ? `${goatMcp.label} · ${usableSummary}`
            : goatMcp.label;
        return { key, label, kind: failed ? "failed" : goatMcp.kind, active };
      }

      if (usableSummary) {
        const rawName = (item.toolName ?? "").trim();
        if (rawName && !isRawWireIdentifier(rawName)) {
          if (/^(?:ran|run|running)$/iu.test(rawName)) {
            const presented = presentCommand(usableSummary, { active, failed });
            return { key, label: presented.label, kind: failed ? "failed" : presented.kind, active };
          }
          const lowerSummary = usableSummary.toLowerCase();
          const lowerName = rawName.toLowerCase();
          const label = lowerSummary.startsWith(lowerName)
            ? usableSummary
            : `${rawName} ${usableSummary}`;
          const kind = /^(?:read|reading|searched|searching|explored|listed)$/iu.test(rawName)
            ? "read"
            : /^(?:edited|editing|wrote|writing)$/iu.test(rawName)
              ? "edit"
              : "run";
          return { key, label, kind: failed ? "failed" : kind, active };
        }
        return { key, label: usableSummary, kind: failed ? "failed" : "run", active };
      }

      const humanized = humanizeMobileToolName(item.toolName, { input: item.input, active });
      return { key, label: humanized.label, kind: failed ? "failed" : humanized.kind, active };
    }
    case "subagent": {
      const target =
        (item.title?.trim() || item.prompt?.trim() || "subagent").split(/\r?\n/u)[0] ?? "subagent";
      const verb = active ? "Running" : "Started";
      return {
        key,
        label: `${verb} ${target}`,
        kind: !active && item.status === "failed" ? "failed" : "run",
        active,
      };
    }
    default:
      return null;
  }
}

function toEpochMs(value: unknown): number | null {
  if (value === undefined || value === null) return null;
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string") {
    const parsed = Date.parse(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  if (DateTime.isDateTime(value)) {
    return DateTime.toEpochMillis(value);
  }
  return null;
}

/** Plain-arithmetic duration label (Hermes-safe: never calls Intl.DurationFormat/PluralRules). */
export function formatMobileStepDuration(ms: number): string {
  const clamped = Math.max(0, ms);
  if (clamped < 1_000) return "<1s";
  const totalSeconds = Math.floor(clamped / 1_000);
  if (totalSeconds < 60) return `${totalSeconds}s`;
  const totalMinutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (totalMinutes < 60) return seconds > 0 ? `${totalMinutes}m ${seconds}s` : `${totalMinutes}m`;
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return minutes > 0 ? `${hours}h ${minutes}m` : `${hours}h`;
}

/**
 * Groups a worker thread's visible turn items into interleaved assistant messages and
 * default-collapsed humanized tool folds, excluding worker brief `user_message` items.
 */
export function buildMobilePeekActivity(
  rows: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  limit: number,
): ReadonlyArray<MobilePeekActivityEntry> {
  const entries: Array<MobilePeekActivityEntry> = [];
  let pendingWork: {
    key: string;
    completedSteps: Array<MobilePeekStep>;
    runningSteps: Array<MobilePeekStep>;
    interrupted: boolean;
    startMs: number | null;
    endMs: number | null;
  } | null = null;

  const flushWork = () => {
    if (pendingWork === null) return;
    const isRunning = pendingWork.runningSteps.length > 0;
    const durationLabel =
      pendingWork.startMs !== null &&
      pendingWork.endMs !== null &&
      pendingWork.endMs >= pendingWork.startMs
        ? formatMobileStepDuration(pendingWork.endMs - pendingWork.startMs)
        : null;
    entries.push({
      kind: "work",
      key: `work:${pendingWork.key}`,
      completedSteps: pendingWork.completedSteps,
      runningSteps: pendingWork.runningSteps,
      isRunning,
      interrupted: !isRunning && pendingWork.interrupted,
      durationLabel,
    });
    pendingWork = null;
  };

  for (const row of rows) {
    const item = row.item;
    if (item.type === "assistant_message") {
      if (item.text.trim().length === 0) continue;
      flushWork();
      entries.push({
        kind: "message",
        key: item.id,
        text: item.text,
      });
      continue;
    }

    const step = presentMobilePeekStep(item);
    if (step === null) continue;

    if (pendingWork === null) {
      pendingWork = {
        key: step.key,
        completedSteps: [],
        runningSteps: [],
        interrupted: false,
        startMs: null,
        endMs: null,
      };
    }

    if (step.active) {
      pendingWork.runningSteps.push(step);
    } else {
      pendingWork.completedSteps.push(step);
    }
    if (isStatusInterrupted(item.status)) {
      pendingWork.interrupted = true;
    }

    const started = toEpochMs(item.startedAt ?? item.updatedAt);
    const updated = toEpochMs(item.completedAt ?? item.updatedAt ?? item.startedAt);
    if (started !== null && (pendingWork.startMs === null || started < pendingWork.startMs)) {
      pendingWork.startMs = started;
    }
    if (updated !== null && (pendingWork.endMs === null || updated > pendingWork.endMs)) {
      pendingWork.endMs = updated;
    }
  }

  flushWork();
  return limit <= 0 ? [] : entries.slice(-limit);
}
