// Composer badge and expandable checklist showing the active thread's latest plan / todo steps.
import { useId, useState } from "react";
import { isKnownTurnItem, type LogLine, type PlanStep, type TurnItem } from "@goat2/contracts-rs";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";

export type ComposerTaskStatus = "completed" | "in_progress" | "pending";

export interface ComposerTaskItem {
  readonly id: string;
  readonly text: string;
  readonly status: ComposerTaskStatus;
}

export interface ComposerTasksSnapshot {
  readonly steps: ReadonlyArray<ComposerTaskItem>;
  readonly completedCount: number;
  readonly totalCount: number;
  readonly currentStep: string;
}

export interface ComposerTasksBadgeProps {
  readonly lines?: ReadonlyArray<LogLine> | null;
  readonly running?: Readonly<Record<string, TurnItem>> | null;
  readonly steps?: ReadonlyArray<ComposerTaskItem> | null;
  /** When false and every step is completed, the badge hides (matching GOAT 1 session-logic.ts:300-302). */
  readonly isRunning?: boolean;
}

const STATUS_LABEL_KEYS: Record<ComposerTaskStatus, WebTranslationKey> = {
  completed: "composerTasks.status.completed",
  in_progress: "composerTasks.status.in_progress",
  pending: "composerTasks.status.pending",
};

function normalizePlanStepStatus(status: string): ComposerTaskStatus {
  const lowered = status.toLowerCase();
  if (lowered === "completed" || lowered === "done") return "completed";
  if (lowered === "running" || lowered === "in_progress" || lowered === "inprogress") {
    return "in_progress";
  }
  return "pending";
}

function mapPlanSteps(steps: ReadonlyArray<PlanStep>): ComposerTaskItem[] {
  return steps
    .filter((step) => step.text.trim().length > 0)
    .map((step, index) => ({
      id: step.id || `step-${index}`,
      text: step.text.trim(),
      status: normalizePlanStepStatus(step.status),
    }));
}

function snapshotFromSteps(steps: ReadonlyArray<ComposerTaskItem>): ComposerTasksSnapshot | null {
  if (steps.length === 0) return null;
  const completedCount = steps.filter((step) => step.status === "completed").length;
  const current =
    steps.find((step) => step.status === "in_progress") ??
    steps.find((step) => step.status === "pending") ??
    steps[steps.length - 1];
  return {
    steps,
    completedCount,
    totalCount: steps.length,
    currentStep: current?.text ?? "",
  };
}

export function deriveComposerTasks(
  lines?: ReadonlyArray<LogLine> | null,
  running?: Readonly<Record<string, TurnItem>> | null,
): ComposerTasksSnapshot | null {
  let latestTodo: ReadonlyArray<ComposerTaskItem> | null = null;

  const inspectItem = (item: TurnItem) => {
    if (!isKnownTurnItem(item)) return;
    // Match GOAT 1 session-logic.ts:265: derive composer tasks strictly from todo_list items.
    if (item.type === "todo_list") {
      const mapped = mapPlanSteps(item.steps);
      if (mapped.length > 0) latestTodo = mapped;
    }
  };

  if (lines) {
    for (const line of lines) {
      if (line.type === "item.completed") inspectItem(line.item);
    }
  }
  if (running) {
    const runningItems = Object.values(running).sort((a, b) => a.ordinal - b.ordinal);
    for (const item of runningItems) inspectItem(item);
  }

  return snapshotFromSteps(latestTodo ?? []);
}

function TaskStatusIcon({ status }: { readonly status: ComposerTaskStatus }) {
  if (status === "completed") {
    return (
      <svg
        width="14"
        height="14"
        viewBox="0 0 16 16"
        fill="none"
        aria-hidden="true"
        className="mt-0.5 shrink-0 text-success"
      >
        <path
          d="M3.5 8.5L6.5 11.5L12.5 4.5"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (status === "in_progress") {
    return (
      <svg
        width="14"
        height="14"
        viewBox="0 0 16 16"
        fill="none"
        aria-hidden="true"
        className="mt-0.5 shrink-0 text-info"
      >
        <circle cx="8" cy="8" r="5.5" stroke="currentColor" strokeWidth="1.4" />
        <circle cx="8" cy="8" r="2.2" fill="currentColor" />
      </svg>
    );
  }
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      className="mt-0.5 shrink-0 text-muted-foreground/55"
    >
      <circle cx="8" cy="8" r="5.5" stroke="currentColor" strokeWidth="1.4" />
    </svg>
  );
}

export function ComposerTasksBadge({ lines, running, steps, isRunning = true }: ComposerTasksBadgeProps) {
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);
  const panelId = useId();
  const snapshot =
    steps !== undefined && steps !== null
      ? snapshotFromSteps(steps)
      : deriveComposerTasks(lines, running);

  if (!snapshot) return null;
  if (!isRunning && snapshot.completedCount === snapshot.totalCount) return null;

  const countLabel =
    snapshot.totalCount === 1
      ? t("composerTasks.countOne", {
          completed: snapshot.completedCount,
          total: snapshot.totalCount,
        })
      : t("composerTasks.countOther", {
          completed: snapshot.completedCount,
          total: snapshot.totalCount,
        });

  return (
    <div
      data-composer-tasks-container=""
      className="flex flex-col gap-1.5"
      onKeyDown={(event) => {
        if (event.key === "Escape" && expanded) {
          event.stopPropagation();
          setExpanded(false);
        }
      }}
    >
      <div className="flex items-center">
        <button
          type="button"
          data-composer-tasks-badge=""
          aria-expanded={expanded}
          aria-controls={panelId}
          aria-label={
            expanded
              ? t("composerTasks.hideAria", { count: countLabel, current: snapshot.currentStep })
              : t("composerTasks.showAria", { count: countLabel, current: snapshot.currentStep })
          }
          onClick={() => setExpanded((prev) => !prev)}
          className="inline-flex max-w-full cursor-pointer items-center gap-2 rounded-full border border-border/80 bg-background px-2.5 py-1 text-xs text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <svg
            width="13"
            height="13"
            viewBox="0 0 16 16"
            fill="none"
            aria-hidden="true"
            className="shrink-0 text-muted-foreground"
          >
            <path
              d="M2.5 4.25L3.75 5.5L6 3M7.5 4.5H13.5M2.5 8.25L3.75 9.5L6 7M7.5 8.5H13.5M7.5 12.5H13.5M3 12.5H4.5"
              stroke="currentColor"
              strokeWidth="1.4"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
          <span
            data-composer-tasks-count=""
            className="shrink-0 font-medium tabular-nums text-foreground"
          >
            {countLabel}
          </span>
          {snapshot.currentStep ? (
            <span className="min-w-0 truncate text-muted-foreground">{snapshot.currentStep}</span>
          ) : null}
          <svg
            width="12"
            height="12"
            viewBox="0 0 16 16"
            fill="none"
            aria-hidden="true"
            className="shrink-0 text-muted-foreground"
          >
            <path
              d={expanded ? "M4 10L8 6L12 10" : "M4 6L8 10L12 6"}
              stroke="currentColor"
              strokeWidth="1.5"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </button>
      </div>
      {expanded ? (
        <div
          id={panelId}
          role="region"
          aria-label={t("composerTasks.panelAria", { count: countLabel })}
          data-composer-tasks-panel=""
          className="max-h-52 overflow-y-auto rounded-xl border border-border/80 bg-card/90 px-3 py-2 text-xs text-foreground shadow-xs"
        >
          <ul role="list" className="m-0 flex list-none flex-col gap-1.5 p-0">
            {snapshot.steps.map((step) => (
              <li
                key={step.id}
                data-task-status={step.status}
                className="flex items-start gap-2 leading-4"
              >
                <TaskStatusIcon status={step.status} />
                <span
                  className={
                    step.status === "completed"
                      ? "min-w-0 flex-1 text-muted-foreground line-through"
                      : step.status === "in_progress"
                        ? "min-w-0 flex-1 font-medium text-foreground"
                        : "min-w-0 flex-1 text-foreground/80"
                  }
                >
                  <span className="sr-only">{t(STATUS_LABEL_KEYS[step.status])}: </span>
                  {step.text}
                </span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
