// GOAT 2 seam: persisted Snooze & Usage-limit preferences for Settings > General.
// Ported/adapted from GOAT v1 apps/web/src/components/settings/SnoozePresetsSettings.logic.ts and
// apps/web/src/components/useSnoozePresetLabel.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Persisted in localStorage until HostSettings carries snoozePresets / usage-limit snooze fields.
import { useSyncExternalStore } from "react";
import {
  DEFAULT_SNOOZE_PRESETS,
  MAX_SNOOZE_PRESETS,
  MAX_SNOOZE_PRESET_MINUTES,
  SnoozePresetDay,
  SnoozePresetSettings,
  type SnoozePresetSetting,
} from "@goat/contracts";
import { resolveSnoozePreset, snoozePresetId } from "@goat/client-runtime/state/thread-settled";
import * as Equal from "effect/Equal";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

export const SNOOZE_SETTINGS_STORAGE_KEY = "goat2:snooze-settings:v1";

export const UNIT_MINUTES = { minutes: 1, hours: 60, days: 24 * 60 } as const;
export type DurationUnit = keyof typeof UNIT_MINUTES;

export const DURATION_UNITS: ReadonlyArray<DurationUnit> = ["minutes", "hours", "days"];

export const WHEN_LABELS: Readonly<Record<"after" | SnoozePresetDay, string>> = {
  after: "In",
  today: "Today",
  tomorrow: "Tomorrow",
  monday: "Monday",
  tuesday: "Tuesday",
  wednesday: "Wednesday",
  thursday: "Thursday",
  friday: "Friday",
  saturday: "Saturday",
  sunday: "Sunday",
};

export const WHEN_VALUES = ["after", ...SnoozePresetDay.literals] as const;

const RESOLVED_DAY_LABELS: Readonly<Record<string, string>> = {
  "This morning": "This morning",
  "This afternoon": "This afternoon",
  "This evening": "This evening",
  "Next week": "Next week",
};

const isSnoozePresetDay = Schema.is(SnoozePresetDay);
const decodeSnoozePresets = Schema.decodeUnknownOption(SnoozePresetSettings);

/** Offered in order when adding a preset, skipping any already in the list (v1 SnoozePresetsSettings.tsx:67-82). */
const ADD_CANDIDATES: ReadonlyArray<SnoozePresetSetting> = [
  ...DEFAULT_SNOOZE_PRESETS,
  { kind: "after", minutes: 30 },
  { kind: "at", day: "saturday", time: "09:00" },
  { kind: "after", minutes: 24 * 60 },
];

export interface GeneralSnoozeSettings {
  readonly snoozePresets: ReadonlyArray<SnoozePresetSetting>;
  readonly autoResumeLimitedThreads: boolean;
  readonly snoozeLimitedThreads: boolean;
}

export const DEFAULT_GENERAL_SNOOZE_SETTINGS: GeneralSnoozeSettings = {
  snoozePresets: DEFAULT_SNOOZE_PRESETS,
  autoResumeLimitedThreads: false,
  snoozeLimitedThreads: false,
};

function readStoredSnoozeSettings(): GeneralSnoozeSettings {
  if (typeof window === "undefined") return DEFAULT_GENERAL_SNOOZE_SETTINGS;
  try {
    const raw = window.localStorage.getItem(SNOOZE_SETTINGS_STORAGE_KEY);
    if (!raw) return DEFAULT_GENERAL_SNOOZE_SETTINGS;
    const parsed = JSON.parse(raw) as Partial<GeneralSnoozeSettings>;
    const decodedPresets =
      parsed.snoozePresets !== undefined ? decodeSnoozePresets(parsed.snoozePresets) : Option.none();
    return {
      snoozePresets: Option.isSome(decodedPresets)
        ? decodedPresets.value
        : DEFAULT_GENERAL_SNOOZE_SETTINGS.snoozePresets,
      autoResumeLimitedThreads:
        typeof parsed.autoResumeLimitedThreads === "boolean"
          ? parsed.autoResumeLimitedThreads
          : DEFAULT_GENERAL_SNOOZE_SETTINGS.autoResumeLimitedThreads,
      snoozeLimitedThreads:
        typeof parsed.snoozeLimitedThreads === "boolean"
          ? parsed.snoozeLimitedThreads
          : DEFAULT_GENERAL_SNOOZE_SETTINGS.snoozeLimitedThreads,
    };
  } catch {
    return DEFAULT_GENERAL_SNOOZE_SETTINGS;
  }
}

let cached: GeneralSnoozeSettings | null = null;
const listeners = new Set<() => void>();

export function getSnoozeSettings(): GeneralSnoozeSettings {
  cached ??= readStoredSnoozeSettings();
  return cached;
}

export function subscribeSnoozeSettings(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function updateSnoozeSettings(patch: Partial<GeneralSnoozeSettings>): boolean {
  const current = getSnoozeSettings();
  let nextPresets = current.snoozePresets;
  if (patch.snoozePresets !== undefined) {
    const decoded = decodeSnoozePresets(patch.snoozePresets);
    if (Option.isNone(decoded)) return false;
    nextPresets = decoded.value;
  }
  const next: GeneralSnoozeSettings = {
    snoozePresets: nextPresets,
    autoResumeLimitedThreads:
      patch.autoResumeLimitedThreads ?? current.autoResumeLimitedThreads,
    snoozeLimitedThreads: patch.snoozeLimitedThreads ?? current.snoozeLimitedThreads,
  };
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(SNOOZE_SETTINGS_STORAGE_KEY, JSON.stringify(next));
    } catch {
      return false;
    }
  }
  cached = next;
  for (const listener of listeners) listener();
  return true;
}

/** Test helper: resets in-memory cache so tests can swap localStorage cleanly. */
export function __resetSnoozeSettingsCacheForTests(): void {
  cached = null;
  for (const listener of listeners) listener();
}

export function useSnoozeSettings(): GeneralSnoozeSettings {
  return useSyncExternalStore(
    subscribeSnoozeSettings,
    getSnoozeSettings,
    () => DEFAULT_GENERAL_SNOOZE_SETTINGS,
  );
}

/** v1 SnoozePresetsSettings.logic.ts:9-11: whether a stored list differs from defaults (order counts). */
export function snoozePresetsChanged(stored: ReadonlyArray<SnoozePresetSetting>): boolean {
  return !Equal.equals(stored, DEFAULT_SNOOZE_PRESETS);
}

/** v1 SnoozePresetsSettings.logic.ts:39-55: soonest wake first, passed Today last, ties keep current order. */
export function sortSnoozeRows<K>(
  presets: ReadonlyArray<SnoozePresetSetting>,
  keys: ReadonlyArray<K>,
  now: Date,
): { readonly presets: ReadonlyArray<SnoozePresetSetting>; readonly keys: ReadonlyArray<K> } {
  const order = presets
    .flatMap((preset, index) => {
      const key = keys[index];
      return key === undefined
        ? []
        : [{ preset, key, wake: resolveSnoozePreset(preset, now)?.snoozedUntil ?? null }];
    })
    .toSorted((a, b) =>
      a.wake === b.wake ? 0 : a.wake === null ? 1 : b.wake === null ? -1 : a.wake < b.wake ? -1 : 1,
    );
  return { presets: order.map(({ preset }) => preset), keys: order.map(({ key }) => key) };
}

/** v1 SnoozePresetsSettings.tsx:74-82: next unused preset candidate when clicking "Add option". */
export function nextSnoozePresetCandidate(
  presets: ReadonlyArray<SnoozePresetSetting>,
): SnoozePresetSetting {
  const used = new Set(presets.map(snoozePresetId));
  return (
    ADD_CANDIDATES.find((candidate) => !used.has(snoozePresetId(candidate))) ?? {
      kind: "after",
      minutes: 60,
    }
  );
}

export function splitMinutes(minutes: number): { amount: number; unit: DurationUnit } {
  if (minutes % UNIT_MINUTES.days === 0) {
    return { amount: minutes / UNIT_MINUTES.days, unit: "days" };
  }
  if (minutes % UNIT_MINUTES.hours === 0) {
    return { amount: minutes / UNIT_MINUTES.hours, unit: "hours" };
  }
  return { amount: minutes, unit: "minutes" };
}

export function withSnoozeWhen(
  preset: SnoozePresetSetting,
  when: string,
  memory: { readonly minutes: number; readonly time: string },
): SnoozePresetSetting | null {
  if (when === "after") {
    return preset.kind === "after" ? preset : { kind: "after", minutes: memory.minutes };
  }
  if (!isSnoozePresetDay(when)) return null;
  return { kind: "at", day: when, time: preset.kind === "at" ? preset.time : memory.time };
}

export function formatSnoozePresetLabel(locale = "en") {
  const relative = new Intl.RelativeTimeFormat(locale);
  return (preset: SnoozePresetSetting, daysAhead: number, label: string): string => {
    if (preset.kind === "after") {
      const { amount, unit } = splitMinutes(preset.minutes);
      const text = relative.format(amount, unit);
      return text.charAt(0).toLocaleUpperCase(locale) + text.slice(1);
    }
    if (daysAhead === 7 && preset.day !== "monday") {
      return `Next ${WHEN_LABELS[preset.day]}`;
    }
    return (
      RESOLVED_DAY_LABELS[label] ??
      (daysAhead === 1 ? WHEN_LABELS.tomorrow : WHEN_LABELS[preset.day])
    );
  };
}

export { DEFAULT_SNOOZE_PRESETS, MAX_SNOOZE_PRESETS, MAX_SNOOZE_PRESET_MINUTES };
