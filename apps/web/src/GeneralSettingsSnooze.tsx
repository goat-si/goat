import type { SnoozePresetSetting } from "@goat2/contracts";
import { type TimestampFormat } from "@goat2/contracts/settings";
import { resolveSnoozePreset, resolveSnoozePresets } from "@goat2/client/snooze-presets";
import { useState } from "react";
import { useLatestRef } from "./lib/useLatest.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "./i18n/index.ts";
import { isImeComposingEvent } from "./ui-state/ime.ts";
import {
  SettingResetButton,
  SettingsRow,
  SettingsSection,
} from "./components/settings/settingsLayout";
import { PlusIcon, XIcon } from "./components/solar";
import { Button } from "./components/ui/button";
import {
  NumberField,
  NumberFieldDecrement,
  NumberFieldGroup,
  NumberFieldIncrement,
  NumberFieldInput,
} from "./components/ui/number-field";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "./components/ui/select";
import { Switch } from "./components/ui/switch";
import { toastManager } from "./components/ui/toast";
import { useNowMinute } from "./hooks/useNowMinute";
import { formatShortTimestamp } from "./timestampFormat";
import { useFormattingLocale } from "./i18n/I18nProvider";
import { useClientSettings } from "./hooks/useSettings";
import { type HostGeneralSettingsState } from "./generalSettingsHost";
import {
  DEFAULT_GENERAL_SNOOZE_SETTINGS,
  DEFAULT_SNOOZE_PRESETS,
  DURATION_UNITS,
  MAX_SNOOZE_PRESETS,
  MAX_SNOOZE_PRESET_MINUTES,
  UNIT_MINUTES,
  WHEN_VALUES,
  formatSnoozePresetLabel,
  narrowHostSnoozePresets,
  nextSnoozePresetCandidate,
  snoozePresetsChanged,
  sortSnoozeRows,
  splitMinutes,
  updateSnoozeSettings,
  useSnoozeSettingsStore,
  withSnoozeWhen,
  type DurationUnit,
  type GeneralSnoozeSettings,
} from "./generalSnoozePrefs";
import { localizeFixedMessage } from "./settings/fixedMessages.ts";
import { uiDateTimeFormat } from "./uiDateTime.ts";

const UNIT_KEYS: Readonly<Record<DurationUnit, WebTranslationKey>> = {
  minutes: "settings.general.snooze.unit.minutes",
  hours: "settings.general.snooze.unit.hours",
  days: "settings.general.snooze.unit.days",
};

const SINGULAR_UNIT_KEYS: Readonly<Record<DurationUnit, WebTranslationKey>> = {
  minutes: "settings.general.snooze.unit.minute",
  hours: "settings.general.snooze.unit.hour",
  days: "settings.general.snooze.unit.day",
};

const WHEN_LABEL_KEYS: Readonly<Record<(typeof WHEN_VALUES)[number], WebTranslationKey>> = {
  after: "settings.general.snooze.when.after",
  today: "settings.general.snooze.when.today",
  tomorrow: "settings.general.snooze.when.tomorrow",
  monday: "settings.general.snooze.when.monday",
  tuesday: "settings.general.snooze.when.tuesday",
  wednesday: "settings.general.snooze.when.wednesday",
  thursday: "settings.general.snooze.when.thursday",
  friday: "settings.general.snooze.when.friday",
  saturday: "settings.general.snooze.when.saturday",
  sunday: "settings.general.snooze.when.sunday",
};

export function LocalOnlyNotice({ children }: { readonly children: string }) {
  return (
    <p
      data-local-preference-notice=""
      className="px-3 py-2 text-xs leading-relaxed text-muted-foreground sm:px-4"
    >
      {children}
    </p>
  );
}

/** Adapted from GOAT v1 SnoozeSettingsSections.tsx & SnoozePresetsSettings.tsx @916b5ccc1b2. */
export function SnoozeSettingsSections({ host }: { readonly host: HostGeneralSettingsState }) {
  const webT = useWebT();
  // Host-backed (C5-32): local scope uses the global snooze store; remote and "All environments" scopes
  // read/write through the scoped host settings feed so edits apply only to the chosen machine(s).
  const localSettings = useSnoozeSettingsStore((store) => store.settings);
  const localStatus = useSnoozeSettingsStore((store) => store.status);
  const localUnknownPresetCount = useSnoozeSettingsStore((store) => store.unknownPresetCount);
  const useScopedFeed = host.isRemoteScope || host.isAllEnvironments || host.unavailableReason !== null;
  const scopedNarrowed = narrowHostSnoozePresets(
    host.settings.snoozePresets === undefined ? DEFAULT_SNOOZE_PRESETS : host.settings.snoozePresets,
  );
  const snooze: GeneralSnoozeSettings = useScopedFeed
    ? {
        snoozePresets: scopedNarrowed.known,
        snoozeLimitedThreads: host.settings.snoozeLimitedThreads === true,
        autoResumeLimitedThreads: host.settings.autoResumeLimitedThreads === true,
      }
    : localSettings;
  const effectiveStatus = useScopedFeed ? host.status : localStatus;
  const unknownPresetCount = useScopedFeed
    ? scopedNarrowed.unknownCount
    : localUnknownPresetCount;
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const hostStatus =
    effectiveStatus === "loading"
      ? webT("settings.general.hostLoading")
      : effectiveStatus === "unavailable"
        ? host.unavailableReason ?? webT("settings.general.hostUnavailable")
        : null;

  const persistSnoozePatch = (patch: Partial<GeneralSnoozeSettings>, description: string): boolean => {
    const refused = (message: string) =>
      toastManager.add({
        type: "error",
        title: webT("settings.general.toast.notSaved"),
        description: localizeFixedMessage(message),
      });
    if (useScopedFeed) {
      if (host.status !== "live") {
        refused(hostStatus ?? description);
        return false;
      }
      void host
        .saveRawPatch({
          ...(patch.snoozePresets !== undefined
            ? { snoozePresets: patch.snoozePresets.map((preset) => ({ ...preset })) }
            : {}),
          ...(patch.snoozeLimitedThreads !== undefined
            ? { snoozeLimitedThreads: patch.snoozeLimitedThreads }
            : {}),
          ...(patch.autoResumeLimitedThreads !== undefined
            ? { autoResumeLimitedThreads: patch.autoResumeLimitedThreads }
            : {}),
        })
        .then((outcome) => {
          if (!outcome.ok && !outcome.toastFired) refused(outcome.error);
        });
      return true;
    }
    const ok = updateSnoozeSettings(patch, refused);
    if (!ok) refused(hostStatus ?? description);
    return ok;
  };

  return (
    <>
      <SettingsSection id="snooze" title={webT("settings.general.section.snooze")}>
        {hostStatus ? <LocalOnlyNotice>{hostStatus}</LocalOnlyNotice> : null}
        {unknownPresetCount > 0 ? (
          <LocalOnlyNotice>
            {unknownPresetCount === 1
              ? webT("settings.general.snooze.unknownOne")
              : webT("settings.general.snooze.unknownMany", {
                  count: unknownPresetCount,
                })}
          </LocalOnlyNotice>
        ) : null}
        <SnoozePresetsRow
          presets={snooze.snoozePresets}
          timestampFormat={timestampFormat}
          onChange={(nextPresets) =>
            persistSnoozePatch(
              { snoozePresets: nextPresets },
              webT("settings.general.snooze.savePresetsError"),
            )
          }
        />
      </SettingsSection>

      <SettingsSection id="usage-limits" title={webT("settings.general.section.usageLimits")}>
        <SettingsRow
          id="auto-resume-limited-threads"
          title={webT("settings.general.usageLimits.autoResumeTitle")}
          description={webT("settings.general.usageLimits.autoResumeDescription")}
          resetAction={
            snooze.autoResumeLimitedThreads !==
            DEFAULT_GENERAL_SNOOZE_SETTINGS.autoResumeLimitedThreads ? (
              <SettingResetButton
                label={webT("settings.general.usageLimits.autoResumeResetLabel")}
                onClick={() =>
                  persistSnoozePatch(
                    {
                      autoResumeLimitedThreads:
                        DEFAULT_GENERAL_SNOOZE_SETTINGS.autoResumeLimitedThreads,
                    },
                    webT("settings.general.usageLimits.autoResumeSaveError"),
                  )
                }
              />
            ) : null
          }
          control={
            <Switch
              checked={snooze.autoResumeLimitedThreads}
              onCheckedChange={(checked) =>
                persistSnoozePatch(
                  { autoResumeLimitedThreads: Boolean(checked) },
                  webT("settings.general.usageLimits.autoResumeSaveError"),
                )
              }
              aria-label={webT("settings.general.usageLimits.autoResumeTitle")}
            />
          }
        />
        <SettingsRow
          id="snooze-limited-threads"
          title={webT("settings.general.usageLimits.snoozeTitle")}
          description={webT("settings.general.usageLimits.snoozeDescription")}
          resetAction={
            snooze.snoozeLimitedThreads !== DEFAULT_GENERAL_SNOOZE_SETTINGS.snoozeLimitedThreads ? (
              <SettingResetButton
                label={webT("settings.general.usageLimits.snoozeResetLabel")}
                onClick={() =>
                  persistSnoozePatch(
                    { snoozeLimitedThreads: DEFAULT_GENERAL_SNOOZE_SETTINGS.snoozeLimitedThreads },
                    webT("settings.general.usageLimits.snoozeSaveError"),
                  )
                }
              />
            ) : null
          }
          control={
            <Switch
              checked={snooze.snoozeLimitedThreads}
              onCheckedChange={(checked) =>
                persistSnoozePatch(
                  { snoozeLimitedThreads: Boolean(checked) },
                  webT("settings.general.usageLimits.snoozeSaveError"),
                )
              }
              aria-label={webT("settings.general.usageLimits.snoozeTitle")}
            />
          }
        />
      </SettingsSection>
    </>
  );
}

type SnoozePresetPreview =
  | { readonly tone: "muted"; readonly text: string }
  | { readonly tone: "menu"; readonly label: string; readonly when: string };

function SnoozePresetsRow(props: {
  readonly presets: ReadonlyArray<SnoozePresetSetting>;
  readonly timestampFormat: TimestampFormat;
  readonly onChange: (presets: ReadonlyArray<SnoozePresetSetting>) => boolean;
}) {
  const webT = useWebT();
  const nowMinute = useNowMinute();
  const now = new Date(`${nowMinute}Z`);
  const [keys, setKeys] = useState<ReadonlyArray<number>>(() =>
    props.presets.map((_, index) => index),
  );
  const [nextKey, setNextKey] = useState(props.presets.length);
  const [source, setSource] = useState<ReadonlyArray<SnoozePresetSetting>>(props.presets);

  // Keep row keys aligned when presets change externally (e.g. reset or another tab).
  let activeKeys = keys;
  if (source !== props.presets) {
    setSource(props.presets);
    if (keys.length !== props.presets.length) {
      const fresh = Array.from({ length: props.presets.length }, (_, i) => nextKey + i);
      setNextKey(nextKey + props.presets.length);
      setKeys(fresh);
      activeKeys = fresh;
    }
  }

  // Latest presets/keys kept in refs so blur-triggered microtasks never read a stale render closure
  // after a child NumberField commits in the same focus-leave tick.
  const presetsRef = useLatestRef<ReadonlyArray<SnoozePresetSetting>>(props.presets);
  const keysRef = useLatestRef<ReadonlyArray<number>>(activeKeys);

  const commitPresets = (
    nextPresets: ReadonlyArray<SnoozePresetSetting>,
    keysArg?: ReadonlyArray<number>,
  ) => {
    const nextKeys = keysArg === undefined ? keysRef.current : keysArg;
    if (!props.onChange(nextPresets)) return false;
    presetsRef.current = nextPresets;
    keysRef.current = nextKeys;
    setKeys(nextKeys);
    return true;
  };

  // v1 formats dates in the UI language (useFormattingLocale, calendar.tsx:75 @916b5ccc1b2).
  const locale = useFormattingLocale() ?? "en";
  const formatTime = (date: Date) => formatShortTimestamp(date.toISOString(), props.timestampFormat, locale);
  const formatLabel = formatSnoozePresetLabel(locale);

  const seenIds = new Set<string>();
  const seenWakes = new Set<string>();
  const previewOf = (preset: SnoozePresetSetting): SnoozePresetPreview => {
    const resolved = resolveSnoozePreset(preset, now, formatTime, { formatLabel, locale });
    if (resolved === null) {
      return { tone: "muted", text: webT("settings.general.snooze.previewPassed") };
    }
    if (seenIds.has(resolved.id)) {
      return { tone: "muted", text: webT("settings.general.snooze.previewDuplicate") };
    }
    if (seenWakes.has(resolved.snoozedUntil)) {
      return { tone: "muted", text: webT("settings.general.snooze.previewSameTime") };
    }
    seenIds.add(resolved.id);
    seenWakes.add(resolved.snoozedUntil);
    return { tone: "menu", label: resolved.label, when: resolved.whenLabel };
  };

  const menuPresets = resolveSnoozePresets(now, {
    presets: props.presets,
    formatTime,
    formatLabel,
    locale,
  });
  const repeatedLabels = new Set(
    menuPresets
      .map((preset) => preset.label)
      .filter((label, index, labels) => labels.indexOf(label) !== index),
  );
  const menuOrder = menuPresets.map((preset) =>
    repeatedLabels.has(preset.label) ? `${preset.label} ${preset.whenLabel}` : preset.label,
  );

  return (
    <SettingsRow
      id="snooze-options"
      title={webT("settings.general.snooze.optionsTitle")}
      description={webT("settings.general.snooze.optionsDescription")}
      resetAction={
        snoozePresetsChanged(props.presets) ? (
          <SettingResetButton
            label={webT("settings.general.snooze.optionsResetLabel")}
            onClick={() => {
              const fresh = Array.from(
                { length: DEFAULT_SNOOZE_PRESETS.length },
                (_, i) => nextKey + i,
              );
              if (commitPresets(DEFAULT_SNOOZE_PRESETS, fresh)) {
                setNextKey(nextKey + DEFAULT_SNOOZE_PRESETS.length);
              }
            }}
          />
        ) : null
      }
    >
      <div
        className="flex flex-col gap-1.5 pt-3 pb-2"
        onBlur={(event) => {
          const list = event.currentTarget;
          const next = event.relatedTarget;
          if (list.contains(next)) return;
          if (next instanceof Element && next.closest('[data-slot="select-popup"]')) return;
          queueMicrotask(() => {
            if (!list.contains(document.activeElement)) {
              const currentPresets = presetsRef.current;
              const currentKeys = keysRef.current;
              const sorted = sortSnoozeRows(currentPresets, currentKeys, now);
              if (sorted.presets.some((preset, index) => preset !== currentPresets[index])) {
                commitPresets(sorted.presets, sorted.keys);
              } else {
                keysRef.current = sorted.keys;
                setKeys(sorted.keys);
              }
            }
          });
        }}
      >
        {props.presets.map((preset, index) => {
          const preview = previewOf(preset);
          const rowKey = activeKeys[index] ?? index;
          return (
            <div
              key={rowKey}
              role="group"
              aria-label={webT("settings.general.snooze.optionGroupAria", { index: index + 1 })}
              className="flex flex-wrap items-center gap-2"
            >
              <SnoozePresetFields
                preset={preset}
                onChange={(updated) => {
                  const latestPresets = presetsRef.current;
                  commitPresets(
                    latestPresets.map((candidate, idx) => (idx === index ? updated : candidate)),
                    keysRef.current,
                  );
                }}
              />
              <div className="ml-auto flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
                {preview.tone === "menu" ? (
                  <span className="truncate">
                    <span className="text-foreground">{preview.label}</span>
                    <span className="ps-2 tabular-nums">{preview.when}</span>
                  </span>
                ) : (
                  <span className="truncate">{preview.text}</span>
                )}
                <Button
                  type="button"
                  variant="ghost-muted"
                  size="icon-sm"
                  aria-label={webT("settings.general.snooze.removeOptionAria", {
                    index: index + 1,
                  })}
                  onClick={() => {
                    const latestPresets = presetsRef.current;
                    const latestKeys = keysRef.current;
                    commitPresets(
                      latestPresets.filter((_, idx) => idx !== index),
                      latestKeys.filter((_, idx) => idx !== index),
                    );
                  }}
                >
                  <XIcon />
                </Button>
              </div>
            </div>
          );
        })}
        <p className="text-xs text-muted-foreground">
          {menuOrder.length === 0
            ? webT("settings.general.snooze.menuCustomOnly")
            : webT("settings.general.snooze.menuNow", { items: menuOrder.join(" · ") })}
        </p>
        <div>
          <Button
            type="button"
            variant="ghost-muted"
            size="compact"
            aria-disabled={props.presets.length >= MAX_SNOOZE_PRESETS || undefined}
            onClick={() => {
              const latestPresets = presetsRef.current;
              const latestKeys = keysRef.current;
              if (latestPresets.length >= MAX_SNOOZE_PRESETS) return;
              const addedKey = nextKey;
              if (
                commitPresets(
                  [...latestPresets, nextSnoozePresetCandidate(latestPresets)],
                  [...latestKeys, addedKey],
                )
              ) {
                setNextKey(addedKey + 1);
              }
            }}
          >
            <PlusIcon />
            {webT("settings.general.snooze.addOption")}
          </Button>
          {props.presets.length >= MAX_SNOOZE_PRESETS ? (
            <span className="ps-2 text-xs text-muted-foreground">
              {webT("settings.general.snooze.maxOptions", { max: MAX_SNOOZE_PRESETS })}
            </span>
          ) : null}
        </div>
      </div>
    </SettingsRow>
  );
}

function SnoozePresetFields(props: {
  readonly preset: SnoozePresetSetting;
  readonly onChange: (preset: SnoozePresetSetting) => void;
}) {
  const webT = useWebT();
  const locale = useFormattingLocale() ?? "en";
  const { preset, onChange } = props;
  const when = preset.kind === "after" ? "after" : preset.day;
  const [memory, setMemory] = useState({ minutes: 60, time: "09:00" });

  return (
    <div className="flex flex-wrap items-center gap-2">
      <Select
        value={when}
        items={WHEN_VALUES.map((value) => ({ value, label: webT(WHEN_LABEL_KEYS[value]) }))}
        onValueChange={(value) => {
          const next = value === null ? null : withSnoozeWhen(preset, value, memory);
          if (!next) return;
          if (next.kind !== preset.kind) {
            setMemory(
              preset.kind === "after"
                ? { ...memory, minutes: preset.minutes }
                : { ...memory, time: preset.time },
            );
          }
          onChange(next);
        }}
      >
        <SelectTrigger size="sm" className="w-32" aria-label={webT("settings.general.snooze.whenAria")}>
          <SelectValue />
        </SelectTrigger>
        <SelectPopup>
          {WHEN_VALUES.map((value) => (
            <SelectItem hideIndicator key={value} value={value}>
              {webT(WHEN_LABEL_KEYS[value])}
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
      {preset.kind === "after" ? (
        <SnoozeDurationFields
          minutes={preset.minutes}
          onChange={(minutes) => onChange({ ...preset, minutes })}
        />
      ) : (
        <>
          <span className="text-xs text-muted-foreground">
            {webT("settings.general.snooze.atConnector")}
          </span>
          <SnoozeTimeFields time={preset.time} onChange={(time) => onChange({ ...preset, time })} />
        </>
      )}
    </div>
  );
}

function SnoozeTimeFields({ time, onChange }: { readonly time: string; readonly onChange: (time: string) => void }) {
  const t = useWebT();
  const [hour = "00", minute = "00"] = time.split(":");
  const formatter = uiDateTimeFormat({ hour: "numeric", minute: "2-digit" }, useWebLocale());
  const dateAt = (h: number, m: number) => new Date(2020, 0, 1, h, m);
  const parts = formatter.formatToParts(dateAt(Number(hour), Number(minute)));
  const usesDayPeriod = parts.some((part) => part.type === "dayPeriod");
  const period = Number(hour) >= 12 ? 12 : 0;
  const pad = (n: number) => String(n).padStart(2, "0");
  return <span className="inline-flex items-center text-sm" data-snooze-time="">
    {parts.map((part, index) => part.type === "hour" ? <select key={index} aria-label={t("settings.general.snooze.hourAria")} value={hour}
      className="rounded-sm border border-input bg-background text-foreground"
      onChange={(event) => onChange(`${event.currentTarget.value}:${minute}`)}>
      {Array.from({ length: usesDayPeriod ? 12 : 24 }, (_, i) => usesDayPeriod ? i + period : i).map((h) => <option key={h} value={pad(h)}>{formatter.formatToParts(dateAt(h, 0)).find((p) => p.type === "hour")?.value}</option>)}
    </select> : part.type === "minute" ? <select key={index} aria-label={t("settings.general.snooze.minuteAria")} value={minute}
      className="rounded-sm border border-input bg-background text-foreground"
      onChange={(event) => onChange(`${hour}:${event.currentTarget.value}`)}>
      {Array.from({ length: 60 }, (_, m) => <option key={m} value={pad(m)}>{formatter.formatToParts(dateAt(0, m)).find((p) => p.type === "minute")?.value}</option>)}
    </select> : part.type === "dayPeriod" ? <select key={index} aria-label={t("settings.general.snooze.periodAria")} value={String(period)}
      className="rounded-sm border border-input bg-background text-foreground"
      onChange={(event) => onChange(`${pad(Number(hour) % 12 + Number(event.currentTarget.value))}:${minute}`)}>
      {[0, 12].map((h) => <option key={h} value={h}>{formatter.formatToParts(dateAt(h, 0)).find((p) => p.type === "dayPeriod")?.value}</option>)}
    </select> : <span key={index}>{part.value}</span>)}
  </span>;
}

function SnoozeDurationFields(props: {
  readonly minutes: number;
  readonly onChange: (minutes: number) => void;
}) {
  const webT = useWebT();
  const [chosenUnit, setChosenUnit] = useState<DurationUnit>(() => splitMinutes(props.minutes).unit);
  const unit =
    props.minutes % UNIT_MINUTES[chosenUnit] === 0 ? chosenUnit : splitMinutes(props.minutes).unit;
  const amount = props.minutes / UNIT_MINUTES[unit];
  const maxAmount = Math.floor(MAX_SNOOZE_PRESET_MINUTES / UNIT_MINUTES[unit]);
  const [draft, setDraft] = useState<number | null>(amount);
  const [draftSource, setDraftSource] = useState(`${props.minutes}:${unit}`);
  if (draftSource !== `${props.minutes}:${unit}`) {
    setDraftSource(`${props.minutes}:${unit}`);
    setDraft(amount);
  }
  const unitKeys = amount === 1 ? SINGULAR_UNIT_KEYS : UNIT_KEYS;
  return (
    <>
      <NumberField
        size="sm"
        className="w-32"
        min={1}
        max={maxAmount}
        step={1}
        value={draft}
        onValueChange={setDraft}
        onValueCommitted={(value) => {
          if (value === null) {
            setDraft(amount);
            return;
          }
          const next = Math.min(maxAmount, Math.max(1, Math.round(value)));
          setDraft(next);
          if (next !== amount) props.onChange(next * UNIT_MINUTES[unit]);
        }}
      >
        <NumberFieldGroup>
          <NumberFieldDecrement aria-label={webT("settings.general.snooze.decreaseAria")} />
          <NumberFieldInput
            aria-label={webT("settings.general.snooze.amountAria")}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || isImeComposingEvent(event)) return;
              const input = event.currentTarget;
              input.blur();
              input.focus();
            }}
          />
          <NumberFieldIncrement aria-label={webT("settings.general.snooze.increaseAria")} />
        </NumberFieldGroup>
      </NumberField>
      <Select
        value={unit}
        items={DURATION_UNITS.map((value) => ({ value, label: webT(unitKeys[value]) }))}
        onValueChange={(value) => {
          if (value === "minutes" || value === "hours" || value === "days") {
            setChosenUnit(value);
            props.onChange(Math.min(amount * UNIT_MINUTES[value], MAX_SNOOZE_PRESET_MINUTES));
          }
        }}
      >
        <SelectTrigger size="sm" className="w-28" aria-label={webT("settings.general.snooze.unitAria")}>
          <SelectValue />
        </SelectTrigger>
        <SelectPopup>
          {DURATION_UNITS.map((value) => (
            <SelectItem hideIndicator key={value} value={value}>
              {webT(unitKeys[value])}
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
    </>
  );
}
