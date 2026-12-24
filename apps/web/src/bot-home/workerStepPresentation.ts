// Pure presentation helpers for Bot Worker Activity Drawer (`WorkerPanel`) and native subagent
// transcripts (`AgentTranscript`): converts raw MCP wire IDs (`goat-direct.goat_call`, `mcp__*`),
// snake_case built-ins (`read_file`, `run_command`), and shell wrappers (`/bin/zsh -lc "cd ... && ..."`)
// into concise, human-readable single-line labels.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { presentWorkerCommand, presentWorkerMcpToolCall, runNamedLabel } from "../botHome/workerStepTools.ts";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/workerSteps.ts";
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

const TOOL_STEP_KEYS = {
  readFile: { active: "workerSteps.readFile.active", done: "workerSteps.readFile.done" },
  inspectOutline: { active: "workerSteps.inspectOutline.active", done: "workerSteps.inspectOutline.done" },
  inspectItem: { active: "workerSteps.inspectItem.active", done: "workerSteps.inspectItem.done" },
  listFolder: { active: "workerSteps.listFolder.active", done: "workerSteps.listFolder.done" },
  findFiles: { active: "workerSteps.findFiles.active", done: "workerSteps.findFiles.done" },
  searchFiles: { active: "workerSteps.searchFiles.active", done: "workerSteps.searchFiles.done" },
  searchWeb: { active: "workerSteps.searchWeb.active", done: "workerSteps.searchWeb.done" },
  readPage: { active: "workerSteps.readPage.active", done: "workerSteps.readPage.done" },
  editFile: { active: "workerSteps.editFile.active", done: "workerSteps.editFile.done" },
  writeFile: { active: "workerSteps.writeFile.active", done: "workerSteps.writeFile.done" },
  runCommand: { active: "workerSteps.runCommand.active", done: "workerSteps.runCommand.done" },
  checkCommand: { active: "workerSteps.checkCommand.active", done: "workerSteps.checkCommand.done" },
  sendInput: { active: "workerSteps.sendInput.active", done: "workerSteps.sendInput.done" },
  startSubagent: { active: "workerSteps.startSubagent.active", done: "workerSteps.startSubagent.done" },
  defineSubagent: { active: "workerSteps.defineSubagent.active", done: "workerSteps.defineSubagent.done" },
  sendMessage: { active: "workerSteps.sendMessage.active", done: "workerSteps.sendMessage.done" },
  updateChecklist: { active: "workerSteps.updateChecklist.active", done: "workerSteps.updateChecklist.done" },
  askQuestion: { active: "workerSteps.askQuestion.active", done: "workerSteps.askQuestion.done" },
  callTool: { active: "workerSteps.callTool.active", done: "workerSteps.callTool.done" },
  listResources: { active: "workerSteps.listResources.active", done: "workerSteps.listResources.done" },
  readResource: { active: "workerSteps.readResource.active", done: "workerSteps.readResource.done" },
  runTool: { active: "workerSteps.runTool.active", done: "workerSteps.runTool.done" },
} as const satisfies Readonly<Record<string, { readonly active: WebTranslationKey; readonly done: WebTranslationKey }>>;

const KNOWN_NATIVE_TOOLS: Readonly<Record<string, { readonly step: keyof typeof TOOL_STEP_KEYS; readonly kind: "read" | "edit" | "run" }>> = {
  read_file: { step: "readFile", kind: "read" },
  view_file: { step: "readFile", kind: "read" },
  view_file_outline: { step: "inspectOutline", kind: "read" },
  view_code_item: { step: "inspectItem", kind: "read" },
  list_dir: { step: "listFolder", kind: "read" },
  find_by_name: { step: "findFiles", kind: "read" },
  grep_search: { step: "searchFiles", kind: "read" },
  search_web: { step: "searchWeb", kind: "read" },
  read_url_content: { step: "readPage", kind: "read" },
  edit_file: { step: "editFile", kind: "edit" },
  replace_file_content: { step: "editFile", kind: "edit" },
  multi_replace_file_content: { step: "editFile", kind: "edit" },
  write_file: { step: "writeFile", kind: "edit" },
  write_to_file: { step: "writeFile", kind: "edit" },
  run_command: { step: "runCommand", kind: "run" },
  command_status: { step: "checkCommand", kind: "read" },
  send_command_input: { step: "sendInput", kind: "run" },
  invoke_subagent: { step: "startSubagent", kind: "run" },
  start_subagent: { step: "startSubagent", kind: "run" },
  define_subagent: { step: "defineSubagent", kind: "run" },
  send_message: { step: "sendMessage", kind: "run" },
  update_steps: { step: "updateChecklist", kind: "run" },
  ask_question: { step: "askQuestion", kind: "run" },
  call_mcp_tool: { step: "callTool", kind: "run" },
  list_resources: { step: "listResources", kind: "read" },
  read_resource: { step: "readResource", kind: "read" },
};

// Names the work log itself gives a step (deriveThread.ts), which are no tool's name.
const WORK_LOG_LABEL_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  Tool: "workerSteps.tool",
  Started: "workerSteps.started",
};

// Providers that name a tool by what it did ("Read", "Searched") put its target in the summary.
const TOOL_VERB_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  Read: "workerSteps.readNamed.done",
  Reading: "workerSteps.readNamed.active",
  Searched: "workerSteps.searchNamed.done",
  Searching: "workerSteps.searchNamed.active",
  Explored: "workerSteps.exploreNamed.done",
  Listed: "workerSteps.listNamed.done",
  Edited: "workerSteps.editNamed.done",
  Editing: "workerSteps.editNamed.active",
  Wrote: "workerSteps.writeNamed.done",
  Writing: "workerSteps.writeNamed.active",
};

/** "<verb> <target>" as one phrase; a name that is no known verb stays as the provider wrote it. */
function toolVerbLabel(verb: string, target: string, locale: WebLocale | undefined): string {
  const key = Object.hasOwn(TOOL_VERB_KEYS, verb) ? TOOL_VERB_KEYS[verb] : undefined;
  return key === undefined || !target ? `${verb} ${target}`.trim() : webT(key, { target }, locale);
}

/** The first line of a tool's summary, with the host's fixed title for an unnamed screen cell translated. */
function summaryText(text: string, locale: WebLocale | undefined): string {
  return text === "Screen tool" ? webT("workerSteps.screen.tool", undefined, locale) : text;
}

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

function sentenceCaseWords(raw: string, locale: WebLocale | undefined): string {
  const cleaned = raw
    .replace(/^mcp__.+?__/iu, "")
    .replace(/^(?:goat[-_]direct|goatdirect|goat|t3[-_]?code)[.:/_-]/iu, "")
    .replace(/^[a-z0-9_-]+[.:/]/iu, "")
    .replace(/([a-z0-9])([A-Z])/gu, "$1 $2")
    .replace(/[_-]+/gu, " ")
    .replace(/\s+/gu, " ")
    .trim();
  if (!cleaned) return webT("workerSteps.tool", undefined, locale);
  return cleaned.charAt(0).toUpperCase() + cleaned.slice(1).toLowerCase();
}

/** Humanizes any raw tool name (GOAT MCP, generic MCP, or snake_case built-in). */
export function humanizeToolName(
  toolName: string | null | undefined,
  options: { readonly input?: unknown; readonly active?: boolean; readonly locale?: WebLocale | undefined } = {},
): { readonly label: string; readonly kind: "read" | "edit" | "run" } {
  const active = options.active === true;
  const { locale } = options;
  const stepLabel = (step: keyof typeof TOOL_STEP_KEYS) =>
    webT(active ? TOOL_STEP_KEYS[step].active : TOOL_STEP_KEYS[step].done, undefined, locale);
  const trimmed = (toolName ?? "").trim();
  if (!trimmed) return { label: stepLabel("runTool"), kind: "run" };

  const goatMcp = presentWorkerMcpToolCall({ toolName: trimmed, input: options.input, active, locale });
  if (goatMcp) return goatMcp;

  const lower = trimmed.toLowerCase();
  const known = KNOWN_NATIVE_TOOLS[lower];
  if (known) {
    return { label: stepLabel(known.step), kind: known.kind };
  }

  const workLogKey = Object.hasOwn(WORK_LOG_LABEL_KEYS, trimmed) ? WORK_LOG_LABEL_KEYS[trimmed] : undefined;
  if (workLogKey) return { label: webT(workLogKey, undefined, locale), kind: "run" };

  if (!isRawWireIdentifier(trimmed) && !trimmed.includes("__")) {
    return { label: trimmed, kind: "run" };
  }

  return { label: sentenceCaseWords(trimmed, locale), kind: "run" };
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
  options: { readonly active?: boolean; readonly locale?: WebLocale | undefined } = {},
): PresentedWorkerStep | null {
  if (!isKnownTurnItem(item)) return null;
  const key = turnItemStepKey(item);
  const active = options.active ?? item.status === "running";
  const { locale } = options;

  switch (item.type) {
    case "command_execution": {
      const failed = !active && (item.outputIndicatesFailure === true || (item.exitCode !== undefined && item.exitCode !== 0));
      const rawCommand = item.input?.trim() || item.title?.trim() || "";
      const title = item.title?.trim() ?? "";
      // Prefer a real non-shell title only when it isn't itself a raw shell wrapper.
      if (title && title !== item.input && !SHELL_WRAPPER_RE.test(title) && !isRawWireIdentifier(title)) {
        const alreadyPrefixed = /^(?:ran|running|failed|read|reading|searched|searching|listed|listing)\b/iu.test(title);
        return {
          key,
          label: alreadyPrefixed ? title : runNamedLabel(title, { active, failed, locale }),
          kind: failed ? "failed" : "run",
          active,
        };
      }
      const presented = presentWorkerCommand(rawCommand, { active, failed, locale });
      return {
        key,
        label: presented.label,
        kind: failed ? "failed" : presented.kind,
        active,
      };
    }
    case "file_change": {
      const target = shortFileName(item.fileName);
      const add = item.additions !== undefined ? `+${item.additions}` : undefined;
      const del = item.deletions !== undefined ? `-${item.deletions}` : undefined;
      return {
        key,
        label: webT(active ? "workerSteps.editNamed.active" : "workerSteps.editNamed.done", { target }, locale).trim(),
        kind: item.status === "failed" ? "failed" : "edit",
        add,
        del,
        active,
      };
    }
    case "web_search": {
      const query = (item.title?.trim() || (item.patterns ?? []).join(", ").trim());
      return {
        key,
        label: query
          ? webT(active ? "workerSteps.searchNamed.active" : "workerSteps.searchNamed.done", { target: query }, locale)
          : webT(active ? "workerSteps.searchWeb.active" : "workerSteps.searchWeb.done", undefined, locale),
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
        locale,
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
        const englishLabel = presentWorkerMcpToolCall({ toolName: item.toolName, input: item.input, active, locale: "en" })?.label;
        const label =
          usableSummary && usableSummary.toLowerCase() !== englishLabel?.toLowerCase()
            ? `${goatMcp.label} · ${summaryText(usableSummary, locale)}`
            : goatMcp.label;
        return { key, label, kind: failed ? "failed" : goatMcp.kind, active };
      }

      if (usableSummary) {
        const rawName = (item.toolName ?? "").trim();
        if (rawName && !isRawWireIdentifier(rawName)) {
          if (/^(?:ran|run|running)$/iu.test(rawName)) {
            const presented = presentWorkerCommand(usableSummary, { active, failed, locale });
            return { key, label: presented.label, kind: failed ? "failed" : presented.kind, active };
          }
          const lowerSummary = usableSummary.toLowerCase();
          const lowerName = rawName.toLowerCase();
          const label = lowerSummary.startsWith(lowerName) ? usableSummary : toolVerbLabel(rawName, usableSummary, locale);
          const kind = /^(?:read|reading|searched|searching|explored|listed)$/iu.test(rawName)
            ? "read"
            : /^(?:edited|editing|wrote|writing)$/iu.test(rawName)
              ? "edit"
              : "run";
          return { key, label, kind: failed ? "failed" : kind, active };
        }
        return { key, label: summaryText(usableSummary, locale), kind: failed ? "failed" : "run", active };
      }

      const humanized = humanizeToolName(item.toolName, { input: item.input, active, locale });
      return { key, label: humanized.label, kind: failed ? "failed" : humanized.kind, active };
    }
    case "subagent": {
      const target = (item.title?.trim() || item.prompt?.trim() || "").split(/\r?\n/u)[0] ?? "";
      return {
        key,
        label: target
          ? webT(active ? "workerSteps.subagentNamed.active" : "workerSteps.subagentNamed.done", { target }, locale)
          : webT(active ? "workerSteps.runSubagent.active" : "workerSteps.startSubagent.done", undefined, locale),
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
  options: { readonly active?: boolean; readonly locale?: WebLocale | undefined } = {},
): PresentedWorkerStep {
  if (rawItem) {
    const fromRaw = presentTurnItemStep(rawItem, options);
    if (fromRaw) return fromRaw;
  }
  const active = options.active ?? step.status === "running";
  const { locale } = options;
  const failed = !active && (step.extra === "failed" || step.status === "failed");

  if (step.verb === "Edited") {
    const m = /^\+(\d+) −(\d+)$/.exec(step.extra ?? "");
    return {
      key: step.key,
      label: webT(
        active ? "workerSteps.editNamed.active" : "workerSteps.editNamed.done",
        { target: shortFileName(step.detail) },
        locale,
      ).trim(),
      kind: failed ? "failed" : "edit",
      add: m ? `+${m[1]}` : undefined,
      del: m ? `-${m[2]}` : undefined,
      active,
    };
  }
  if (step.verb === "Ran" || SHELL_WRAPPER_RE.test(step.detail)) {
    const presented = presentWorkerCommand(step.detail, { active, failed, locale });
    return { key: step.key, label: presented.label, kind: failed ? "failed" : presented.kind, active };
  }
  if (step.verb === "Searched" || step.verb === "Explored" || step.verb === "Read") {
    return {
      key: step.key,
      label: step.verb === "Searched" && !step.detail ? webT("workerSteps.searched", undefined, locale) : toolVerbLabel(step.verb, step.detail, locale),
      kind: failed ? "failed" : "read",
      active,
    };
  }
  const humanized = humanizeToolName(step.verb, { active, locale });
  const detail = stripAgentOutputBoilerplate(step.detail).split(/\r?\n/u)[0]?.trim() ?? "";
  const usableDetail =
    detail && !isRawWireIdentifier(detail) && !SHELL_WRAPPER_RE.test(detail) ? detail : "";
  const label =
    usableDetail && usableDetail.toLowerCase() !== humanizeToolName(step.verb, { active, locale: "en" }).label.toLowerCase()
      ? `${humanized.label} · ${summaryText(usableDetail, locale)}`
      : humanized.label;
  return { key: step.key, label, kind: failed ? "failed" : humanized.kind, active };
}
