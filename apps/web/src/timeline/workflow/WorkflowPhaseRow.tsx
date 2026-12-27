import { WORKFLOW_INLINE_FAILURES, WORKFLOW_VISIBLE_AGENTS, workflowStoppedCount, type WorkflowAgentView, type WorkflowPhaseView } from "@goat2/client/runtime/state/workflowRun";
import { Fragment } from "react";
import { ChevronRightIcon } from "~/components/solar";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { workflowCountParts, workflowMarkText } from "./workflowPresentation.ts";
import { WorkflowAgentRow } from "./WorkflowAgentRow.tsx";
import type { WorkflowDisclosure } from "./workflowDisclosure.ts";

/** Done, running, failed and stopped agents as parts of one bar. The rest of it is still to start. */
function PhaseStrip({ phase }: { readonly phase: WorkflowPhaseView }) {
  const { counts } = phase;
  if (counts.total === 0) return null;
  let before = 0;
  const parts = ([
    ["completed", counts.completed], ["running", counts.running], ["failed", counts.failed], ["stopped", workflowStoppedCount(counts)],
  ] as const).map(([part, count]) => {
    const start = before;
    before += count;
    return <span key={part} data-part={part} style={{ transform: `translateX(${(start / counts.total) * 100}%) scaleX(${count / counts.total})` }} />;
  });
  return <span className="workflow-strip" aria-hidden="true">{parts}</span>;
}

function PhaseAgents({ phase, id, disclosure, agentStarts, onOpenAgent }: {
  readonly phase: WorkflowPhaseView;
  readonly id: string;
  readonly disclosure: WorkflowDisclosure;
  readonly agentStarts: ReadonlyMap<string, string>;
  readonly onOpenAgent: (agent: WorkflowAgentView) => void;
}) {
  const t = useWebT();
  const moreKey = `${id}:more`;
  const all = disclosure.isOpen(moreKey, false);
  const shown = all ? phase.agents : phase.agents.slice(0, WORKFLOW_VISIBLE_AGENTS);
  const hidden = phase.agents.length - WORKFLOW_VISIBLE_AGENTS;
  return (
    <div id={id} className="workflow-agents" data-workflow-agents="">
      {shown.map((agent) => <WorkflowAgentRow key={agent.index} agent={agent} startedAt={agent.agentId === null ? null : (agentStarts.get(agent.agentId) ?? null)} onOpen={onOpenAgent} />)}
      {hidden > 0 ? (
        <button type="button" className="workflow-more" aria-expanded={all} aria-controls={id} onClick={() => disclosure.toggle(moreKey, all)}>
          {all ? t("workflow.showLess") : t("workflow.showMore", { count: hidden })}
        </button>
      ) : null}
      {phase.unlisted > 0 && (all || hidden <= 0) ? (
        <p className="workflow-note">{t(phase.unlisted === 1 ? "workflow.unlistedOne" : "workflow.unlistedOther", { count: phase.unlisted })}</p>
      ) : null}
    </div>
  );
}

function PhaseFailures({ phase }: { readonly phase: WorkflowPhaseView }) {
  const t = useWebT();
  const failed = phase.agents.filter((agent) => agent.state === "failed").slice(0, WORKFLOW_INLINE_FAILURES);
  if (failed.length === 0) return null;
  const more = phase.counts.failed - failed.length;
  return (
    <ul className="workflow-failures" aria-label={t("workflow.failures")}>
      {failed.map((agent) => (
        <li key={agent.index}>
          <span>{agent.label}</span> {agent.error ?? t("workflow.failedNoReason")}
        </li>
      ))}
      {more > 0 ? <li>{t("workflow.moreFailed", { count: more })}</li> : null}
    </ul>
  );
}

/**
 * One phase: its name, counts and bar, and its agents while it runs. It opens when it starts and closes when it ends,
 * until the person opens or closes it.
 */
export function WorkflowPhaseRow({ phase, id, runActive, solo, disclosure, agentStarts, onOpenAgent }: {
  readonly phase: WorkflowPhaseView;
  readonly id: string;
  readonly runActive: boolean;
  /** The run names no phases: its agents need no heading to fold under. */
  readonly solo: boolean;
  readonly disclosure: WorkflowDisclosure;
  readonly agentStarts: ReadonlyMap<string, string>;
  readonly onOpenAgent: (agent: WorkflowAgentView) => void;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const listId = `${id}-agents`;
  if (solo) return <div className="workflow-phase"><PhaseStrip phase={phase} /><PhaseAgents phase={phase} id={listId} disclosure={disclosure} agentStarts={agentStarts} onOpenAgent={onOpenAgent} /></div>;
  const title = phase.title ?? (phase.index === null ? t("workflow.otherAgents") : t("workflow.phaseName", { position: phase.position }));
  const hasAgents = phase.agents.length > 0 || phase.unlisted > 0;
  const open = hasAgents && disclosure.isOpen(id, runActive && phase.state === "running");
  const parts = workflowCountParts(phase.counts, locale);
  const heading = (
    <>
      <ChevronRightIcon aria-hidden="true" className="workflow-chevron" {...(open ? { "data-open": "" } : {})} {...(hasAgents ? {} : { "data-empty": "" })} />
      <span className="workflow-phase-title">{title}</span>
      <span className="workflow-phase-state">
        {parts.length === 0 || phase.state === "waiting" ? (runActive ? workflowMarkText("queued", locale) : t("workflow.notStarted")) : parts.map((part, i) => (
          <Fragment key={part.key}>{i > 0 ? " · " : ""}<span {...(part.danger ? { "data-danger": "" } : {})}>{part.text}</span></Fragment>
        ))}
      </span>
    </>
  );
  return (
    <div className="workflow-phase" data-workflow-phase={phase.index ?? "other"} data-state={phase.state}>
      {hasAgents ? (
        <button type="button" className="workflow-phase-head" aria-expanded={open} aria-controls={open ? listId : undefined} onClick={() => disclosure.toggle(id, open)}>
          {heading}
        </button>
      ) : <div className="workflow-phase-head">{heading}</div>}
      <PhaseStrip phase={phase} />
      {phase.detail && open ? <p className="workflow-note">{phase.detail}</p> : null}
      {open ? <PhaseAgents phase={phase} id={listId} disclosure={disclosure} agentStarts={agentStarts} onOpenAgent={onOpenAgent} /> : <PhaseFailures phase={phase} />}
    </div>
  );
}
