// A one-time routine that is over. The host has no one-time schedule: a routine meant to run once is a timed one with an end,
// and the host turns it off at that end. Every doubt keeps the routine in view, so only a run that went well and left nothing
// due counts.
import type { RoutineEntry, RoutineSchedule } from "../../settings/routines/types.ts";

const DAY_MS = 86_400_000;

/** A moment as the zone's wall clock, held as a UTC time so days and times compare as numbers. Null for an unknown zone. */
function wallClock(at: number, timeZone: string): number | null {
  try {
    const parts = new Intl.DateTimeFormat("en-US", {
      timeZone, hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric",
    }).formatToParts(at);
    const part = (type: Intl.DateTimeFormatPartTypes) => Number(parts.find((p) => p.type === type)?.value);
    return Date.UTC(part("year"), part("month") - 1, part("day"), part("hour"), part("minute"), part("second"));
  } catch {
    return null;
  }
}

/** Whether another run was due after `ranAt` and before `endsAt`; true when that cannot be told. */
function anotherRunWasDue(schedule: RoutineSchedule, ranAt: number, endsAt: number, timeZone: string | null): boolean {
  if (schedule.type === "interval") return ranAt + schedule.everyMs < endsAt;
  if (schedule.type !== "fixed_time" || timeZone === null) return true;
  const ran = wallClock(ranAt, timeZone);
  const ends = wallClock(endsAt, timeZone);
  const [hours = Number.NaN, minutes = Number.NaN] = schedule.timeOfDay.split(":").map(Number);
  if (ran === null || ends === null || Number.isNaN(hours) || Number.isNaN(minutes)) return true;
  const firstDay = Math.floor(ran / DAY_MS) * DAY_MS;
  // Eight days hold every weekday after the run.
  for (let day = 0; day <= 7; day++) {
    const due = firstDay + day * DAY_MS + (hours * 60 + minutes) * 60_000;
    const runsThatDay = !schedule.weekdays?.length || schedule.weekdays.includes(new Date(due).getUTCDay());
    if (runsThatDay && due > ran && due < ends) return true;
  }
  return false;
}

/** `timeZone`: the host's, which its fixed times are in (`list_scheduled_tasks`). */
export function isCompletedOneShot(routine: RoutineEntry, now: number, timeZone: string | null): boolean {
  if (routine.enabled || routine.runCount !== 1 || routine.lastRunStatus !== "succeeded") return false;
  // A pre-check that found nothing to do is recorded as a successful run too.
  if (routine.gateScript || !routine.expiresAt || !routine.lastRunAt) return false;
  const endsAt = Date.parse(routine.expiresAt);
  const ranAt = Date.parse(routine.lastRunAt);
  if (!(endsAt <= now) || Number.isNaN(ranAt)) return false;
  // A run by hand before the start is not the one the routine was made for.
  if (routine.startsAt && ranAt < Date.parse(routine.startsAt)) return false;
  return !anotherRunWasDue(routine.schedule, ranAt, endsAt, timeZone);
}
