// Pure presentation helpers for Bot Worker Activity Drawer (`WorkerPanel`) and native subagent
// transcripts (`AgentTranscript`): converts raw MCP wire IDs (`goat-direct.goat_call`, `mcp__*`),
// snake_case built-ins (`read_file`, `run_command`), and shell wrappers (`/bin/zsh -lc "cd ... && ..."`)
// into concise, human-readable single-line labels.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { presentWorkerCommand, presentWorkerMcpToolCall } from "../surfaces.ts";
import type { WorkStep } from "../host/deriveThread.ts";
import type { TurnItem } from "../host/wire.ts";

export interface PresentedWorkerStep {
  readonly key: string;
  readonly label: string;
  readonly kind: "read" | "edit" | "run" | "failed";
  readonly add?: string | undefined;
  readonly del?: string | undefined;
  readonly active?: boolean | undefined;
}

const KNOWN_NATIVE_TOOL_LABELS: Readonly<Record<string, { readonly active: string; readonly done: string; readonly kind: "read" | "edit" | "run" }>> = {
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

const RAW_WIRE_ID_RE = /^(?:mcp__[a-z0-9_-]+__|(?:goat[-_]?direct|goat|t3[-_]?code)[.:/][a-z0-9_.-]+|[a-z0-9_-]+:[a-z0-9_.-]+|[a-z0-9_-]+\.[a-z][a-z0-9_-]*_[a-z0-9_.-]+|[a-z][a-z0-9]*(?:_[a-z0-9]+)+)$/iu;
const SHELL_WRAPPER_RE = /^(?:\/(?:usr\/)?bin\/)?(?:zsh|bash|sh|dash|fish|pwsh|powershell|cmd(?:\.exe)?)\s+(?:-[a-z]*c|-command|\/c)\b/iu;

/** True when a label looks like an unformatted MCP/wire identifier rather than human prose. */
export function isRawWireIdentifier(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed || /\s/u.test(trimmed)) return false;
  return RAW_WIRE_ID_RE.test(trimmed);
}

/** Strips leading `Created At: ...` / `Completed At: ...` boilerplate from agent tool outputs. */
export function stripAgentOutputBoilerplate(text: string): string {
  let rest = text;
  for (let i = 0; i < 4; i++) {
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

/** Humanizes any raw tool name (GOAT MCP, generic MCP, or snake_case built-in). */
export function humanizeToolName(
  toolName: string | null | undefined,
  options: { readonly input?: unknown; readonly active?: boolean } = {},
): { readonly label: string; readonly kind: "read" | "edit" | "run" } {
  const active = options.active === true;
  const trimmed = (toolName ?? "").trim();
  if (!trimmed) return { label: active ? "Running tool" : "Ran tool", kind: "run" };

  const goatMcp = presentWorkerMcpToolCall({ toolName: trimmed, input: options.input, active });
  if (goatMcp) return goatMcp;

  const lower = trimmed.toLowerCase();
  const known = KNOWN_NATIVE_TOOL_LABELS[lower];
  if (known) {
    return { label: active ? known.active : known.done, kind: known.kind };
  }

  if (!isRawWireIdentifier(trimmed) && !trimmed.includes("__")) {
    return { label: trimmed, kind: "run" };
  }

  return { label: sentenceCaseWords(trimmed), kind: "run" };
}

/** Canonical step key shared with `@goat2/client` `deriveThread.ts` (`toolStep`). */
export function turnItemStepKey(item: Pick<TurnItem, "id" | "runId">): string {
  return item.runId === null ? item.id : `${item.runId}/${item.id}`;
}

/** True when a known `TurnItem` represents a tool/work step shown in the Activity drawer. */
export function isWorkerToolTurnItem(item: TurnItem): boolean {
  if (!isKnownTurnItem(item)) return false;
  return (
    item.type === "command_execution" ||
    item.type === "file_change" ||
    item.type === "web_search" ||
    item.type === "dynamic_tool" ||
    item.type === "subagent"
  );
}

function shortFileName(path: string): string {
  const trimmed = path.trim().replace(/[\\/]+$/u, "");
  if (!trimmed) return path;
  const parts = trimmed.split(/[\\/]/u);
  return parts.length <= 2 ? trimmed : parts.slice(-2).join("/");
}

/** Converts a raw `TurnItem` (running or completed) into a clean, human-readable step row. */
export function presentTurnItemStep(
  item: TurnItem,
  options: { readonly active?: boolean } = {},
): PresentedWorkerStep | null {
  if (!isKnownTurnItem(item)) return null;
  const key = turnItemStepKey(item);
  const active = options.active ?? item.status === "running";

  switch (item.type) {
    case "command_execution": {
      const failed = !active && (item.outputIndicatesFailure === true || (item.exitCode !== undefined && item.exitCode !== 0));
      const rawCommand = item.input?.trim() || item.title?.trim() || "";
      const title = item.title?.trim() ?? "";
      // Prefer a real non-shell title only when it isn't itself a raw shell wrapper.
      if (title && title !== item.input && !SHELL_WRAPPER_RE.test(title) && !isRawWireIdentifier(title)) {
        const prefix = failed ? "Failed" : active ? "Running" : "Ran";
        const alreadyPrefixed = /^(?:ran|running|failed|read|reading|searched|searching|listed|listing)\b/iu.test(title);
        return {
          key,
          label: alreadyPrefixed ? title : `${prefix} ${title}`,
          kind: failed ? "failed" : "run",
          active,
        };
      }
      const presented = presentWorkerCommand(rawCommand, { active, failed });
      return {
        key,
        label: presented.label,
        kind: failed ? "failed" : presented.kind,
        active,
      };
    }
    case "file_change": {
      const target = shortFileName(item.fileName);
      const verb = active ? "Editing" : "Edited";
      const add = item.additions !== undefined ? `+${item.additions}` : undefined;
      const del = item.deletions !== undefined ? `-${item.deletions}` : undefined;
      return {
        key,
        label: `${verb} ${target}`.trim(),
        kind: item.status === "failed" ? "failed" : "edit",
        add,
        del,
        active,
      };
    }
    case "web_search": {
      const query = (item.title?.trim() || (item.patterns ?? []).join(", ").trim());
      const verb = active ? "Searching" : "Searched";
      return {
        key,
        label: query ? `${verb} ${query}` : `${verb} the web`,
        kind: item.status === "failed" ? "failed" : "read",
        active,
      };
    }
    case "dynamic_tool": {
      const failed = !active && item.status === "failed";
      const goatMcp = presentWorkerMcpToolCall({
        toolName: item.toolName,
        input: item.input,
        active,
      });
      const rawSummary = (item.toolSummary ?? item.title ?? "").trim();
      const cleanedSummary = stripAgentOutputBoilerplate(rawSummary).split(/\r?\n/u)[0]?.trim() ?? "";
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
            const presented = presentWorkerCommand(usableSummary, { active, failed });
            return { key, label: presented.label, kind: failed ? "failed" : presented.kind, active };
          }
          const lowerSummary = usableSummary.toLowerCase();
          const lowerName = rawName.toLowerCase();
          const label = lowerSummary.startsWith(lowerName) ? usableSummary : `${rawName} ${usableSummary}`;
          const kind = /^(?:read|reading|searched|searching|explored|listed)$/iu.test(rawName)
            ? "read"
            : /^(?:edited|editing|wrote|writing)$/iu.test(rawName)
              ? "edit"
              : "run";
          return { key, label, kind: failed ? "failed" : kind, active };
        }
        return { key, label: usableSummary, kind: failed ? "failed" : "run", active };
      }

      const humanized = humanizeToolName(item.toolName, { input: item.input, active });
      return { key, label: humanized.label, kind: failed ? "failed" : humanized.kind, active };
    }
    case "subagent": {
      const target = (item.title?.trim() || item.prompt?.trim() || "subagent").split(/\r?\n/u)[0] ?? "subagent";
      const verb = active ? "Running" : "Started";
      return {
        key,
        label: `${verb} ${target}`,
        kind: item.status === "failed" ? "failed" : "run",
        active,
      };
    }
    default:
      return null;
  }
}

/**
 * Fallback presentation for a derived `WorkStep` when its raw `TurnItem` is no longer in memory
 * (e.g. from a truncated or synthetic thread view). Still strips shell wrappers and wire IDs.
 */
export function presentWorkStep(
  step: WorkStep,
  rawItem?: TurnItem | undefined,
  options: { readonly active?: boolean } = {},
): PresentedWorkerStep {
  if (rawItem) {
    const fromRaw = presentTurnItemStep(rawItem, options);
    if (fromRaw) return fromRaw;
  }
  const active = options.active ?? step.status === "running";
  const failed = !active && (step.extra === "failed" || step.status === "failed");

  if (step.verb === "Edited") {
    const m = /^\+(\d+) −(\d+)$/.exec(step.extra ?? "");
    return {
      key: step.key,
      label: `${active ? "Editing" : "Edited"} ${shortFileName(step.detail)}`.trim(),
      kind: failed ? "failed" : "edit",
      add: m ? `+${m[1]}` : undefined,
      del: m ? `-${m[2]}` : undefined,
      active,
    };
  }
  if (step.verb === "Ran" || SHELL_WRAPPER_RE.test(step.detail)) {
    const presented = presentWorkerCommand(step.detail, { active, failed });
    return { key: step.key, label: presented.label, kind: failed ? "failed" : presented.kind, active };
  }
  if (step.verb === "Searched" || step.verb === "Explored" || step.verb === "Read") {
    return {
      key: step.key,
      label: `${step.verb} ${step.detail}`.trim(),
      kind: failed ? "failed" : "read",
      active,
    };
  }
  const humanized = humanizeToolName(step.verb, { active });
  const detail = stripAgentOutputBoilerplate(step.detail).split(/\r?\n/u)[0]?.trim() ?? "";
  const usableDetail =
    detail && !isRawWireIdentifier(detail) && !SHELL_WRAPPER_RE.test(detail) ? detail : "";
  const label =
    usableDetail && usableDetail.toLowerCase() !== humanized.label.toLowerCase()
      ? `${humanized.label} · ${usableDetail}`
      : humanized.label;
  return { key: step.key, label, kind: failed ? "failed" : humanized.kind, active };
}
