import "./workflowCard.css";
import type { WorkflowAgentView, WorkflowRunView } from "@goat2/client/runtime/state/workflowRun";
import { Fragment, useId } from "react";
import { ChevronDownIcon, SquareIcon } from "~/components/solar";
import { Button } from "~/components/ui/button";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { ElapsedDuration } from "../../components/chat/ElapsedDuration.tsx";
import type { WorkflowDisclosure } from "./workflowDisclosure.ts";
import { workflowDurationText, workflowMarkText, workflowMetaParts, workflowScriptText } from "./workflowPresentation.ts";
import { WorkflowPhaseRow } from "./WorkflowPhaseRow.tsx";
import { WorkflowStatusGlyph } from "./WorkflowStatusGlyph.tsx";

export interface WorkflowStop {
  readonly stopping: boolean;
  /** Why the last try did not stop it. */
  readonly error: string | null;
  readonly onStop: () => void;
}

/** Continue a run that ended early: from where it stopped, or from the start when the engine cannot. */
export interface WorkflowContinue {
  readonly kind: "resume" | "again";
  readonly sent: boolean;
  readonly onContinue: () => void;
}

export interface WorkflowCardProps {
  readonly run: WorkflowRunView;
  /** Unique in the timeline. */
  readonly id: string;
  readonly fallbackName: string | null;
  readonly startedAt: string | null;
  readonly endedAt: string | null;
  /** What the engine was asked to run: the script, or its name. Null while this client does not hold it. */
  readonly prompt: string | null;
  /** Asks the host for the prompt. */
  readonly onLoadPrompt?: (() => void) | undefined;
  /** The local time the usage limit ends. */
  readonly resumesAt: string | null;
  readonly disclosure: WorkflowDisclosure;
  readonly onOpenAgent: (agent: WorkflowAgentView) => void;
  /** When each running agent began, by its id. */
  readonly agentStarts?: ReadonlyMap<string, string>;
  /** It ended and its result is still to come. */
  readonly finishing?: boolean;
  readonly stop: WorkflowStop | null;
  readonly next: WorkflowContinue | null;
}

function WorkflowScript({ id, prompt, path, disclosure, onLoad }: {
  readonly id: string;
  readonly prompt: string | null;
  readonly path: string | null;
  readonly disclosure: WorkflowDisclosure;
  readonly onLoad: (() => void) | undefined;
}) {
  const t = useWebT();
  const text = prompt === null ? null : workflowScriptText(prompt);
  const open = disclosure.isOpen(id, false);
  // Nothing to show: the workflow ran by its name, or the host is not there to ask.
  if (text === null && (prompt !== null ? !open : !onLoad)) return null;
  return (
    <div className="workflow-script">
      <button type="button" className="workflow-more" aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => {
        if (!open && prompt === null) onLoad?.();
        disclosure.toggle(id, open);
      }}>
        {t(open ? "workflow.hideScript" : "workflow.showScript")}
      </button>
      {open ? (
        <>
          {path ? <p className="workflow-note" translate="no">{path}</p> : null}
          {text === null ? <p id={id} className="workflow-note" role="status">{t(prompt === null ? "workflow.scriptLoading" : "workflow.scriptUnavailable")}</p> : (
            // oxlint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- a scrolling region has to take the keyboard
            <pre id={id} tabIndex={0} aria-label={t("workflow.script")} translate="no">{text}</pre>
          )}
        </>
      ) : null}
    </div>
  );
}

const NO_STARTS: ReadonlyMap<string, string> = new Map();

/** One workflow run in the timeline, on a single surface: who runs, how far it is, and what can be done about it. */
export function WorkflowCard({ run, id, fallbackName, startedAt, endedAt, prompt, onLoadPrompt, resumesAt, disclosure, onOpenAgent, agentStarts = NO_STARTS, finishing = false, stop, next }: WorkflowCardProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const bodyId = useId();
  const name = run.name ?? fallbackName ?? t("workflow.title");
  const bodyKey = `${id}:body`;
  const open = disclosure.isOpen(bodyKey, run.isActive || run.status === "failed");
  const meta = workflowMetaParts(run, resumesAt, locale);
  const solo = run.phaseCount === 0;
  return (
    <section className="workflow-card" aria-label={t("workflow.cardAria", { name })} data-workflow-card={run.taskId} data-status={run.status}>
      <header className="workflow-head">
        <button type="button" className="workflow-toggle" aria-expanded={open} aria-controls={open ? bodyId : undefined} onClick={() => disclosure.toggle(bodyKey, open)}>
          <WorkflowStatusGlyph mark={run.status} moving={run.status === "running"} />
          <span className="workflow-title">{name}</span>
          <span className="workflow-status" {...(run.status === "failed" ? { "data-danger": "" } : {})}>{finishing ? t("workflow.finishing") : workflowMarkText(run.status, locale)}</span>
          {run.isActive || run.durationMs === null ? (
            <ElapsedDuration className="workflow-elapsed" startedAt={startedAt} endedAt={run.isActive ? null : endedAt} live={run.isActive} />
          ) : <span className="workflow-elapsed">{workflowDurationText(run.durationMs, locale)}</span>}
          <ChevronDownIcon aria-hidden="true" className="workflow-chevron" {...(open ? { "data-flipped": "" } : {})} />
        </button>
        {stop ? (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="workflow-stop"
            aria-label={t(stop.stopping ? "workflow.stoppingNamed" : "workflow.stopNamed", { name })}
            aria-busy={stop.stopping}
            aria-disabled={stop.stopping}
            onClick={() => {
              if (!stop.stopping) stop.onStop();
            }}
          >
            <SquareIcon aria-hidden="true" />
            <span>{t(stop.stopping ? "workflow.stopping" : "workflow.stop")}</span>
          </Button>
        ) : null}
      </header>
      {meta.length > 0 ? (
        <p className="workflow-meta">
          {meta.map((part, i) => <Fragment key={part.key}>{i > 0 ? " · " : ""}<span {...(part.danger ? { "data-danger": "" } : {})}>{part.text}</span></Fragment>)}
        </p>
      ) : null}
      {stop?.error ? <p className="workflow-meta" role="alert" data-danger="">{stop.error}</p> : null}
      {!run.isActive && run.interruptionReason ? <p className="workflow-meta" {...(run.status === "failed" ? { "data-danger": "" } : {})}>{run.interruptionReason}</p> : null}
      {open ? (
        <div id={bodyId} className="workflow-body">
          {run.phases.length === 0 ? <p className="workflow-note">{t(run.isActive ? "workflow.starting" : "workflow.noAgents")}</p> : null}
          {run.phases.map((phase) => (
            <WorkflowPhaseRow
              key={phase.index ?? "other"}
              phase={phase}
              id={`${id}:phase:${phase.index ?? "other"}`}
              runActive={run.isActive}
              solo={solo}
              disclosure={disclosure}
              agentStarts={agentStarts}
              onOpenAgent={onOpenAgent}
            />
          ))}
          {run.nextPhase ? (
            <p className="workflow-next" data-workflow-next="">
              {t("workflow.upNext", { title: run.nextPhase.title ?? t("workflow.phaseName", { position: run.nextPhase.position }) })}
              {run.nextPhase.counts.total > 0 ? ` · ${t(run.nextPhase.counts.total === 1 ? "workflow.agentsOne" : "workflow.agentsOther", { count: run.nextPhase.counts.total })}` : null}
            </p>
          ) : null}
          <WorkflowScript id={`${id}:script`} prompt={prompt} path={run.scriptPath} disclosure={disclosure} onLoad={onLoadPrompt} />
        </div>
      ) : null}
      {next ? (
        <footer className="workflow-foot">
          <span>{t(next.kind === "resume" ? "workflow.canResume" : "workflow.canRunAgain")}</span>
          <Button type="button" size="sm" variant="outline" className="workflow-continue" aria-disabled={next.sent} onClick={() => { if (!next.sent) next.onContinue(); }}>
            {t(next.sent ? "workflow.requested" : next.kind === "resume" ? "workflow.resume" : "workflow.runAgain")}
          </Button>
        </footer>
      ) : null}
    </section>
  );
}
