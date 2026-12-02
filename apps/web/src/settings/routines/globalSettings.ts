import {
  validateTimeOfDay,
  type RoutineNotificationPolicy,
  type RoutineScheduleType,
} from "./types.ts";

export interface RoutinesGlobalSettings {
  readonly defaultScheduleType: RoutineScheduleType;
  readonly defaultIntervalMinutes: number;
  readonly defaultTimeOfDay: string;
  readonly defaultNotificationPolicy: RoutineNotificationPolicy;
}

export const ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY = "goat2:routines-global-settings";

export const DEFAULT_ROUTINES_GLOBAL_SETTINGS: RoutinesGlobalSettings = {
  defaultScheduleType: "interval",
  defaultIntervalMinutes: 30,
  defaultTimeOfDay: "09:00",
  defaultNotificationPolicy: "important_updates",
};

/**
 * Schedule types a new routine (or the default) may use. goat2-host refuses to create or update webhook routines
 * ("webhook scheduled tasks are not available yet", crates/goat2-host/src/core/commands.rs create/update_scheduled_task),
 * so Webhook is not offered until the host takes it; existing webhook routines still list and show their details.
 */
export const CREATABLE_SCHEDULE_TYPES: readonly RoutineScheduleType[] = ["interval", "fixed_time"];

const VALID_SCHEDULE_TYPES: ReadonlySet<string> = new Set<RoutineScheduleType>(CREATABLE_SCHEDULE_TYPES);

const VALID_NOTIFICATION_POLICIES: ReadonlySet<string> = new Set<RoutineNotificationPolicy>([
  "important_updates",
  "all_runs",
  "failed_runs_only",
]);

export function sanitizeRoutinesGlobalSettings(raw: unknown): RoutinesGlobalSettings {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return DEFAULT_ROUTINES_GLOBAL_SETTINGS;
  }
  const rec = raw as Record<string, unknown>;
  const defaultScheduleType: RoutineScheduleType =
    typeof rec.defaultScheduleType === "string" &&
    VALID_SCHEDULE_TYPES.has(rec.defaultScheduleType)
      ? (rec.defaultScheduleType as RoutineScheduleType)
      : DEFAULT_ROUTINES_GLOBAL_SETTINGS.defaultScheduleType;
  const parsedInterval =
    typeof rec.defaultIntervalMinutes === "number" &&
    Number.isInteger(rec.defaultIntervalMinutes) &&
    rec.defaultIntervalMinutes >= 1 &&
    rec.defaultIntervalMinutes <= 43_200
      ? rec.defaultIntervalMinutes
      : DEFAULT_ROUTINES_GLOBAL_SETTINGS.defaultIntervalMinutes;
  const parsedTime =
    typeof rec.defaultTimeOfDay === "string" ? validateTimeOfDay(rec.defaultTimeOfDay) : null;
  const defaultTimeOfDay = parsedTime ?? DEFAULT_ROUTINES_GLOBAL_SETTINGS.defaultTimeOfDay;
  const defaultNotificationPolicy: RoutineNotificationPolicy =
    typeof rec.defaultNotificationPolicy === "string" &&
    VALID_NOTIFICATION_POLICIES.has(rec.defaultNotificationPolicy)
      ? (rec.defaultNotificationPolicy as RoutineNotificationPolicy)
      : DEFAULT_ROUTINES_GLOBAL_SETTINGS.defaultNotificationPolicy;

  return {
    defaultScheduleType,
    defaultIntervalMinutes: parsedInterval,
    defaultTimeOfDay,
    defaultNotificationPolicy,
  };
}

export function loadRoutinesGlobalSettings(): RoutinesGlobalSettings {
  if (typeof window === "undefined") return DEFAULT_ROUTINES_GLOBAL_SETTINGS;
  try {
    const raw = window.localStorage.getItem(ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY);
    if (!raw) return DEFAULT_ROUTINES_GLOBAL_SETTINGS;
    return sanitizeRoutinesGlobalSettings(JSON.parse(raw));
  } catch {
    return DEFAULT_ROUTINES_GLOBAL_SETTINGS;
  }
}

export function saveRoutinesGlobalSettings(
  next: RoutinesGlobalSettings,
): RoutinesGlobalSettings {
  const sanitized = sanitizeRoutinesGlobalSettings(next);
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(
        ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY,
        JSON.stringify(sanitized),
      );
    } catch {
      // Ignore storage quota or private-mode errors.
    }
  }
  return sanitized;
}

export function resetRoutinesGlobalSettings(): RoutinesGlobalSettings {
  if (typeof window !== "undefined") {
    try {
      window.localStorage.removeItem(ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY);
    } catch {
      // Ignore storage failures.
    }
  }
  return DEFAULT_ROUTINES_GLOBAL_SETTINGS;
}
