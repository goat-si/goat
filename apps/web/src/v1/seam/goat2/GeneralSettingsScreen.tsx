// GOAT 2's Settings > General page (P3-R + Wave 3-2):
// - Host-backed settings (crates/goat2-contracts/src/settings.rs HostSettings via watchSettings + update_settings):
//   newWorktreesStartFromOrigin, textGenerationModelSelection, and threadTitleInstructions.
// - Client-persisted General, Composer, and Confirmations settings (v1/seam/hooks/useSettings.ts ClientSettings):
//   ToolCallVisibilityRow, timestampFormat, Composer preferences (showSkillsInSlashMenu, composerRichTextEnabled,
//   sendShortcut, followUpBehavior), and thread Confirmations (confirmThreadUnpin, confirmThreadArchive,
//   confirmThreadDelete) are live; confirmQuit (Quit shortcut behavior) is persisted locally awaiting desktop shell wiring.
// - Host-backed Snooze & Usage-limit settings (generalSnoozePrefs.ts over HostSettings, C5-32; adapted from GOAT 1
//   SnoozeSettingsSections.tsx & SnoozePresetsSettings.tsx @916b5ccc1b2, MIT; docs/PROVENANCE.md): snoozePresets drive
//   the sidebar snooze menu button and the thread row menu; the two usage-limit switches are saved on the host (the
//   worker that acts on them is a later host slice).
import type { SnoozePresetSetting } from "@goat/contracts";
import {
  DEFAULT_CLIENT_SETTINGS,
  type QuitConfirmationMode,
  type TimestampFormat,
} from "@goat/contracts/settings";
import { resolveSnoozePreset, resolveSnoozePresets } from "@goat/client-runtime/state/thread-settled";
import { nativeLanguageName, SYSTEM_LANGUAGE } from "@goat/client-runtime/locales";
import { T, useGT } from "gt-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { isImeComposingEvent } from "../../../ui-state/ime.ts";
import {
  SettingResetButton,
  SettingsPageContainer,
  SettingsRow,
  SettingsSection,
} from "../../components/settings/settingsLayout";
import { ToolCallVisibilityRow } from "../../components/settings/ToolCallVisibilityRow";
import { CheckIcon, PlusIcon, XIcon } from "../../components/solar";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import {
  NumberField,
  NumberFieldDecrement,
  NumberFieldGroup,
  NumberFieldIncrement,
  NumberFieldInput,
} from "../../components/ui/number-field";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "../../components/ui/select";
import { Switch } from "../../components/ui/switch";
import { Textarea } from "../../components/ui/textarea";
import { toastManager } from "../../components/ui/toast";
import { useNowMinute } from "../../hooks/useNowMinute";
import { isMacPlatform } from "../../lib/utils";
import { formatShortTimestamp } from "../../timestampFormat";
import { SUPPORTED_LOCALES } from "../../i18n/locales";
import { useFormattingLocale } from "../../i18n/I18nProvider";
import { updateClientSettings, useClientSettings } from "../hooks/useSettings";
import {
  DEFAULT_HOST_SETTINGS,
  DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
  THREAD_TITLE_INSTRUCTIONS_MAX_UTF16,
  modelSelectionsEqual,
  normalizeTextGenerationSelection,
  useHostGeneralSettings,
  validateThreadTitleInstructions,
  type HostGeneralSettingsState,
} from "./generalSettingsHost";
import {
  DEFAULT_GENERAL_SNOOZE_SETTINGS,
  DEFAULT_SNOOZE_PRESETS,
  DURATION_UNITS,
  MAX_SNOOZE_PRESETS,
  MAX_SNOOZE_PRESET_MINUTES,
  UNIT_MINUTES,
  WHEN_LABELS,
  WHEN_VALUES,
  formatSnoozePresetLabel,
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
import { ModelChip } from "../../../providers/ModelChip.tsx";
import { FallbackToastProviders } from "./V1AppRootOverlay";

const TIMESTAMP_FORMAT_LABELS: Readonly<Record<TimestampFormat, string>> = {
  locale: "System default",
  "12-hour": "12-hour",
  "24-hour": "24-hour",
};

const QUIT_CONFIRMATION_MODE_LABELS: Readonly<Record<QuitConfirmationMode, string>> = {
  direct: "Quit immediately",
  hold: "Hold to quit",
  "double-click": "Press twice to quit",
};

const UNIT_LABELS: Readonly<Record<DurationUnit, string>> = {
  minutes: "minutes",
  hours: "hours",
  days: "days",
};

const SINGULAR_UNIT_LABELS: Readonly<Record<DurationUnit, string>> = {
  minutes: "minute",
  hours: "hour",
  days: "day",
};

const HOST_LOADING_MESSAGE = "Loading host settings…";
const HOST_UNAVAILABLE_MESSAGE = "Host settings are not available on this connection.";

function LocalOnlyNotice({ children }: { readonly children: string }) {
  return (
    <p
      data-local-preference-notice=""
      className="px-3 py-2 text-xs leading-relaxed text-muted-foreground sm:px-4"
    >
      {children}
    </p>
  );
}

export interface GeneralSettingsModelPickerSlotProps {
  readonly selection: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
  };
  readonly disabled: boolean;
  readonly onChange: (next: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
  }) => void;
}

export interface GeneralSettingsScreenProps {
  readonly renderModelPicker?: (props: GeneralSettingsModelPickerSlotProps) => ReactNode;
  readonly topSlot?: ReactNode;
  readonly afterGeneralSlot?: ReactNode;
  readonly confirmationsExtraRows?: ReactNode;
  readonly afterConfirmationsSlot?: ReactNode;
}

export function GeneralSettingsScreen({
  renderModelPicker,
  topSlot,
  afterGeneralSlot,
  confirmationsExtraRows,
  afterConfirmationsSlot,
}: GeneralSettingsScreenProps = {}) {
  const host = useHostGeneralSettings();
  return (
    <FallbackToastProviders>
      <SettingsPageContainer>
        {topSlot}
        <GeneralDisplaySection host={host} />
        {afterGeneralSlot}
        <ComposerSettingsSection />
        <SnoozeSettingsSections />
        <ProjectsAndWorktreesSection host={host} />
        <TextGenerationSection host={host} renderModelPicker={renderModelPicker} />
        <ConfirmationsSection extraRows={confirmationsExtraRows} />
        {afterConfirmationsSlot}
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}

function GeneralDisplaySection({ host }: { readonly host: HostGeneralSettingsState }) {
  const gt = useGT();
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const client = useOptionalHostClient();
  const [keepAwakeSupported, setKeepAwakeSupported] = useState<boolean | null>(null);
  useEffect(() => {
    // Unknown until this host's host_status answers; the reason shows only on an explicit false.
    setKeepAwakeSupported(null);
    return client?.watchKeepAwakeCapability(setKeepAwakeSupported);
  }, [client]);
  return (
    <SettingsSection id="general" title="General">
      <ToolCallVisibilityRow />
      <LanguageRow />
      {/* v1 KeepAwakeSetting.tsx:9-38 @ 916b5ccc1b2 */}
      <SettingsRow
        id="keep-awake-while-agents-work"
        title={gt("Keep awake while agents work")}
        description={gt("Prevent idle sleep during active runs on this machine. Closing a laptop lid can still put it to sleep.")}
        status={keepAwakeSupported === false ? gt("This machine can't keep itself awake.") : keepAwakeSupported === true ? host.errors.keepAwakeWhileAgentsWork : undefined}
        control={<Switch
          aria-label={gt("Keep awake while agents work")}
          checked={host.settings.keepAwakeWhileAgentsWork}
          disabled={!keepAwakeSupported || host.status !== "live" || host.saving.keepAwakeWhileAgentsWork}
          onCheckedChange={(checked) => void host.save("keepAwakeWhileAgentsWork", { keepAwakeWhileAgentsWork: Boolean(checked) })}
        />}
      />
      <SettingsRow
        id="time-format"
        title="Time format"
        description="System default follows your browser or OS clock preference. Applied to timelines, diff panels, and snooze menus."
        resetAction={
          timestampFormat !== DEFAULT_CLIENT_SETTINGS.timestampFormat ? (
            <SettingResetButton
              label="time format"
              onClick={() =>
                void updateClientSettings({
                  timestampFormat: DEFAULT_CLIENT_SETTINGS.timestampFormat,
                })
              }
            />
          ) : null
        }
        control={
          <Select
            value={timestampFormat}
            onValueChange={(value) => {
              if (value === "locale" || value === "12-hour" || value === "24-hour") {
                void updateClientSettings({ timestampFormat: value });
              }
            }}
          >
            <SelectTrigger size="sm" className="w-full sm:w-40" aria-label="Timestamp format">
              <SelectValue>{TIMESTAMP_FORMAT_LABELS[timestampFormat]}</SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {(["locale", "12-hour", "24-hour"] as const).map((value) => (
                <SelectItem key={value} hideIndicator value={value}>
                  {TIMESTAMP_FORMAT_LABELS[value]}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        }
      />
    </SettingsSection>
  );
}

/** Adapted from GOAT v1 apps/web/src/components/settings/ComposerSettingsSection.tsx @916b5ccc1b2. */
function ComposerSettingsSection() {
  const settings = useClientSettings();
  const platform = typeof navigator !== "undefined" ? navigator.platform : "";
  const modifierLabel = isMacPlatform(platform) ? "⌘" : "Ctrl";
  const sendShortcutOptions = [
    { value: "enter", label: "Enter" },
    { value: "mod-enter-multiline", label: `${modifierLabel} + Enter for multiline prompts` },
    { value: "mod-enter", label: `${modifierLabel} + Enter always` },
  ] as const;

  const followUpHint =
    settings.sendShortcut === "mod-enter-multiline"
      ? `Press ${modifierLabel} + Enter for single-line prompts or ${modifierLabel} + Shift + Enter for multiline prompts to do the opposite for one message.`
      : `Press ${modifierLabel}${settings.sendShortcut === "mod-enter" ? " + Shift" : ""} + Enter to do the opposite for one message.`;

  return (
    <SettingsSection id="composer-settings" title="Composer">
      <SettingsRow
        id="skills-in-slash-menu"
        title="Show skills in slash menu"
        description="Also include skills in the / command menu. Skills always appear when you type $."
        resetAction={
          settings.showSkillsInSlashMenu !== DEFAULT_CLIENT_SETTINGS.showSkillsInSlashMenu ? (
            <SettingResetButton
              label="skills in slash menu"
              onClick={() =>
                void updateClientSettings({
                  showSkillsInSlashMenu: DEFAULT_CLIENT_SETTINGS.showSkillsInSlashMenu,
                })
              }
            />
          ) : null
        }
        control={
          <Switch
            checked={settings.showSkillsInSlashMenu}
            onCheckedChange={(checked) =>
              void updateClientSettings({ showSkillsInSlashMenu: Boolean(checked) })
            }
            aria-label="Show skills in slash menu"
          />
        }
      />

      <SettingsRow
        id="composer-rich-text"
        title="Rich text composer"
        description="Show formatted Markdown as you type."
        resetAction={
          settings.composerRichTextEnabled !== DEFAULT_CLIENT_SETTINGS.composerRichTextEnabled ? (
            <SettingResetButton
              label="rich text composer"
              onClick={() =>
                void updateClientSettings({
                  composerRichTextEnabled: DEFAULT_CLIENT_SETTINGS.composerRichTextEnabled,
                })
              }
            />
          ) : null
        }
        control={
          <Switch
            checked={settings.composerRichTextEnabled}
            onCheckedChange={(checked) =>
              void updateClientSettings({ composerRichTextEnabled: Boolean(checked) })
            }
            aria-label="Rich text composer"
          />
        }
      />

      <SettingsRow
        id="send-shortcut"
        title="Send shortcut"
        description="Choose when Enter sends a prompt or inserts a new line."
        resetAction={
          settings.sendShortcut !== DEFAULT_CLIENT_SETTINGS.sendShortcut ? (
            <SettingResetButton
              label="send shortcut"
              onClick={() =>
                void updateClientSettings({ sendShortcut: DEFAULT_CLIENT_SETTINGS.sendShortcut })
              }
            />
          ) : null
        }
        control={
          <Select
            value={settings.sendShortcut}
            onValueChange={(value) => {
              const option = sendShortcutOptions.find((candidate) => candidate.value === value);
              if (option) void updateClientSettings({ sendShortcut: option.value });
            }}
          >
            <SelectTrigger
              size="sm"
              className="w-auto min-w-0 max-w-full"
              aria-label="Send shortcut"
            >
              <SelectValue>
                {sendShortcutOptions.find((option) => option.value === settings.sendShortcut)?.label}
              </SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {sendShortcutOptions.map((option) => (
                <SelectItem key={option.value} value={option.value}>
                  <span className="flex items-center justify-between gap-4">
                    {option.label}
                    {settings.sendShortcut === option.value && <CheckIcon aria-hidden="true" />}
                  </span>
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        }
      />

      <SettingsRow
        id="follow-up-behavior"
        title="Follow-up behavior"
        description={`Queue follow-ups while the agent runs or steer the current run. ${followUpHint}`}
        resetAction={
          settings.followUpBehavior !== DEFAULT_CLIENT_SETTINGS.followUpBehavior ? (
            <SettingResetButton
              label="follow-up behavior"
              onClick={() =>
                void updateClientSettings({
                  followUpBehavior: DEFAULT_CLIENT_SETTINGS.followUpBehavior,
                })
              }
            />
          ) : null
        }
        control={
          <Select
            value={settings.followUpBehavior}
            onValueChange={(value) => {
              if (value === "queue" || value === "steer") {
                void updateClientSettings({ followUpBehavior: value });
              }
            }}
          >
            <SelectTrigger size="sm" className="w-auto min-w-0" aria-label="Follow-up behavior">
              <SelectValue>{settings.followUpBehavior === "queue" ? "Queue" : "Steer"}</SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              <SelectItem value="queue">Queue</SelectItem>
              <SelectItem value="steer">Steer</SelectItem>
            </SelectPopup>
          </Select>
        }
      />
    </SettingsSection>
  );
}

/** v1 SettingsPanels.tsx:838-880 @916b5ccc1b2 (Display > Language, just above Time format): "System default" follows the
 * browser languages, the others are shown in their own language; the runtime (src/v1/i18n) applies the choice. */
function LanguageRow() {
  const gt = useGT();
  const language = useClientSettings((s) => s.language);
  const languageValue = SUPPORTED_LOCALES.includes(language) ? language : SYSTEM_LANGUAGE;
  return (
    <SettingsRow
      id="language"
      title={gt("Language")}
      description={<T>System default follows your browser or OS language.</T>}
      resetAction={
        language !== DEFAULT_CLIENT_SETTINGS.language ? (
          <SettingResetButton
            label={gt("language")}
            onClick={() => void updateClientSettings({ language: DEFAULT_CLIENT_SETTINGS.language })}
          />
        ) : null
      }
      control={
        <Select
          value={languageValue}
          onValueChange={(value) => {
            if (value) void updateClientSettings({ language: value });
          }}
        >
          <SelectTrigger size="sm" className="w-full sm:w-40" aria-label={gt("Language")}>
            <SelectValue>
              {languageValue === SYSTEM_LANGUAGE ? gt(TIMESTAMP_FORMAT_LABELS.locale) : nativeLanguageName(languageValue)}
            </SelectValue>
          </SelectTrigger>
          <SelectPopup align="end" alignItemWithTrigger={false}>
            <SelectItem hideIndicator value={SYSTEM_LANGUAGE}>
              {gt(TIMESTAMP_FORMAT_LABELS.locale)}
            </SelectItem>
            {SUPPORTED_LOCALES.map((locale) => (
              <SelectItem hideIndicator key={locale} value={locale}>
                {nativeLanguageName(locale)}
              </SelectItem>
            ))}
          </SelectPopup>
        </Select>
      }
    />
  );
}

/** Adapted from GOAT v1 SnoozeSettingsSections.tsx & SnoozePresetsSettings.tsx @916b5ccc1b2. */
function SnoozeSettingsSections() {
  // Host-backed (C5-32): the values are the host's; a save goes through update_settings.
  const snoozeStore = useSnoozeSettingsStore();
  const snooze = snoozeStore.settings;
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const hostStatus =
    snoozeStore.status === "loading" ? HOST_LOADING_MESSAGE : snoozeStore.status === "unavailable" ? HOST_UNAVAILABLE_MESSAGE : null;

  const persistSnoozePatch = (patch: Partial<GeneralSnoozeSettings>, description: string): boolean => {
    const refused = (message: string) => toastManager.add({ type: "error", title: "Setting not saved", description: message });
    const ok = updateSnoozeSettings(patch, refused);
    if (!ok) refused(hostStatus ?? description);
    return ok;
  };

  return (
    <>
      <SettingsSection id="snooze" title="Snooze">
        {hostStatus ? <LocalOnlyNotice>{hostStatus}</LocalOnlyNotice> : null}
        {snoozeStore.unknownPresetCount > 0 ? (
          <LocalOnlyNotice>
            {snoozeStore.unknownPresetCount === 1
              ? "One snooze option was set by a newer version of GOAT and is not shown here. Changing the options below removes it."
              : String(snoozeStore.unknownPresetCount) + " snooze options were set by a newer version of GOAT and are not shown here. Changing the options below removes them."}
          </LocalOnlyNotice>
        ) : null}
        <SnoozePresetsRow
          presets={snooze.snoozePresets}
          timestampFormat={timestampFormat}
          onChange={(nextPresets) =>
            persistSnoozePatch(
              { snoozePresets: nextPresets },
              "Could not save snooze options.",
            )
          }
        />
      </SettingsSection>

      <SettingsSection id="usage-limits" title="Usage limits">
        <SettingsRow
          id="auto-resume-limited-threads"
          title="Resume after usage limits"
          description="Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread."
          resetAction={
            snooze.autoResumeLimitedThreads !==
            DEFAULT_GENERAL_SNOOZE_SETTINGS.autoResumeLimitedThreads ? (
              <SettingResetButton
                label="resume after usage limits"
                onClick={() =>
                  persistSnoozePatch(
                    {
                      autoResumeLimitedThreads:
                        DEFAULT_GENERAL_SNOOZE_SETTINGS.autoResumeLimitedThreads,
                    },
                    "Could not save the usage-limit resume setting.",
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
                  "Could not save the usage-limit resume setting.",
                )
              }
              aria-label="Resume after usage limits"
            />
          }
        />
        <SettingsRow
          id="snooze-limited-threads"
          title="Snooze until limits reset"
          description="Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset."
          resetAction={
            snooze.snoozeLimitedThreads !== DEFAULT_GENERAL_SNOOZE_SETTINGS.snoozeLimitedThreads ? (
              <SettingResetButton
                label="snooze until limits reset"
                onClick={() =>
                  persistSnoozePatch(
                    { snoozeLimitedThreads: DEFAULT_GENERAL_SNOOZE_SETTINGS.snoozeLimitedThreads },
                    "Could not save the usage-limit snooze setting.",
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
                  "Could not save the usage-limit snooze setting.",
                )
              }
              aria-label="Snooze until limits reset"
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
  const presetsRef = useRef<ReadonlyArray<SnoozePresetSetting>>(props.presets);
  const keysRef = useRef<ReadonlyArray<number>>(activeKeys);
  presetsRef.current = props.presets;
  keysRef.current = activeKeys;

  const commitPresets = (
    nextPresets: ReadonlyArray<SnoozePresetSetting>,
    nextKeys: ReadonlyArray<number> = keysRef.current,
  ) => {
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
    if (resolved === null) return { tone: "muted", text: "Passed for today" };
    if (seenIds.has(resolved.id)) return { tone: "muted", text: "Duplicate of an option above" };
    if (seenWakes.has(resolved.snoozedUntil)) {
      return { tone: "muted", text: "Same time as an option above" };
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
      title="Snooze options"
      description="Choices in every snooze menu, listed soonest first. Weekdays mean the next one after today."
      resetAction={
        snoozePresetsChanged(props.presets) ? (
          <SettingResetButton
            label="snooze options"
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
              aria-label={`Snooze option ${index + 1}`}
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
                  aria-label={`Remove snooze option ${index + 1}`}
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
            ? "Menus offer only Custom…"
            : `Menu now: ${menuOrder.join(" · ")}`}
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
            Add option
          </Button>
          {props.presets.length >= MAX_SNOOZE_PRESETS ? (
            <span className="ps-2 text-xs text-muted-foreground">
              {`Up to ${MAX_SNOOZE_PRESETS} options`}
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
  const { preset, onChange } = props;
  const when = preset.kind === "after" ? "after" : preset.day;
  const [memory, setMemory] = useState({ minutes: 60, time: "09:00" });

  return (
    <div className="flex items-center gap-2">
      <Select
        value={when}
        items={WHEN_VALUES.map((value) => ({ value, label: WHEN_LABELS[value] }))}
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
        <SelectTrigger size="sm" className="w-32" aria-label="When">
          <SelectValue />
        </SelectTrigger>
        <SelectPopup>
          {WHEN_VALUES.map((value) => (
            <SelectItem hideIndicator key={value} value={value}>
              {WHEN_LABELS[value]}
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
          <span className="text-xs text-muted-foreground">at</span>
          <Input
            nativeInput
            size="sm"
            type="time"
            className="w-32"
            aria-label="Time"
            value={preset.time}
            onChange={(event) => {
              if (/^\d{2}:\d{2}$/.test(event.target.value)) {
                onChange({ ...preset, time: event.target.value });
              }
            }}
          />
        </>
      )}
    </div>
  );
}

function SnoozeDurationFields(props: {
  readonly minutes: number;
  readonly onChange: (minutes: number) => void;
}) {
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
  const unitLabels = amount === 1 ? SINGULAR_UNIT_LABELS : UNIT_LABELS;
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
          <NumberFieldDecrement aria-label="Decrease" />
          <NumberFieldInput
            aria-label="Amount"
            onKeyDown={(event) => {
              if (event.key !== "Enter" || isImeComposingEvent(event)) return;
              const input = event.currentTarget;
              input.blur();
              input.focus();
            }}
          />
          <NumberFieldIncrement aria-label="Increase" />
        </NumberFieldGroup>
      </NumberField>
      <Select
        value={unit}
        items={DURATION_UNITS.map((value) => ({ value, label: unitLabels[value] }))}
        onValueChange={(value) => {
          if (value === "minutes" || value === "hours" || value === "days") {
            setChosenUnit(value);
            props.onChange(Math.min(amount * UNIT_MINUTES[value], MAX_SNOOZE_PRESET_MINUTES));
          }
        }}
      >
        <SelectTrigger size="sm" className="w-28" aria-label="Unit">
          <SelectValue />
        </SelectTrigger>
        <SelectPopup>
          {DURATION_UNITS.map((value) => (
            <SelectItem hideIndicator key={value} value={value}>
              {unitLabels[value]}
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
    </>
  );
}

/** Wired to live HostSettings.newWorktreesStartFromOrigin via update_settings. */
function ProjectsAndWorktreesSection({ host }: { readonly host: HostGeneralSettingsState }) {
  const notLive = host.status !== "live";
  const loading = host.status === "loading";
  const unavailable = host.status === "unavailable";
  const saving = host.saving.newWorktreesStartFromOrigin === true;
  const error = host.errors.newWorktreesStartFromOrigin ?? null;
  const checked = host.settings.newWorktreesStartFromOrigin;

  const commit = (value: boolean) => {
    void host
      .save("newWorktreesStartFromOrigin", { newWorktreesStartFromOrigin: value })
      .then((outcome) => {
        if (!outcome.ok) {
          toastManager.add({
            type: "error",
            title: "Setting not saved",
            description: outcome.error,
          });
        }
      });
  };

  return (
    <SettingsSection id="projects-and-threads" title="Projects and worktrees">
      <SettingsRow
        id="start-from-origin"
        title="Start new worktrees from remote by default"
        description="Uses the latest commit of the base branch’s tracked remote branch, even if its name differs. Otherwise uses the same-named branch on origin. Uses your local branch if that remote branch is missing."
        status={
          error ? (
            <span role="alert" className="text-destructive-foreground">
              {error}
            </span>
          ) : loading ? (
            HOST_LOADING_MESSAGE
          ) : unavailable ? (
            HOST_UNAVAILABLE_MESSAGE
          ) : null
        }
        resetAction={
          !notLive && checked !== DEFAULT_HOST_SETTINGS.newWorktreesStartFromOrigin ? (
            <SettingResetButton
              label="new worktrees start from remote"
              disabled={saving}
              onClick={() => commit(DEFAULT_HOST_SETTINGS.newWorktreesStartFromOrigin)}
            />
          ) : null
        }
        control={
          <Switch
            checked={checked}
            disabled={notLive || saving}
            onCheckedChange={(next) => commit(Boolean(next))}
            aria-label="Start new worktrees from remote by default"
          />
        }
      />
    </SettingsSection>
  );
}

/** Wired to live HostSettings.textGenerationModelSelection & threadTitleInstructions via update_settings. */
function TextGenerationSection({
  host,
  renderModelPicker,
}: {
  readonly host: HostGeneralSettingsState;
  readonly renderModelPicker?: ((props: GeneralSettingsModelPickerSlotProps) => ReactNode) | undefined;
}) {
  const notLive = host.status !== "live";
  const loading = host.status === "loading";
  const unavailable = host.status === "unavailable";
  const modelSaving = host.saving.textGenerationModelSelection === true;
  const modelError = host.errors.textGenerationModelSelection ?? null;
  const selection = host.settings.textGenerationModelSelection;
  const isModelDirty = !modelSelectionsEqual(selection, DEFAULT_TEXT_GENERATION_MODEL_SELECTION);

  const commitModel = (next: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
  }) => {
    const normalized = normalizeTextGenerationSelection(next);
    void host
      .save("textGenerationModelSelection", { textGenerationModelSelection: normalized })
      .then((outcome) => {
        if (!outcome.ok) {
          toastManager.add({
            type: "error",
            title: "Text generation model not saved",
            description: outcome.error,
          });
        }
      });
  };

  const resetModel = () => {
    void host
      .save("textGenerationModelSelection", {
        textGenerationModelSelection: DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
      })
      .then((outcome) => {
        if (!outcome.ok) {
          toastManager.add({
            type: "error",
            title: "Text generation model not saved",
            description: outcome.error,
          });
        }
      });
  };

  const pickerDisabled = notLive || modelSaving;

  return (
    <SettingsSection id="text-generation" title="Text generation" className="relative z-10">
      <SettingsRow
        id="text-generation-model"
        className="relative z-20"
        title="Text generation model"
        description="Used for background text generation such as new and regenerated thread titles on this host."
        status={
          modelError ? (
            <span role="alert" className="text-destructive-foreground">
              {modelError}
            </span>
          ) : loading ? (
            HOST_LOADING_MESSAGE
          ) : unavailable ? (
            HOST_UNAVAILABLE_MESSAGE
          ) : null
        }
        resetAction={
          !notLive && isModelDirty ? (
            <SettingResetButton
              label="text generation model"
              disabled={modelSaving}
              onClick={resetModel}
            />
          ) : null
        }
        control={
          <div className="flex flex-wrap items-center justify-end gap-1.5">
            {renderModelPicker ? (
              renderModelPicker({
                selection,
                disabled: pickerDisabled,
                onChange: commitModel,
              })
            ) : (
              <ModelChip
                variant="field"
                popupAlign="end"
                selection={selection}
                label="Text generation"
                disabled={pickerDisabled}
                onChange={commitModel}
              />
            )}
          </div>
        }
      />

      <ThreadTitleInstructionsRow host={host} />
    </SettingsSection>
  );
}

/** Adapted from GOAT v1 ThreadTitleInstructionsSettings.tsx @916b5ccc1b2, wired to HostSettings.threadTitleInstructions. */
function ThreadTitleInstructionsRow({ host }: { readonly host: HostGeneralSettingsState }) {
  const notLive = host.status !== "live";
  const loading = host.status === "loading";
  const unavailable = host.status === "unavailable";
  const saving = host.saving.threadTitleInstructions === true;
  const hostError = host.errors.threadTitleInstructions ?? null;
  const saved = host.settings.threadTitleInstructions;

  const [draft, setDraft] = useState(saved);
  const [draftSource, setDraftSource] = useState(saved);
  const [validationError, setValidationError] = useState<string | null>(null);

  if (draftSource !== saved) {
    setDraftSource(saved);
    setDraft(saved);
    setValidationError(null);
  }

  const trimmedLength = draft.trim().length;
  const overLimit = trimmedLength > THREAD_TITLE_INSTRUCTIONS_MAX_UTF16;
  const statusError = validationError ?? hostError;

  const commit = async (
    raw: string,
  ): Promise<{ readonly ok: true } | { readonly ok: false; readonly error: string }> => {
    const checked = validateThreadTitleInstructions(raw);
    if (!checked.ok) {
      setValidationError(checked.error);
      return checked;
    }
    setValidationError(null);
    if (checked.value === saved) return { ok: true };
    const outcome = await host.save("threadTitleInstructions", {
      threadTitleInstructions: checked.value,
    });
    if (!outcome.ok) {
      toastManager.add({
        type: "error",
        title: "Thread title instructions not saved",
        description: outcome.error,
      });
    }
    return outcome;
  };

  const handleReset = () => {
    void commit("").then((outcome) => {
      if (outcome.ok) {
        setDraft("");
        setValidationError(null);
      }
    });
  };

  return (
    <SettingsRow
      id="thread-title-instructions"
      title="Thread title instructions"
      description="Appended to the prompt for new and regenerated thread titles."
      status={
        statusError ? (
          <span role="alert" className="text-destructive-foreground">
            {statusError}
          </span>
        ) : loading ? (
          HOST_LOADING_MESSAGE
        ) : unavailable ? (
          HOST_UNAVAILABLE_MESSAGE
        ) : null
      }
      resetAction={
        !notLive && (saved !== "" || draft.trim() !== "") ? (
          // Prevent mousedown from blurring the textarea before Reset's click runs,
          // so clicking Reset clears to "" instead of racing a blur-save of the edited draft.
          <span onMouseDown={(event) => event.preventDefault()}>
            <SettingResetButton
              label="thread title instructions"
              disabled={saving}
              onClick={handleReset}
            />
          </span>
        ) : null
      }
    >
      <div className="mt-3 max-w-2xl pb-3.5">
        <Textarea
          aria-label="Thread title instructions"
          rows={4}
          disabled={notLive || saving}
          value={draft}
          placeholder="Keep titles to a few words. Lead with the main subject."
          onChange={(event) => {
            const next = event.target.value;
            setDraft(next);
            const checked = validateThreadTitleInstructions(next);
            setValidationError(checked.ok ? null : checked.error);
          }}
          onBlur={(event) => {
            if (saving || notLive) return;
            void commit(event.target.value);
          }}
        />
        {trimmedLength > 0 ? (
          <div className="mt-1 flex justify-end text-xs text-muted-foreground tabular-nums">
            <span className={overLimit ? "text-destructive-foreground" : undefined}>
              {`${trimmedLength} / ${THREAD_TITLE_INSTRUCTIONS_MAX_UTF16}`}
            </span>
          </div>
        ) : null}
      </div>
    </SettingsRow>
  );
}

/** Adapted from GOAT v1 SettingsPanels.tsx Confirmations section @916b5ccc1b2 (client settings). */
function ConfirmationsSection({ extraRows }: { readonly extraRows?: ReactNode }) {
  const settings = useClientSettings();
  return (
    <SettingsSection id="confirmations" title="Confirmations">
      <LocalOnlyNotice>
        Saved locally on this device. Quit shortcut behavior is stored now and awaiting desktop shell wiring.
      </LocalOnlyNotice>
      <SettingsRow
        id="unpin-confirmation"
        title="Confirm thread unpinning"
        description="Ask before unpinning a thread from the pinned section."
        resetAction={
          settings.confirmThreadUnpin !== DEFAULT_CLIENT_SETTINGS.confirmThreadUnpin ? (
            <SettingResetButton
              label="unpin confirmation"
              onClick={() =>
                void updateClientSettings({
                  confirmThreadUnpin: DEFAULT_CLIENT_SETTINGS.confirmThreadUnpin,
                })
              }
            />
          ) : null
        }
        control={
          <Switch
            checked={settings.confirmThreadUnpin}
            onCheckedChange={(checked) =>
              void updateClientSettings({ confirmThreadUnpin: Boolean(checked) })
            }
            aria-label="Confirm thread unpinning"
          />
        }
      />

      <SettingsRow
        id="archive-confirmation"
        title="Confirm thread archiving"
        description="Require a second click on the inline archive action before a thread is archived."
        resetAction={
          settings.confirmThreadArchive !== DEFAULT_CLIENT_SETTINGS.confirmThreadArchive ? (
            <SettingResetButton
              label="archive confirmation"
              onClick={() =>
                void updateClientSettings({
                  confirmThreadArchive: DEFAULT_CLIENT_SETTINGS.confirmThreadArchive,
                })
              }
            />
          ) : null
        }
        control={
          <Switch
            checked={settings.confirmThreadArchive}
            onCheckedChange={(checked) =>
              void updateClientSettings({ confirmThreadArchive: Boolean(checked) })
            }
            aria-label="Confirm thread archiving"
          />
        }
      />

      <SettingsRow
        id="delete-confirmation"
        title="Confirm thread deletion"
        description="Ask before deleting a thread and its chat history."
        resetAction={
          settings.confirmThreadDelete !== DEFAULT_CLIENT_SETTINGS.confirmThreadDelete ? (
            <SettingResetButton
              label="delete confirmation"
              onClick={() =>
                void updateClientSettings({
                  confirmThreadDelete: DEFAULT_CLIENT_SETTINGS.confirmThreadDelete,
                })
              }
            />
          ) : null
        }
        control={
          <Switch
            checked={settings.confirmThreadDelete}
            onCheckedChange={(checked) =>
              void updateClientSettings({ confirmThreadDelete: Boolean(checked) })
            }
            aria-label="Confirm thread deletion"
          />
        }
      />

      {extraRows}

      <SettingsRow
        id="quit-confirmation"
        title="Quit shortcut behavior"
        description="Hold mode also quits on two quick presses."
        resetAction={
          settings.confirmQuit !== DEFAULT_CLIENT_SETTINGS.confirmQuit ? (
            <SettingResetButton
              label="quit shortcut behavior"
              onClick={() =>
                void updateClientSettings({ confirmQuit: DEFAULT_CLIENT_SETTINGS.confirmQuit })
              }
            />
          ) : null
        }
        control={
          <Select
            value={settings.confirmQuit}
            onValueChange={(value) => {
              if (value === "direct" || value === "hold" || value === "double-click") {
                void updateClientSettings({ confirmQuit: value });
              }
            }}
          >
            <SelectTrigger size="sm" className="w-full sm:w-44" aria-label="Quit shortcut behavior">
              <SelectValue>{QUIT_CONFIRMATION_MODE_LABELS[settings.confirmQuit]}</SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {(["direct", "hold", "double-click"] as const).map((value) => (
                <SelectItem key={value} hideIndicator value={value}>
                  {QUIT_CONFIRMATION_MODE_LABELS[value]}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        }
      />
    </SettingsSection>
  );
}
