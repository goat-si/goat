// GOAT 2 seam: persisted Snooze & Usage-limit preferences for Settings > General.
// Ported/adapted from GOAT v1 apps/web/src/components/settings/SnoozePresetsSettings.logic.ts and
// apps/web/src/components/useSnoozePresetLabel.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Host-backed (C5-32, goat2 c710ca5002b): the values are the host's HostSettings.snoozePresets /
// snoozeLimitedThreads / autoResumeLimitedThreads, fed by connectSnoozeSettings (App.tsx) and saved with update_settings.
import { useSyncExternalStore } from "react";
import { type SnapshotSource, useSelectedSnapshot } from "./lib/selectedSnapshot.ts";
import { webT, type WebTranslationKey } from "./i18n/index.ts";
import type { HostSettings, SnoozePreset as HostSnoozePreset, SnoozePresetInput } from "@goat2/contracts-rs";
import type { HostClient } from "./host/client.ts";
import {
  DEFAULT_SNOOZE_PRESETS,
  MAX_SNOOZE_PRESETS,
  MAX_SNOOZE_PRESET_MINUTES,
  SnoozePresetDay,
  SnoozePresetSettings,
  type SnoozePresetSetting,
} from "@goat2/contracts";
import { resolveSnoozePreset, snoozePresetId } from "@goat2/client/snooze-presets";
import * as Equal from "effect/Equal";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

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

const RESOLVED_DAY_LABELS: Readonly<Record<string, WebTranslationKey>> = {
  "This morning": "ux.snooze.morning",
  "This afternoon": "ux.snooze.afternoon",
  "This evening": "ux.snooze.evening",
  "Next week": "ux.snooze.nextWeek",
};
const WHEN_KEYS: Record<SnoozePresetDay, WebTranslationKey> = {
  today: "settings.general.snooze.when.today", tomorrow: "settings.general.snooze.when.tomorrow",
  monday: "settings.general.snooze.when.monday", tuesday: "settings.general.snooze.when.tuesday",
  wednesday: "settings.general.snooze.when.wednesday", thursday: "settings.general.snooze.when.thursday",
  friday: "settings.general.snooze.when.friday", saturday: "settings.general.snooze.when.saturday",
  sunday: "settings.general.snooze.when.sunday",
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

/** The host's presets narrowed to v1's closed day union for the lifted UI. A preset with a day this build does not know
 * (written by a newer host) is set aside: update_settings refuses unknown days, so it cannot be saved back; Settings says
 * so (unknownPresetCount) before an edit replaces the list. */
export function narrowHostSnoozePresets(presets: ReadonlyArray<HostSnoozePreset>): {
  readonly known: ReadonlyArray<SnoozePresetSetting>;
  readonly unknownCount: number;
} {
  const known: SnoozePresetSetting[] = [];
  let unknownCount = 0;
  for (const preset of presets) {
    if (preset.kind === "after") known.push({ kind: "after", minutes: preset.minutes });
    else if (isSnoozePresetDay(preset.day)) known.push({ kind: "at", day: preset.day, time: preset.time });
    else unknownCount += 1;
  }
  return { known, unknownCount };
}

export type SnoozeSettingsStatus = "loading" | "live" | "unavailable";

export interface SnoozeStore {
  readonly settings: GeneralSnoozeSettings;
  readonly status: SnoozeSettingsStatus;
  /** Presets with a day this build does not know (kept on the host until an edit replaces the list). */
  readonly unknownPresetCount: number;
}

const INITIAL_STORE: SnoozeStore = { settings: DEFAULT_GENERAL_SNOOZE_SETTINGS, status: "loading", unknownPresetCount: 0 };
let store: SnoozeStore = INITIAL_STORE;
/** The host's last value, restored when a save is refused. */
let hostValue: SnoozeStore = INITIAL_STORE;
let writer: Pick<HostClient, "command"> | null = null;
const listeners = new Set<() => void>();

function setStore(next: SnoozeStore) {
  store = next;
  for (const listener of listeners) listener();
}

function fromHost(settings: HostSettings): SnoozeStore {
  // Older hosts omit these fields; use the same defaults as the host's settings contract.
  const { known, unknownCount } = narrowHostSnoozePresets(settings.snoozePresets === undefined ? DEFAULT_SNOOZE_PRESETS : settings.snoozePresets);
  return {
    settings: {
      snoozePresets: known,
      snoozeLimitedThreads: settings.snoozeLimitedThreads === undefined ? false : settings.snoozeLimitedThreads,
      autoResumeLimitedThreads: settings.autoResumeLimitedThreads === undefined ? false : settings.autoResumeLimitedThreads,
    },
    status: "live",
    unknownPresetCount: unknownCount,
  };
}

/** Feeds the store from the host's settings and saves through it; returns the disconnect. One caller (App.tsx). */
export function connectSnoozeSettings(client: HostClient): () => void {
  writer = client;
  const stop = client.watchSettings((settings) => {
    if (settings === null) {
      // Unknown or refused: keep the last values; edits wait for the host.
      if (store.status === "live") setStore({ ...store, status: "unavailable" });
      return;
    }
    hostValue = fromHost(settings);
    setStore(hostValue);
  });
  const stopConnection = client.subscribe(() => {
    if (client.getSnapshot().connection !== "open" && store.status === "live") setStore({ ...store, status: "unavailable" });
  });
  return () => {
    stop();
    stopConnection();
    if (writer === client) writer = null;
  };
}

export function getSnoozeSettings(): GeneralSnoozeSettings {
  return store.settings;
}

export function getSnoozeSettingsStore(): SnoozeStore {
  return store;
}

export function subscribeSnoozeSettings(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Saves a change on the host (update_settings with only the changed fields). The new value shows at once; a refusal
 * puts the host's value back and calls onRefused with the host's message. Returns false when nothing was sent (invalid
 * presets, or the host's settings are not live). */
export function updateSnoozeSettings(
  patch: Partial<GeneralSnoozeSettings>,
  onRefused?: (message: string) => void,
): boolean {
  if (writer === null || store.status !== "live") return false;
  let nextPresets = store.settings.snoozePresets;
  if (patch.snoozePresets !== undefined) {
    const decoded = decodeSnoozePresets(patch.snoozePresets);
    if (Option.isNone(decoded)) return false;
    nextPresets = decoded.value;
  }
  const body: { snoozePresets?: SnoozePresetInput[]; snoozeLimitedThreads?: boolean; autoResumeLimitedThreads?: boolean } = {};
  if (patch.snoozePresets !== undefined) body.snoozePresets = nextPresets.map((preset) => ({ ...preset }));
  if (patch.snoozeLimitedThreads !== undefined) body.snoozeLimitedThreads = patch.snoozeLimitedThreads;
  if (patch.autoResumeLimitedThreads !== undefined) body.autoResumeLimitedThreads = patch.autoResumeLimitedThreads;
  setStore({
    ...store,
    settings: {
      snoozePresets: nextPresets,
      snoozeLimitedThreads: patch.snoozeLimitedThreads ?? store.settings.snoozeLimitedThreads,
      autoResumeLimitedThreads: patch.autoResumeLimitedThreads ?? store.settings.autoResumeLimitedThreads,
    },
    // An edited list replaces the host's, so presets with unknown days are gone once it is saved.
    unknownPresetCount: patch.snoozePresets !== undefined ? 0 : store.unknownPresetCount,
  });
  void writer.command({ type: "update_settings", ...body }).then((result) => {
    if (result.ok) return;
    setStore(hostValue);
    onRefused?.(result.error?.message || "The host did not save this setting.");
  });
  return true;
}

/** Test helper: back to the defaults with no host. */
export function __resetSnoozeSettingsCacheForTests(): void {
  store = INITIAL_STORE;
  hostValue = INITIAL_STORE;
  writer = null;
  for (const listener of listeners) listener();
}

/** Test helper: a live host with v1's defaults; command answers saves (ok by default). */
export function __liveSnoozeHostForTests(
  command: Pick<HostClient, "command">["command"] = async () => ({ ok: true }) as Awaited<ReturnType<HostClient["command"]>>,
): void {
  writer = { command };
  hostValue = { settings: DEFAULT_GENERAL_SNOOZE_SETTINGS, status: "live", unknownPresetCount: 0 };
  setStore(hostValue);
}

/** Test helper: as if the host sent these settings over a live feed, with client as the save path. */
export function __setHostSnoozeSettingsForTests(settings: HostSettings, client: Pick<HostClient, "command"> | null = null): void {
  writer = client;
  hostValue = fromHost(settings);
  setStore(hostValue);
}

export function useSnoozeSettings(): GeneralSnoozeSettings {
  return useSyncExternalStore(subscribeSnoozeSettings, getSnoozeSettings, () => DEFAULT_GENERAL_SNOOZE_SETTINGS);
}

const SNOOZE_STORE: SnapshotSource<SnoozeStore> = {
  subscribe: subscribeSnoozeSettings,
  getSnapshot: getSnoozeSettingsStore,
  getServerSnapshot: () => INITIAL_STORE,
};

/** The part of the snooze store a component reads (lib/selectedSnapshot.ts): it re-renders when that part changes. */
export function useSnoozeSettingsStore<T>(selector: (store: SnoozeStore) => T): T {
  return useSelectedSnapshot(SNOOZE_STORE, selector);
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
  return (preset: HostSnoozePreset, daysAhead: number, label: string): string => {
    if (preset.kind === "after") {
      const { amount, unit } = splitMinutes(preset.minutes);
      const text = relative.format(amount, unit);
      return text.charAt(0).toLocaleUpperCase(locale) + text.slice(1);
    }
    // A host's day this build has no name for keeps the shared English label (the menu leaves such presets out).
    if (!isSnoozePresetDay(preset.day)) return label;
    if (daysAhead === 7 && preset.day !== "monday") {
      return webT("ux.snooze.nextWeekday", { weekday: webT(WHEN_KEYS[preset.day]) });
    }
    return webT(RESOLVED_DAY_LABELS[label] ?? WHEN_KEYS[daysAhead === 1 ? "tomorrow" : preset.day]);
  };
}

export { DEFAULT_SNOOZE_PRESETS, MAX_SNOOZE_PRESETS, MAX_SNOOZE_PRESET_MINUTES };
