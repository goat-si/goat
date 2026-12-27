import { CheckIcon, CircleIcon, ListTodoIcon } from "~/components/solar";
import { memo, type ComponentProps } from "react";

import { formatDuration } from "@goat2/client/orchestration-timing";
import { useWebLocale, useWebT, type WebTranslationKey } from "~/i18n/index.ts";
import { cn } from "~/lib/utils";
import { ComposerBanner } from "./ComposerBanner";
import { localizeDurationText } from "../../durationText.ts";

export interface ComposerTasksProgress {
  readonly step: string;
  readonly completedSteps: number;
  readonly totalSteps: number;
  readonly live: boolean;
}

export interface ComposerTaskStep {
  readonly durationMs?: number;
  readonly step: string;
  readonly status: "pending" | "inProgress" | "completed";
}

const MAX_TASK_SEGMENTS = 10;

const taskStatusLabels = {
  pending: "composerTasks.status.pending",
  inProgress: "composerTasks.status.in_progress",
  completed: "composerTasks.status.completed",
} satisfies Record<ComposerTaskStep["status"], WebTranslationKey>;

/** "2/5 tasks" for a screen reader. */
function useTaskCount(progress: ComposerTasksProgress): string {
  const t = useWebT();
  return t(progress.totalSteps === 1 ? "composerTasks.countOne" : "composerTasks.countOther", {
    completed: progress.completedSteps,
    total: progress.totalSteps,
  });
}

/** Half filled, as in the stage's plan: at 12px a ring with a dot looks like the empty ring of a waiting step. */
function RunningMark() {
  return (
    <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.75" aria-hidden="true">
      <circle cx="8" cy="8" r="6.5" />
      <path d="M8 1.5a6.5 6.5 0 0 1 0 13Z" fill="currentColor" stroke="none" />
    </svg>
  );
}

function keyedTaskSteps(steps: readonly ComposerTaskStep[]) {
  const occurrences = new Map<string, number>();
  return steps.map((step) => {
    const occurrence = occurrences.get(step.step) ?? 0;
    occurrences.set(step.step, occurrence + 1);
    return { key: `${step.step}:${occurrence}`, step };
  });
}

function TaskSegments({
  className,
  steps,
}: {
  readonly className?: string;
  readonly steps: readonly ComposerTaskStep[];
}) {
  if (steps.length <= 1 || steps.length > MAX_TASK_SEGMENTS) return null;

  // PHIL-03: one recessed monochrome track. Finished steps fill it in primary ink and the running step in faint ink;
  // pending steps leave the track showing. No green and no hairline bars.
  return (
    <span
      aria-hidden
      data-composer-task-track=""
      className={cn(
        "flex h-1.5 w-10 shrink-0 items-stretch gap-px overflow-hidden rounded-full bg-(--surface-bevel-outer)",
        className,
      )}
    >
      {keyedTaskSteps(steps).map(({ key, step }) => (
        <span
          key={key}
          data-composer-task-segment={step.status}
          className={cn(
            "min-w-0 flex-1",
            step.status === "completed"
              ? "bg-(--fg-primary)"
              : step.status === "inProgress"
                ? "bg-(--fg-faint)"
                : undefined,
          )}
        />
      ))}
    </span>
  );
}

function TaskSummary({
  expanded,
  progress,
  steps,
}: {
  readonly expanded: boolean;
  readonly progress: ComposerTasksProgress;
  readonly steps: readonly ComposerTaskStep[];
}) {
  const t = useWebT();
  return (
    <>
      <ComposerBanner.Icon>
        <ListTodoIcon />
      </ComposerBanner.Icon>
      <ComposerBanner.Content className="gap-2">
        <span className="shrink-0 text-(--fg-muted)">{t("botHome.tasks.title")}</span>
        <span
          className="min-w-0 flex-1 truncate text-start font-medium text-(--fg-primary)"
          data-composer-task-current="true"
        >
          {progress.step}
        </span>
      </ComposerBanner.Content>
      <ComposerBanner.Actions>
        <ComposerBanner.Count
          data-composer-task-progress="true"
        >
          {progress.completedSteps}/{progress.totalSteps}
        </ComposerBanner.Count>
        <TaskSegments className="hidden w-20 @min-[560px]:flex" steps={steps} />
        <ComposerBanner.ToggleIcon expanded={expanded} />
      </ComposerBanner.Actions>
    </>
  );
}

export const ComposerTasksBadge = memo(function ComposerTasksBadge({
  expanded,
  onToggle,
  placement = "tab",
  progress,
  steps,
}: {
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly placement?: "inline" | "tab";
  readonly progress: ComposerTasksProgress;
  readonly steps: readonly ComposerTaskStep[];
}) {
  const t = useWebT();
  const count = useTaskCount(progress);
  if (progress.totalSteps <= 0) return null;

  const row = (
    <ComposerBanner.Row
      render={<button type="button" />}
      aria-expanded={expanded}
      aria-label={t(expanded ? "composerTasks.hideAria" : "composerTasks.showAria", { count, current: progress.step })}
      className="rounded-(--radius-control)"
      data-composer-tasks-badge="true"
      onClick={onToggle}
      onPointerDown={(event) => event.preventDefault()}
    >
      <TaskSummary expanded={expanded} progress={progress} steps={steps} />
    </ComposerBanner.Row>
  );
  return placement === "inline" ? (
    row
  ) : (
    <ComposerBanner.Root density="comfortable" data-composer-shoulder-tab>
      {row}
    </ComposerBanner.Root>
  );
});

export const ComposerTasksContent = memo(function ComposerTasksContent({
  expanded,
  onToggle,
  progress,
  steps,
}: {
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly progress: ComposerTasksProgress;
  readonly steps: readonly ComposerTaskStep[];
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const count = useTaskCount(progress);
  return (
    <div
      data-chat-composer-collapsed-controls="true"
      data-chat-composer-tasks-drawer={expanded ? "true" : undefined}
    >
      <ComposerTasksBadge
        expanded={expanded}
        onToggle={onToggle}
        placement="inline"
        progress={progress}
        steps={steps}
      />
      {expanded ? (
        <ComposerBanner.Scroll data-composer-tasks-scroll="true">
          <ComposerBanner.Children
            render={<ul role="list" />}
            aria-label={t("composerTasks.panelAria", { count })}
            data-composer-tasks-list="true"
          >
            {keyedTaskSteps(steps).map(({ key, step }) => (
              <ComposerBanner.Row key={key} render={<li />} className="items-start py-1 pe-2">
                <ComposerBanner.Icon
                  className={cn(
                    "h-4",
                    step.status === "inProgress" ? "text-(--fg-primary)" : "text-(--fg-faint)",
                  )}
                >
                  {step.status === "completed" ? (
                    <CheckIcon />
                  ) : step.status === "inProgress" ? (
                    <RunningMark />
                  ) : (
                    <CircleIcon />
                  )}
                </ComposerBanner.Icon>
                <ComposerBanner.Content
                  className={cn(
                    "block wrap-anywhere",
                    step.status === "completed"
                      ? "text-(--fg-faint)"
                      : step.status === "inProgress"
                        ? "font-medium text-(--fg-primary)"
                        : "text-(--fg-muted)",
                  )}
                >
                  <span className="sr-only">{t(taskStatusLabels[step.status])}: </span>
                  {step.step}
                </ComposerBanner.Content>
                <ComposerBanner.Actions>
                  <span
                    className="min-w-12 text-end text-3xs/4 whitespace-nowrap text-(--fg-faint) tabular-nums"
                    data-composer-task-duration="true"
                  >
                    {step.durationMs !== undefined
                      ? localizeDurationText(formatDuration(step.durationMs), locale)
                      : step.status === "inProgress" && progress.live
                        ? t("time.now").toLocaleLowerCase(locale)
                        : null}
                  </span>
                </ComposerBanner.Actions>
              </ComposerBanner.Row>
            ))}
          </ComposerBanner.Children>
        </ComposerBanner.Scroll>
      ) : null}
    </div>
  );
});

export const ComposerTasksDrawer = memo(function ComposerTasksDrawer({
  onCollapse,
  ...props
}: Omit<ComponentProps<typeof ComposerTasksContent>, "expanded" | "onToggle"> & {
  readonly onCollapse: () => void;
}) {
  return (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root>
        <ComposerTasksContent {...props} expanded onToggle={onCollapse} />
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );
});
