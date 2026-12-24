// GOAT 2 seam bridge for humanizing worker/subagent tool calls and shell commands using v1's
// canonical GOAT MCP presentation (including Universal Code Mode) and shell command unwrapper.
import { commandDisplayText } from "@goat2/client/work-log";
import { resolveGoatMcpItemCall } from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/workerSteps.ts";

export interface PresentedWorkerToolCall {
  readonly label: string;
  readonly kind: "read" | "edit" | "run";
}

function shortPath(path: string): string {
  const trimmed = path.trim().replace(/^['"]|['"]$/gu, "").replace(/[\\/]+$/u, "");
  if (!trimmed) return path;
  const parts = trimmed.split(/[\\/]/u);
  if (parts.length <= 2) return trimmed;
  return parts.slice(-2).join("/");
}

/**
 * Strips leading `cd <dir> && ` prefixes (and repeated chains) after shell-wrapper removal
 * so worker steps show the meaningful command rather than workspace navigation boilerplate.
 */
function stripLeadingCd(command: string): string {
  let current = command.trim();
  for (let i = 0; i < 3; i += 1) {
    const match = /^cd\s+(?:"[^"]*"|'[^']*'|\S+)\s*(?:&&|;)\s*(.+)$/su.exec(current);
    if (!match?.[1]) break;
    current = match[1].trim();
  }
  return current;
}

/**
 * Classifies simple single-stage inspection commands (`cat`, `rg`, `grep`, `ls`) into quiet
 * read-style labels matching the main timeline; compound pipelines keep the unwrapped command.
 */
function classifySimpleReadCommand(
  command: string,
  active: boolean,
  locale: WebLocale | undefined,
): PresentedWorkerToolCall | null {
  // Skip compound commands with pipes, chaining, or redirection.
  if (/[|;&<>]/u.test(command)) return null;
  const catMatch = /^(?:cat|head|tail|bat)\s+(?:-\S+\s+)*([^\s-]\S*)$/u.exec(command);
  if (catMatch?.[1]) {
    return { label: webT(active ? "workerSteps.readNamed.active" : "workerSteps.readNamed.done", { target: shortPath(catMatch[1]) }, locale), kind: "read" };
  }
  const searchMatch = /^(?:rg|grep|ag)\s+(?:-[^\s]+\s+)*(?:"([^"]+)"|'([^']+)'|([^\s-]\S*))/u.exec(command);
  if (searchMatch) {
    const pattern = searchMatch[1] ?? searchMatch[2] ?? searchMatch[3] ?? "";
    if (pattern) {
      return {
        label: webT(
          active ? "workerSteps.searchNamed.active" : "workerSteps.searchNamed.done",
          { target: pattern.length > 40 ? `${pattern.slice(0, 37)}…` : pattern },
          locale,
        ),
        kind: "read",
      };
    }
  }
  const listMatch = /^(?:ls|tree)\s*(?:-\S+\s*)*([^\s-]\S*)?$/u.exec(command);
  if (listMatch) {
    const label = listMatch[1]
      ? webT(active ? "workerSteps.listNamed.active" : "workerSteps.listNamed.done", { target: shortPath(listMatch[1]) }, locale)
      : webT(active ? "workerSteps.listFiles.active" : "workerSteps.listFiles.done", undefined, locale);
    return { label, kind: "read" };
  }
  return null;
}

/**
 * The catalog key of a registered GOAT tool's step, from the tool table's English action and detail
 * (["Read", …, "a GOAT thread"] is workerSteps.goat.read-a-goat-thread.active / .done).
 */
export function goatToolStepKey(labels: readonly [string, string, string, string], active: boolean): WebTranslationKey {
  const slug = `${labels[0]} ${labels[3]}`.toLowerCase().replace(/[^a-z0-9]+/gu, "-");
  return `workerSteps.goat.${slug}.${active ? "active" : "done"}` as WebTranslationKey;
}

/**
 * Resolves a GOAT MCP tool call (including `goat-direct.goat_call { path, args }`, `goat_run`,
 * `goat_screen_run`, etc.) to a clean human-readable label. Returns null for non-GOAT tools.
 */
export function presentWorkerMcpToolCall(input: {
  readonly toolName: string | null | undefined;
  readonly input?: unknown;
  readonly active: boolean;
  readonly locale?: WebLocale | undefined;
}): PresentedWorkerToolCall | null {
  if (!input.toolName) return null;
  const resolved = resolveGoatMcpItemCall({ toolName: input.toolName, input: input.input });
  const def = resolved.definition;
  if (!def) return null;
  const label = webT(goatToolStepKey(def.labels, input.active), undefined, input.locale);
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

/**
 * Formats a shell command into a clean single-line human-readable step, unwrapping `/bin/zsh -lc`,
 * `bash -lc`, and leading `cd ... &&` boilerplate, and classifying simple read/list/search commands.
 */
export function presentWorkerCommand(
  command: string,
  options: { readonly active: boolean; readonly failed?: boolean | undefined; readonly locale?: WebLocale | undefined },
): PresentedWorkerToolCall {
  const trimmed = command.trim();
  if (!trimmed) {
    return {
      label: webT(
        options.failed ? "workerSteps.commandFailed" : options.active ? "workerSteps.runCommand.active" : "workerSteps.runCommand.done",
        undefined,
        options.locale,
      ),
      kind: "run",
    };
  }
  const unwrapped = stripLeadingCd(commandDisplayText(trimmed).replace(/\s+/gu, " ").trim());
  if (!options.failed) {
    const readStep = classifySimpleReadCommand(unwrapped, options.active, options.locale);
    if (readStep) return readStep;
  }
  return { label: runNamedLabel(unwrapped || trimmed, options), kind: "run" };
}

/** "Ran <command>" for a command or a named action, in its state. */
export function runNamedLabel(
  target: string,
  options: { readonly active: boolean; readonly failed?: boolean | undefined; readonly locale?: WebLocale | undefined },
): string {
  return webT(
    options.failed ? "workerSteps.runNamed.failed" : options.active ? "workerSteps.runNamed.active" : "workerSteps.runNamed.done",
    { target },
    options.locale,
  );
}

// WorkerPanel uses the same phase projection as the native task sheet.
export {
  generalElapsed,
  generalStepName,
  generalWorkCopy,
  projectGeneralWork,
  type GeneralState,
} from "@goat2/shared/generalWorkTimeline";
