// The thread states the shared client words in finished English (@goat2/client runtime/state/threadExecution), built
// here from the same data in the interface language. threadStateText.test.ts holds the English to the shared text.
import {
  formatProviderSubagentStatus,
  presentPendingBackgroundWork,
  presentProviderGoal,
  type ProviderSubagentStatus,
} from "@goat2/client/runtime/state/threadExecution";
import { IDLE_COMPACTING_LABELS, IDLE_COMPACTION_TITLES } from "@goat2/client/runtime/userMessage";
import type {
  OrchestrationV2PendingBackgroundTask,
  OrchestrationV2ProviderGoal,
  OrchestrationV2TurnItemStatus,
} from "@goat2/contracts";

import { localizeDurationText } from "../durationText.ts";
import "../i18n/groups/threadView.ts";
import { getWebLocale, webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { localizeWorkLabel } from "../i18n/workLabels.ts";

const GOAL_TITLE_KEYS = {
  active: "threadView.goalActive",
  paused: "sideChat.parentGoalPaused",
  blocked: "threadView.goalBlocked",
  usage_limited: "threadView.goalUsageLimited",
  budget_limited: "threadView.goalBudgetLimited",
  complete: "threadView.goalComplete",
} as const satisfies Record<OrchestrationV2ProviderGoal["status"], WebTranslationKey>;

/** presentProviderGoal's title and its "12k / 50k tokens · 3m 0s · 2 checks" line. */
export function goalText(
  goal: OrchestrationV2ProviderGoal,
  working: boolean,
  locale: WebLocale = getWebLocale(),
): { readonly title: string; readonly usage: string | null } {
  const { usage } = presentProviderGoal(goal, working);
  return {
    title: webT(goal.status === "active" && !working ? "threadView.goalSet" : GOAL_TITLE_KEYS[goal.status], undefined, locale),
    usage:
      usage === null
        ? null
        : usage
            .split(" · ")
            .map((part) => {
              const [, tokens] = /^(.+) tokens$/.exec(part) ?? [];
              if (tokens !== undefined) return webT("threadView.goalTokens", { count: tokens }, locale);
              const [, checks] = /^(\d+) checks?$/.exec(part) ?? [];
              if (checks !== undefined) {
                return webT(checks === "1" ? "threadView.goalChecksOne" : "threadView.goalChecksOther", { count: checks }, locale);
              }
              return localizeDurationText(part, locale);
            })
            .join(" · "),
  };
}

const WORK_COUNT_KEYS = {
  subagent: ["threadView.workSubagentOne", "threadView.workSubagentOther"],
  command: ["threadView.workCommandOne", "threadView.workCommandOther"],
  monitor: ["threadView.workMonitorOne", "threadView.workMonitorOther"],
  background_task: ["threadView.workTaskOne", "threadView.workTaskOther"],
  workflow: ["threadView.workTaskOne", "threadView.workTaskOther"],
} as const satisfies Record<OrchestrationV2PendingBackgroundTask["kind"], readonly [WebTranslationKey, WebTranslationKey]>;

const WORK_NOUNS = {
  subagent: ["subagent", "threadView.workSubagent"],
  command: ["command", "threadView.workCommand"],
  monitor: ["monitor", "threadView.workMonitor"],
  background_task: ["background task", "threadView.workTask"],
  workflow: ["workflow", "threadView.workTask"],
} as const satisfies Record<OrchestrationV2PendingBackgroundTask["kind"], readonly [string, WebTranslationKey]>;

const WORK_SINGLE_KEYS = {
  subagent: ["threadView.workWaitingSubagent", "threadView.workRunningSubagent"],
  command: ["threadView.workWaitingCommand", "threadView.workRunningCommand"],
  monitor: ["threadView.workWaitingMonitor", "threadView.workRunningMonitor"],
  background_task: ["threadView.workWaitingTask", "threadView.workRunningTask"],
  workflow: ["threadView.workWaitingTask", "threadView.workRunningTask"],
} as const satisfies Record<OrchestrationV2PendingBackgroundTask["kind"], readonly [WebTranslationKey, WebTranslationKey]>;

type PendingWork = NonNullable<ReturnType<typeof presentPendingBackgroundWork>>;

/** presentPendingBackgroundWork, its title and the names it gives work without a description worded here. */
export function pendingWorkText(
  tasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>,
  locale: WebLocale = getWebLocale(),
): PendingWork | null {
  const shared = presentPendingBackgroundWork(tasks);
  if (shared === null) return null;
  const { waiting } = shared;
  const items = shared.items.map((item) => {
    const [noun, key] = WORK_NOUNS[item.kind];
    return item.label === noun ? { ...item, label: webT(key, undefined, locale) } : item;
  });
  const [only] = shared.items;
  if (shared.items.length === 1 && only !== undefined) {
    const named = only.label !== WORK_NOUNS[only.kind][0];
    const title = named
      ? webT(waiting ? "ux.runtime.waitingTitle" : "threadView.workRunningTitle", { title: only.label }, locale)
      : webT(WORK_SINGLE_KEYS[only.kind][waiting ? 0 : 1], undefined, locale);
    return { title, items, waiting };
  }
  const counts = new Map<PendingWork["items"][number]["kind"], number>();
  for (const { kind } of shared.items) counts.set(kind, (counts.get(kind) ?? 0) + 1);
  const groups = Array.from(counts, ([kind, count]) => webT(WORK_COUNT_KEYS[kind][count === 1 ? 0 : 1], { count }, locale));
  // English keeps the shared text's "a, b and c", which has no comma before "and".
  const list = new Intl.ListFormat(locale === "en" ? "en-GB" : locale, { type: "conjunction" }).format(groups);
  return { title: webT(waiting ? "threadView.workWaitingOn" : "threadView.workRunningOn", { list }, locale), items, waiting };
}

const SUBAGENT_STATUS_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  Starting: "sideChat.parentStarting",
  Idle: "agents.row.status.idle",
  Working: "agents.status.working",
  Waiting: "agents.row.status.waiting",
  Completed: "agents.row.status.completed",
  Interrupted: "agents.row.status.interrupted",
  Failed: "agents.status.failed",
  Cancelled: "threadView.cancelled",
};

/** formatProviderSubagentStatus: "Working 12s", "Completed in 1m 4s". */
export function subagentStatusText(
  status: ProviderSubagentStatus | null,
  nowMs: number,
  locale: WebLocale = getWebLocale(),
): string {
  const text = formatProviderSubagentStatus(status, nowMs);
  const [, word = text, into, elapsed] = /^(\w+)(?: (in ))?(?: ?(\d.*))?$/.exec(text) ?? [];
  const key = SUBAGENT_STATUS_KEYS[word];
  if (key === undefined) return text;
  const label = webT(key, undefined, locale);
  if (elapsed === undefined) return label;
  return webT(
    into === undefined ? "threadView.statusElapsed" : "threadView.statusTook",
    { status: label, time: localizeDurationText(elapsed, locale) },
    locale,
  );
}

const COMPACTION_KEYS: ReadonlyMap<string, WebTranslationKey> = new Map([
  [IDLE_COMPACTING_LABELS.beforeCacheExpires, "threadView.compactingBeforeExpiry"],
  [IDLE_COMPACTING_LABELS.onReturn, "threadView.compacting"],
  [IDLE_COMPACTION_TITLES.beforeCacheExpires, "threadView.compactedBeforeExpiry"],
  [IDLE_COMPACTION_TITLES.onReturn, "threadView.compactedBeforeSending"],
  ["Context compaction", "threadView.compaction"],
]);

/** A compaction row's title or label (timeline/messages-timeline/deriveRows.ts keeps the shared English). */
export function compactionText(text: string, locale: WebLocale = getWebLocale()): string {
  const key = COMPACTION_KEYS.get(text);
  if (key !== undefined) return webT(key, undefined, locale);
  const [, age] = /^Context compacted after (.+) idle$/.exec(text) ?? [];
  if (age !== undefined) return webT("threadView.compactedIdle", { age: localizeDurationText(age, locale) }, locale);
  return localizeWorkLabel(text, locale);
}

const AGENT_COUNT_KEYS = [
  ["threadView.countWorking", ["pending", "running", "waiting"]],
  ["threadView.countDone", ["completed"]],
  ["threadView.countFailed", ["failed"]],
  ["threadView.countStopped", ["interrupted", "cancelled"]],
  ["threadView.countIdle", ["idle"]],
] as const satisfies ReadonlyArray<readonly [WebTranslationKey, ReadonlyArray<OrchestrationV2TurnItemStatus>]>;

/** summarizeSubagentStatuses: "2 working · 1 done". */
export function subagentCountsText(
  statuses: ReadonlyArray<OrchestrationV2TurnItemStatus>,
  locale: WebLocale = getWebLocale(),
): string {
  return AGENT_COUNT_KEYS.flatMap(([key, group]) => {
    const count = statuses.filter((status) => (group as ReadonlyArray<string>).includes(status)).length;
    return count === 0 ? [] : [webT(key, { count }, locale)];
  }).join(" · ");
}
