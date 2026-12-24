import { type OrchestrationV2TurnItem } from "@goat2/contracts";
import { providerErrorPresentation } from "../../session-logic";
import {
  CheckIcon,
  CircleAlertIcon,
  GitForkIcon,
  type IconComponent,
  MinusIcon,
  SquareIcon,
  WrenchIcon,
  ZapIcon,
} from "~/components/solar";
import * as DateTime from "effect/DateTime";
import "../../i18n/groups/threadView.ts";
import { webT, type WebLocale } from "../../i18n/index.ts";
import { localizeWorkLabel } from "../../i18n/workLabels.ts";

type V2EventTone = "muted" | "warning" | "danger" | "success";

export function v2EventPresentation(item: OrchestrationV2TurnItem, locale?: WebLocale): {
  readonly label: string;
  readonly detail: string | null;
  readonly tone: V2EventTone;
  readonly icon: IconComponent;
} {
  switch (item.type) {
    case "error": {
      const presentation = providerErrorPresentation(item);
      return {
        detail: presentation.detail,
        label: localizeWorkLabel(presentation.label, locale),
        tone:
          item.status === "completed"
            ? "success"
            : item.status === "running" || item.failure.class === "usage_limit"
              ? "warning"
              : "danger",
        icon: CircleAlertIcon,
      };
    }
    case "run_interrupt_request":
      return {
        label: webT("chat.interruptRequested", undefined, locale),
        detail: item.message == null ? null : localizeWorkLabel(item.message, locale),
        tone: "muted",
        icon: SquareIcon,
      };
    case "run_interrupt_result":
      return {
        label: webT("chat.runInterrupted", undefined, locale),
        detail: item.message == null ? null : localizeWorkLabel(item.message, locale),
        tone: "muted",
        icon: SquareIcon,
      };
    case "handoff":
      return {
        label: webT("chat.handoff", undefined, locale),
        detail:
          item.summary ??
          `${item.fromProviderInstanceIds.join(", ")} → ${item.toProviderInstanceId}`,
        tone: item.status === "failed" ? "danger" : "muted",
        icon: ZapIcon,
      };
    case "fork":
      return {
        label: webT("chat.conversationFork", undefined, locale),
        detail: webT("threadView.continuesIn", { thread: item.targetThreadId }, locale),
        tone: "muted",
        icon: GitForkIcon,
      };
    case "compaction": {
      const tokenSummary =
        item.beforeTokenCount === undefined && item.afterTokenCount === undefined
          ? null
          : webT("threadView.tokensChanged", { before: item.beforeTokenCount ?? "?", after: item.afterTokenCount ?? "?" }, locale);
      return {
        label: webT("chat.contextCompacted", undefined, locale),
        detail: item.summary ?? tokenSummary,
        tone: item.status === "failed" ? "danger" : "muted",
        icon: MinusIcon,
      };
    }
    case "todo_list": {
      const steps = item.steps.map((step) => `${step.status}: ${step.text}`).join("\n");
      return {
        label: webT("threadView.planUpdated", undefined, locale),
        detail: [item.explanation, steps].filter(Boolean).join("\n\n") || null,
        tone: item.status === "failed" ? "danger" : "success",
        icon: CheckIcon,
      };
    }
    default:
      return {
        label: item.title?.trim() || item.type.replaceAll("_", " "),
        detail: null,
        tone: item.status === "failed" ? "danger" : "muted",
        icon: WrenchIcon,
      };
  }
}

export function subagentGroupTiming(
  agents: ReadonlyArray<{
    status: OrchestrationV2TurnItem["status"];
    startedAt: DateTime.Utc | null;
    completedAt: DateTime.Utc | null;
  }>,
) {
  let startMs: number | null = null;
  let endMs: number | null = null;
  let endUnknown = false;
  for (const agent of agents) {
    if (agent.startedAt) {
      const ms = DateTime.toEpochMillis(agent.startedAt);
      startMs = startMs === null ? ms : Math.min(startMs, ms);
    }
    if (agent.completedAt) {
      const ms = DateTime.toEpochMillis(agent.completedAt);
      endMs = endMs === null ? ms : Math.max(endMs, ms);
    } else {
      endUnknown = true;
    }
  }
  const live = agents.some(
    ({ status }) => status === "pending" || status === "running" || status === "waiting",
  );
  return {
    status: live ? ("running" as const) : ("completed" as const),
    startedAt: startMs === null ? null : new Date(startMs).toISOString(),
    completedAt: live || endUnknown || endMs === null ? null : new Date(endMs).toISOString(),
  };
}
