import type { RoutinesCopy } from "./copy.ts";
import type { RoutineNotificationPolicy, RoutineScheduleType } from "./types.ts";

export interface RoutineStarterTemplate {
  readonly id: "pr-triage" | "morning-digest" | "release-hygiene";
  readonly title: string;
  readonly description: string;
  readonly scheduleBadge: string;
  readonly prompt: string;
  readonly scheduleType: RoutineScheduleType;
  readonly timeOfDay: string;
  /** 0 = Sunday .. 6 = Saturday (matches RoutineFixedTimeSchedule.weekdays). */
  readonly weekdays: readonly number[];
  readonly notificationPolicy: RoutineNotificationPolicy;
}

/**
 * Curated empty-state starter templates that pre-fill RoutineCreatePanel in one click.
 * Accepts localized RoutinesCopy so no module-level translation lookup occurs at import time.
 */
export function getRoutineStarterTemplates(copy: RoutinesCopy): readonly RoutineStarterTemplate[] {
  return [
    {
      id: "pr-triage",
      title: copy.starters.prTriageTitle,
      description: copy.starters.prTriageDescription,
      scheduleBadge: copy.starters.prTriageSchedule,
      prompt: copy.starters.prTriagePrompt,
      scheduleType: "fixed_time",
      timeOfDay: "09:00",
      weekdays: [1, 2, 3, 4, 5],
      notificationPolicy: "important_updates",
    },
    {
      id: "morning-digest",
      title: copy.starters.morningDigestTitle,
      description: copy.starters.morningDigestDescription,
      scheduleBadge: copy.starters.morningDigestSchedule,
      prompt: copy.starters.morningDigestPrompt,
      scheduleType: "fixed_time",
      timeOfDay: "09:00",
      weekdays: [1, 2, 3, 4, 5],
      notificationPolicy: "all_runs",
    },
    {
      id: "release-hygiene",
      title: copy.starters.releaseHygieneTitle,
      description: copy.starters.releaseHygieneDescription,
      scheduleBadge: copy.starters.releaseHygieneSchedule,
      prompt: copy.starters.releaseHygienePrompt,
      scheduleType: "fixed_time",
      timeOfDay: "09:00",
      weekdays: [1],
      notificationPolicy: "all_runs",
    },
  ];
}
