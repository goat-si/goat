// Words and marks of a workflow card, shared by its rows and the agent drawer.
import "../../i18n/groups/workflow.ts";
import { workflowStoppedCount, type WorkflowAgentDisplayState, type WorkflowDisplayStatus, type WorkflowPhaseDisplayState, type WorkflowRunView } from "@goat2/client/runtime/state/workflowRun";
import { formatTokens } from "@goat2/client/runtime/shared/formatTokens";
import type { WorkflowAgentCounts } from "@goat2/contracts-rs";
import { formatDuration } from "@goat2/client/orchestration-timing";
import { localizeDurationText } from "../../durationText.ts";
import { webT, type WebLocale, type WebTranslationKey } from "../../i18n/index.ts";

export type WorkflowMark = WorkflowDisplayStatus | WorkflowAgentDisplayState | WorkflowPhaseDisplayState;

const MARK_KEYS: Readonly<Record<WorkflowMark, WebTranslationKey>> = {
  queued: "workflow.status.queued",
  running: "workflow.status.running",
  waiting: "workflow.status.waiting",
  completed: "workflow.status.completed",
  failed: "workflow.status.failed",
  interrupted: "workflow.status.interrupted",
  stopped: "workflow.status.stopped",
  unknown: "workflow.status.unknown",
};

export const workflowMarkText = (mark: WorkflowMark, locale: WebLocale): string => webT(MARK_KEYS[mark], undefined, locale);

export const workflowDurationText = (ms: number, locale: WebLocale): string => localizeDurationText(formatDuration(ms), locale);

export interface WorkflowMetaPart {
  readonly key: string;
  readonly text: string;
  readonly danger?: boolean;
}

/** "3 running", "4 done", "1 failed": only what is there, and only a failure in the danger colour. */
export function workflowCountParts(counts: WorkflowAgentCounts, locale: WebLocale): WorkflowMetaPart[] {
  const parts: WorkflowMetaPart[] = [];
  const add = (key: string, name: WebTranslationKey, count: number, danger = false) => {
    if (count > 0) parts.push({ key, text: webT(name, { count }, locale), ...(danger ? { danger } : {}) });
  };
  add("running", "workflow.count.running", counts.running);
  add("done", "workflow.count.done", counts.completed);
  add("failed", "workflow.count.failed", counts.failed, true);
  add("queued", "workflow.count.queued", counts.queued);
  add("stopped", "workflow.count.stopped", workflowStoppedCount(counts));
  return parts;
}

/** The line under a workflow's name. `resumesAt` is the local time its usage limit ends. */
export function workflowMetaParts(run: WorkflowRunView, resumesAt: string | null, locale: WebLocale): WorkflowMetaPart[] {
  const parts: WorkflowMetaPart[] = [];
  if (run.isActive && run.phaseCount > 1 && run.currentPhase) {
    parts.push({ key: "phase", text: webT("workflow.phaseOf", { position: run.currentPhase.position, count: run.phaseCount }, locale) });
  }
  parts.push(...workflowCountParts(run.counts, locale));
  if (run.tokens !== null && run.tokens > 0) parts.push({ key: "tokens", text: webT("workflow.tokens", { count: formatTokens(run.tokens) }, locale) });
  if (resumesAt !== null) parts.push({ key: "resumes", text: webT("workflow.resumesAt", { time: resumesAt }, locale) });
  return parts;
}

/** What the engine was asked to run, when that is the script itself and not only its name. */
export function workflowScriptText(prompt: string): string | null {
  const text = prompt.trim();
  return text.includes("\n") ? text : null;
}
