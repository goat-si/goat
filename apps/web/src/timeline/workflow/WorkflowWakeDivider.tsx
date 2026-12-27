import "./workflowCard.css";
import "../../i18n/groups/workflow.ts";
import type { ContinuationTrigger } from "@goat2/contracts-rs";
import { use } from "react";
import { ArrowUpIcon } from "~/components/solar";
import { workflowCardQuote } from "../../quote/revealMessage.ts";
import { useOpenNativeAgent } from "../useOpenNativeAgent.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { TimelineRowCtx } from "../../components/chat/timelineRowContext.ts";
import { workflowDurationText, workflowCountParts } from "./workflowPresentation.ts";

/** The seam before a turn the agent began on its own: what ended, with the way back to it. */
export function WorkflowWakeDivider({ trigger }: { readonly trigger: ContinuationTrigger | null }) {
  const t = useWebT();
  const locale = useWebLocale();
  const ctx = use(TimelineRowCtx);
  const openAgent = useOpenNativeAgent();
  const name = trigger?.workflowName?.trim() || null;
  if (trigger === null || name === null) {
    return <div className="workflow-wake" data-workflow-wake=""><span><span className="workflow-wake-label">{t("workflow.wake.generic")}</span></span></div>;
  }
  const completed = trigger.completedAgents ?? 0;
  const failed = trigger.failedAgents ?? 0;
  const detail = [
    ...workflowCountParts({ total: completed + failed, queued: 0, running: 0, completed, failed }, locale).map((part) => part.text),
    ...(trigger.durationMs === undefined ? [] : [workflowDurationText(trigger.durationMs, locale)]),
  ].join(" · ");
  const label = t(trigger.status === "failed" ? "workflow.wake.failed" : trigger.status === "completed" ? "workflow.wake.finished" : "workflow.wake.ended", { name });
  return (
    <div className="workflow-wake" data-workflow-wake={trigger.taskId}>
      <button
        type="button"
        aria-label={t("workflow.wake.show", { name })}
        aria-description={[label, detail].filter(Boolean).join(", ")}
        // A card in a part of the log that is not loaded has no row: the agents panel still has the run.
        onClick={() => { if (!ctx.onRevealMessage(workflowCardQuote(trigger.taskId))) openAgent(trigger.taskId); }}
      >
        <ArrowUpIcon aria-hidden="true" />
        <span className="workflow-wake-label">{label}</span>
        {detail ? <span className="workflow-wake-detail">{detail}</span> : null}
      </button>
    </div>
  );
}
