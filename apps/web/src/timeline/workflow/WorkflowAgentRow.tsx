import type { WorkflowAgentView } from "@goat2/client/runtime/state/workflowRun";
import { formatTokens } from "@goat2/client/runtime/shared/formatTokens";
import { ChevronRightIcon } from "~/components/solar";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { ElapsedDuration } from "../../components/chat/ElapsedDuration.tsx";
import { workflowDurationText, workflowMarkText } from "./workflowPresentation.ts";
import { WorkflowStatusGlyph } from "./WorkflowStatusGlyph.tsx";

/** One agent of a workflow: what it is, what it does now, and what it used. Opens its detail. */
export function WorkflowAgentRow({ agent, startedAt, onOpen }: {
  readonly agent: WorkflowAgentView;
  /** When it began, while it runs. */
  readonly startedAt: string | null;
  readonly onOpen: (agent: WorkflowAgentView) => void;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const status = workflowMarkText(agent.state, locale);
  const failed = agent.state === "failed";
  const now = failed ? (agent.error ?? t("workflow.failedNoReason")) : (agent.lastToolSummary ?? agent.lastToolName);
  const duration = agent.durationMs === null ? null : workflowDurationText(agent.durationMs, locale);
  const tokens = agent.tokens === null ? null : formatTokens(agent.tokens);
  return (
    <button
      type="button"
      className="workflow-agent"
      data-workflow-agent={agent.index}
      data-state={agent.state}
      aria-label={t("workflow.openAgent", { name: agent.label })}
      aria-description={[status, now, duration].filter(Boolean).join(", ")}
      onClick={() => onOpen(agent)}
    >
      <WorkflowStatusGlyph mark={agent.state} />
      <span className="workflow-agent-text">
        <span className="workflow-agent-name">{agent.label}</span>
        <span className="workflow-agent-now" {...(failed ? { "data-danger": "" } : {})}>
          {now === null ? status : `${status} · ${now}`}
        </span>
      </span>
      <span className="workflow-agent-tokens">{tokens === null ? null : t("workflow.tokens", { count: tokens })}</span>
      <span className="workflow-agent-end">
        {startedAt !== null && agent.state === "running" ? <ElapsedDuration className="workflow-agent-elapsed" startedAt={startedAt} endedAt={null} live /> : duration}
        <ChevronRightIcon aria-hidden="true" />
      </span>
    </button>
  );
}
