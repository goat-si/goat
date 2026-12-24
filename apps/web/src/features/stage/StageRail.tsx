// The stage's left column header (Part 15 P15-4): the agent's step plan and its screen action timeline, above the
// thread's own transcript. Flat rows on the open canvas (DESIGN.md NO 1/NO 2), 12px type.
import { formatStageShortcut } from "./stageModel.ts";
import type { StageActionRow, StageCopy, StagePlanStatus, StagePlanStep } from "./stageTypes.ts";

function PlanGlyph({ status }: { readonly status: StagePlanStatus }) {
  return (
    <svg viewBox="0 0 16 16" className="mt-px size-3.5 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <circle cx="8" cy="8" r="5.5" />
      {status === "completed" ? <path d="m5.75 8.25 1.6 1.6 2.9-3.2" /> : status === "running" ? <path d="M8 2.5a5.5 5.5 0 0 1 0 11Z" fill="currentColor" /> : null}
    </svg>
  );
}

/** The same three inks as the to-do strip above the composer. */
const PLAN_INK: Readonly<Record<StagePlanStatus, string>> = {
  completed: "text-(--fg-faint)",
  running: "font-medium text-(--fg-primary)",
  pending: "text-(--fg-muted)",
};

export function StageRail({
  copy,
  plan,
  actions,
}: {
  readonly copy: StageCopy;
  readonly plan: ReadonlyArray<StagePlanStep>;
  readonly actions: ReadonlyArray<StageActionRow>;
}) {
  return (
    <section
      data-stage-rail=""
      aria-label={copy.railLabel}
      className="flex max-h-[40%] shrink-0 flex-col gap-3 overflow-y-auto border-b border-border px-4 py-3 text-xs"
    >
      {plan.length > 0 ? (
        <div>
          <h3 className="mb-1.5 font-medium text-muted-foreground">{copy.plan}</h3>
          <ol className="flex flex-col gap-1">
            {plan.map((step) => (
              <li key={step.id} data-stage-plan-step={step.status} className={"flex min-w-0 items-start gap-2 " + PLAN_INK[step.status]}>
                <PlanGlyph status={step.status} />
                <span className="min-w-0">
                  <span className="sr-only">{copy.planStatus[step.status]}: </span>
                  {step.text}
                </span>
              </li>
            ))}
          </ol>
        </div>
      ) : null}
      <div>
        <h3 className="mb-1.5 font-medium text-muted-foreground">{copy.actions}</h3>
        {actions.length === 0 ? (
          <p className="text-muted-foreground">{copy.noActions}</p>
        ) : (
          <ol className="flex flex-col gap-1">
            {actions.map((row) => (
              <li key={row.key} data-stage-action={row.state} className="flex min-w-0 items-center gap-2 tabular-nums">
                <span className={row.state === "failed" ? "shrink-0 text-muted-foreground line-through" : "shrink-0 font-medium text-foreground"}>
                  {copy.action(row)}
                </span>
                {row.subject ? <span className="min-w-0 truncate text-muted-foreground">{row.subject}</span> : null}
                {row.shortcut ? (
                  <kbd className="shrink-0 rounded-(--radius-mark) border border-border px-1 font-mono text-muted-foreground text-xs">{formatStageShortcut(row.shortcut)}</kbd>
                ) : null}
              </li>
            ))}
          </ol>
        )}
      </div>
    </section>
  );
}
