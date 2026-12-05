import { HostErrorText } from "../../../i18n/HostErrorText";
// GOAT 2's Settings > General page (P3-R + Wave 3-2):
// - Host-backed settings (crates/goat2-contracts/src/settings.rs HostSettings via watchSettings + update_settings):
//   newWorktreesStartFromOrigin, textGenerationModelSelection, and threadTitleInstructions.
// - Client-persisted General, Composer, and Confirmations settings (v1/seam/hooks/useSettings.ts ClientSettings):
//   ToolCallVisibilityRow, timestampFormat, Composer preferences (showSkillsInSlashMenu, composerRichTextEnabled,
//   sendShortcut, followUpBehavior), and thread Confirmations (confirmThreadUnpin, confirmThreadArchive,
//   confirmThreadDelete) are live; confirmQuit (Quit shortcut behavior) is persisted locally for desktop app support.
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
import { useWebT, type WebTranslationKey } from "../../../i18n/index.ts";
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
import { ModelChip } from "../../../providers/ModelChip.tsx";
import { RemoteProvidersScope } from "../../../providers/RemoteProvidersScope.tsx";
import { FallbackToastProviders } from "./V1AppRootOverlay";

const TIMESTAMP_FORMAT_KEYS: Readonly<Record<TimestampFormat, WebTranslationKey>> = {
  locale: "settings.general.timeFormat.locale",
  "12-hour": "settings.general.timeFormat.12hour",
  "24-hour": "settings.general.timeFormat.24hour",
};

const QUIT_CONFIRMATION_MODE_KEYS: Readonly<Record<QuitConfirmationMode, WebTranslationKey>> = {
  direct: "settings.general.confirmations.quitDirect",
  hold: "settings.general.confirmations.quitHold",
  "double-click": "settings.general.confirmations.quitDoubleClick",
};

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
        <SnoozeSettingsSections host={host} />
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
  const webT = useWebT();
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const client = useOptionalHostClient();
  const [keepAwakeSupported, setKeepAwakeSupported] = useState<boolean | null>(null);
  useEffect(() => {
    // Unknown until this host's host_status answers; the reason shows only on an explicit false.
    setKeepAwakeSupported(null);
    return client?.watchKeepAwakeCapability(setKeepAwakeSupported);
  }, [client]);
  return (
    <SettingsSection id="general" title={webT("settings.section.general")}>
      <ToolCallVisibilityRow />
      <LanguageRow />
      {/* v1 KeepAwakeSetting.tsx:9-38 @ 916b5ccc1b2 */}
      <SettingsRow
        id="keep-awake-while-agents-work"
        title={gt("Keep awake while agents work")}
        description={webT("settings.general.keepAwake.description")}
        status={
          !host.isRemoteScope && keepAwakeSupported === false
            ? webT("settings.general.keepAwake.unsupported")
            : host.errors.keepAwakeWhileAgentsWork ??
              (host.status === "unavailable" ? host.unavailableReason ?? undefined : undefined)
        }
        control={<Switch
          aria-label={gt("Keep awake while agents work")}
          checked={host.settings.keepAwakeWhileAgentsWork}
          disabled={(!host.isRemoteScope && !keepAwakeSupported) || host.status !== "live" || host.saving.keepAwakeWhileAgentsWork}
          onCheckedChange={(checked) => void host.save("keepAwakeWhileAgentsWork", { keepAwakeWhileAgentsWork: Boolean(checked) })}
        />}
      />
      <SettingsRow
        id="visuals-allow-cdn"
        title={webT("settings.general.visualsAllowCdn.title")}
        description={webT("settings.general.visualsAllowCdn.description")}
        status={
          host.errors.visuals ??
          (host.status === "unavailable" ? host.unavailableReason ?? undefined : undefined)
        }
        control={
          <Switch
            aria-label={webT("settings.general.visualsAllowCdn.title")}
            checked={host.settings.visuals?.allowCdn ?? false}
            disabled={host.status !== "live" || host.saving.visuals}
            onCheckedChange={(checked) =>
              void host.save("visuals", { visuals: { allowCdn: Boolean(checked) } })
            }
          />
        }
      />
      <SettingsRow
        id="time-format"
        title={webT("settings.general.timeFormat.title")}
        description={webT("settings.general.timeFormat.description")}
        resetAction={
          timestampFormat !== DEFAULT_CLIENT_SETTINGS.timestampFormat ? (
            <SettingResetButton
              label={webT("settings.general.timeFormat.resetLabel")}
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
            <SelectTrigger
              size="sm"
              className="w-full sm:w-40"
              aria-label={webT("settings.general.timeFormat.ariaLabel")}
            >
              <SelectValue>{webT(TIMESTAMP_FORMAT_KEYS[timestampFormat])}</SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {(["locale", "12-hour", "24-hour"] as const).map((value) => (
                <SelectItem key={value} hideIndicator value={value}>
                  {webT(TIMESTAMP_FORMAT_KEYS[value])}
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
  const webT = useWebT();
  const settings = useClientSettings();
  const platform = typeof navigator !== "undefined" ? navigator.platform : "";
  const modifierLabel = isMacPlatform(platform) ? "⌘" : "Ctrl";
  const sendShortcutOptions = [
    { value: "enter", label: webT("settings.general.composer.sendShortcutEnter") },
    {
      value: "mod-enter-multiline",
      label: webT("settings.general.composer.sendShortcutModMultiline", {
        modifier: modifierLabel,
      }),
    },
    {
      value: "mod-enter",
      label: webT("settings.general.composer.sendShortcutModAlways", { modifier: modifierLabel }),
    },
  ] as const;

  const followUpHint =
    settings.sendShortcut === "mod-enter-multiline"
      ? webT("settings.general.composer.followUpHintMultiline", { modifier: modifierLabel })
      : settings.sendShortcut === "mod-enter"
        ? webT("settings.general.composer.followUpHintModAlways", { modifier: modifierLabel })
        : webT("settings.general.composer.followUpHintSingle", { modifier: modifierLabel });

  return (
    <SettingsSection id="composer-settings" title={webT("settings.general.section.composer")}>
      <SettingsRow
        id="skills-in-slash-menu"
        title={webT("settings.general.composer.skillsTitle")}
        description={webT("settings.general.composer.skillsDescription")}
        resetAction={
          settings.showSkillsInSlashMenu !== DEFAULT_CLIENT_SETTINGS.showSkillsInSlashMenu ? (
            <SettingResetButton
              label={webT("settings.general.composer.skillsResetLabel")}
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
            aria-label={webT("settings.general.composer.skillsTitle")}
          />
        }
      />

      <SettingsRow
        id="composer-rich-text"
        title={webT("settings.general.composer.richTextTitle")}
        description={webT("settings.general.composer.richTextDescription")}
        resetAction={
          settings.composerRichTextEnabled !== DEFAULT_CLIENT_SETTINGS.composerRichTextEnabled ? (
            <SettingResetButton
              label={webT("settings.general.composer.richTextResetLabel")}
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
            aria-label={webT("settings.general.composer.richTextTitle")}
          />
        }
      />

      <SettingsRow
        id="send-shortcut"
        title={webT("settings.general.composer.sendShortcutTitle")}
        description={webT("settings.general.composer.sendShortcutDescription")}
        resetAction={
          settings.sendShortcut !== DEFAULT_CLIENT_SETTINGS.sendShortcut ? (
            <SettingResetButton
              label={webT("settings.general.composer.sendShortcutResetLabel")}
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
              aria-label={webT("settings.general.composer.sendShortcutTitle")}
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
        title={webT("settings.general.composer.followUpTitle")}
        description={webT("settings.general.composer.followUpDescription", { hint: followUpHint })}
        resetAction={
          settings.followUpBehavior !== DEFAULT_CLIENT_SETTINGS.followUpBehavior ? (
            <SettingResetButton
              label={webT("settings.general.composer.followUpResetLabel")}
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
            <SelectTrigger
              size="sm"
              className="w-auto min-w-0"
              aria-label={webT("settings.general.composer.followUpTitle")}
            >
              <SelectValue>
                {settings.followUpBehavior === "queue"
                  ? webT("settings.general.composer.followUpQueue")
                  : webT("settings.general.composer.followUpSteer")}
              </SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              <SelectItem value="queue">
                {webT("settings.general.composer.followUpQueue")}
              </SelectItem>
              <SelectItem value="steer">
                {webT("settings.general.composer.followUpSteer")}
              </SelectItem>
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
              {languageValue === SYSTEM_LANGUAGE ? gt("System default") : nativeLanguageName(languageValue)}
            </SelectValue>
          </SelectTrigger>
          <SelectPopup align="end" alignItemWithTrigger={false}>
            <SelectItem hideIndicator value={SYSTEM_LANGUAGE}>
              {gt("System default")}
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
function SnoozeSettingsSections({ host }: { readonly host: HostGeneralSettingsState }) {
  const webT = useWebT();
  // Host-backed (C5-32): local scope uses the global snooze store; remote and "All environments" scopes
  // read/write through the scoped host settings feed so edits apply only to the chosen machine(s).
  const snoozeStore = useSnoozeSettingsStore();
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
    : snoozeStore.settings;
  const effectiveStatus = useScopedFeed ? host.status : snoozeStore.status;
  const unknownPresetCount = useScopedFeed
    ? scopedNarrowed.unknownCount
    : snoozeStore.unknownPresetCount;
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
        description: message,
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
  const { preset, onChange } = props;
  const when = preset.kind === "after" ? "after" : preset.day;
  const [memory, setMemory] = useState({ minutes: 60, time: "09:00" });

  return (
    <div className="flex items-center gap-2">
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
          <Input
            nativeInput
            size="sm"
            type="time"
            className="w-32"
            aria-label={webT("settings.general.snooze.timeAria")}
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

/** Wired to live HostSettings.newWorktreesStartFromOrigin via update_settings. */
function ProjectsAndWorktreesSection({ host }: { readonly host: HostGeneralSettingsState }) {
  const webT = useWebT();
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
        if (!outcome.ok && !outcome.toastFired) {
          toastManager.add({
            type: "error",
            title: webT("settings.general.toast.notSaved"),
            description: outcome.error,
          });
        }
      });
  };

  return (
    <SettingsSection
      id="projects-and-threads"
      title={webT("settings.general.section.projectsWorktrees")}
    >
      <SettingsRow
        id="start-from-origin"
        title={webT("settings.general.worktrees.startFromOriginTitle")}
        description={webT("settings.general.worktrees.startFromOriginDescription")}
        status={
          error ? (
            <span role="alert" className="text-destructive-foreground">
              {error}
            </span>
          ) : loading ? (
            webT("settings.general.hostLoading")
          ) : unavailable ? (
            host.unavailableReason ?? webT("settings.general.hostUnavailable")
          ) : null
        }
        resetAction={
          !notLive && checked !== DEFAULT_HOST_SETTINGS.newWorktreesStartFromOrigin ? (
            <SettingResetButton
              label={webT("settings.general.worktrees.startFromOriginResetLabel")}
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
            aria-label={webT("settings.general.worktrees.startFromOriginTitle")}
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
  const webT = useWebT();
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
        if (!outcome.ok && !outcome.toastFired) {
          toastManager.add({
            type: "error",
            title: webT("settings.general.textGeneration.modelNotSaved"),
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
        if (!outcome.ok && !outcome.toastFired) {
          toastManager.add({
            type: "error",
            title: webT("settings.general.textGeneration.modelNotSaved"),
            description: outcome.error,
          });
        }
      });
  };

  const pickerDisabled = notLive || modelSaving;

  return (
    <SettingsSection
      id="text-generation"
      title={webT("settings.general.section.textGeneration")}
      className="relative z-10"
    >
      <SettingsRow
        id="text-generation-model"
        className="relative z-20"
        title={webT("settings.general.textGeneration.modelTitle")}
        description={webT("settings.general.textGeneration.modelDescription")}
        status={
          modelError ? (
            <span role="alert" className="text-destructive-foreground">
              {modelError}
            </span>
          ) : loading ? (
            webT("settings.general.hostLoading")
          ) : unavailable ? (
            host.unavailableReason ?? webT("settings.general.hostUnavailable")
          ) : null
        }
        resetAction={
          !notLive && isModelDirty ? (
            <SettingResetButton
              label={webT("settings.general.textGeneration.modelResetLabel")}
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
            ) : host.isRemoteScope && host.remoteMachine ? (
              <RemoteProvidersScope key={host.remoteMachine.nodeId} machine={host.remoteMachine}>
                <ModelChip
                  variant="field"
                  popupAlign="end"
                  selection={selection}
                  label={webT("settings.general.section.textGeneration")}
                  disabled={pickerDisabled}
                  onChange={commitModel}
                />
              </RemoteProvidersScope>
            ) : (
              <ModelChip
                variant="field"
                popupAlign="end"
                selection={selection}
                label={webT("settings.general.section.textGeneration")}
                disabled={pickerDisabled}
                onChange={commitModel}
              />
            )}
          </div>
        }
      />

      <ThreadTitleInstructionsRow host={host} />
      <SourceControlWritingRows host={host} />
    </SettingsSection>
  );
}

/** v1 SourceControlWritingSettings.tsx:54-74, 212-369 @ 064e2b2814d. */
function SourceControlWritingRows({ host }: { readonly host: HostGeneralSettingsState }) {
  const style = host.settings.sourceControlWritingStyle ?? "repo_conventions";
  const instructions = host.settings.sourceControlCustomInstructions ?? "";
  const templates = host.settings.followChangeRequestTemplates ?? true;
  const webT = useWebT();
  const labels = {
    repo_conventions: webT("settings.general.sourceControl.style.repoConventions"),
    conventional_commits: webT("settings.general.sourceControl.style.conventionalCommits"),
    custom: webT("settings.general.sourceControl.style.custom"),
  };
  const descriptions = {
    repo_conventions: webT("settings.general.sourceControl.description.repoConventions"),
    conventional_commits: webT("settings.general.sourceControl.description.conventionalCommits"),
    custom: webT("settings.general.sourceControl.description.custom"),
  };
  const disabled = host.status !== "live";
  return <>
    <SettingsRow id="source-control-writing-style" title={webT("settings.general.sourceControl.title")} description={descriptions[style]} status={host.errors.sourceControlWritingStyle ? <span role="alert">{host.errors.sourceControlWritingStyle}</span> : null} control={
      <Select value={style} disabled={disabled || host.saving.sourceControlWritingStyle === true} onValueChange={(value) => {
        if (value === "repo_conventions" || value === "conventional_commits" || value === "custom") void host.save("sourceControlWritingStyle", { sourceControlWritingStyle: value });
      }}>
        <SelectTrigger aria-label={webT("settings.general.sourceControl.title")}><SelectValue>{labels[style]}</SelectValue></SelectTrigger>
        <SelectPopup align="end" alignItemWithTrigger={false}>
          {Object.entries(labels).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}
        </SelectPopup>
      </Select>
    } />
    {style === "custom" ? <div className="mt-3 max-w-2xl pb-3.5"><Textarea key={instructions} defaultValue={instructions} disabled={disabled || host.saving.sourceControlCustomInstructions === true} aria-label={webT("settings.general.sourceControl.customAria")} rows={4} placeholder={webT("settings.general.sourceControl.customPlaceholder")} onBlur={(event) => {
      const next = event.currentTarget.value.trim();
      if (next !== instructions) void host.save("sourceControlCustomInstructions", { sourceControlCustomInstructions: next });
    }} />{host.errors.sourceControlCustomInstructions ? <span role="alert">{host.errors.sourceControlCustomInstructions}</span> : null}</div> : null}
    <SettingsRow id="follow-change-request-templates" title={webT("settings.general.sourceControl.templatesTitle")} description={webT("settings.general.sourceControl.templatesDescription")} status={host.errors.followChangeRequestTemplates ? <span role="alert">{host.errors.followChangeRequestTemplates}</span> : null} control={<Switch aria-label={webT("settings.general.sourceControl.templatesTitle")} checked={templates} disabled={disabled || host.saving.followChangeRequestTemplates === true} onCheckedChange={(checked) => void host.save("followChangeRequestTemplates", { followChangeRequestTemplates: Boolean(checked) })} />} />
  </>;
}

/** Adapted from GOAT v1 ThreadTitleInstructionsSettings.tsx @916b5ccc1b2, wired to HostSettings.threadTitleInstructions. */
function ThreadTitleInstructionsRow({ host }: { readonly host: HostGeneralSettingsState }) {
  const webT = useWebT();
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
    if (!outcome.ok && !outcome.toastFired) {
      toastManager.add({
        type: "error",
        title: webT("settings.general.textGeneration.titleInstructionsNotSaved"),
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
      title={webT("settings.general.textGeneration.titleInstructionsTitle")}
      description={webT("settings.general.textGeneration.titleInstructionsDescription")}
      status={
        statusError ? (
          <span role="alert" className="text-destructive-foreground">
            <HostErrorText message={statusError} />
          </span>
        ) : loading ? (
          webT("settings.general.hostLoading")
        ) : unavailable ? (
          webT("settings.general.hostUnavailable")
        ) : null
      }
      resetAction={
        !notLive && (saved !== "" || draft.trim() !== "") ? (
          // Prevent mousedown from blurring the textarea before Reset's click runs,
          // so clicking Reset clears to "" instead of racing a blur-save of the edited draft.
          <span onMouseDown={(event) => event.preventDefault()}>
            <SettingResetButton
              label={webT("settings.general.textGeneration.titleInstructionsResetLabel")}
              disabled={saving}
              onClick={handleReset}
            />
          </span>
        ) : null
      }
    >
      <div className="mt-3 max-w-2xl pb-3.5">
        <Textarea
          aria-label={webT("settings.general.textGeneration.titleInstructionsTitle")}
          rows={4}
          disabled={notLive || saving}
          value={draft}
          placeholder={webT("settings.general.textGeneration.titleInstructionsPlaceholder")}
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
  const webT = useWebT();
  const settings = useClientSettings();
  return (
    <SettingsSection id="confirmations" title={webT("settings.general.section.confirmations")}>
      <LocalOnlyNotice>{webT("settings.general.confirmations.localNotice")}</LocalOnlyNotice>
      <SettingsRow
        id="unpin-confirmation"
        title={webT("settings.general.confirmations.unpinTitle")}
        description={webT("settings.general.confirmations.unpinDescription")}
        resetAction={
          settings.confirmThreadUnpin !== DEFAULT_CLIENT_SETTINGS.confirmThreadUnpin ? (
            <SettingResetButton
              label={webT("settings.general.confirmations.unpinResetLabel")}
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
            aria-label={webT("settings.general.confirmations.unpinTitle")}
          />
        }
      />

      <SettingsRow
        id="archive-confirmation"
        title={webT("settings.general.confirmations.archiveTitle")}
        description={webT("settings.general.confirmations.archiveDescription")}
        resetAction={
          settings.confirmThreadArchive !== DEFAULT_CLIENT_SETTINGS.confirmThreadArchive ? (
            <SettingResetButton
              label={webT("settings.general.confirmations.archiveResetLabel")}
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
            aria-label={webT("settings.general.confirmations.archiveTitle")}
          />
        }
      />

      <SettingsRow
        id="delete-confirmation"
        title={webT("settings.general.confirmations.deleteTitle")}
        description={webT("settings.general.confirmations.deleteDescription")}
        resetAction={
          settings.confirmThreadDelete !== DEFAULT_CLIENT_SETTINGS.confirmThreadDelete ? (
            <SettingResetButton
              label={webT("settings.general.confirmations.deleteResetLabel")}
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
            aria-label={webT("settings.general.confirmations.deleteTitle")}
          />
        }
      />

      {extraRows}

      <SettingsRow
        id="quit-confirmation"
        title={webT("settings.general.confirmations.quitTitle")}
        description={webT("settings.general.confirmations.quitDescription")}
        resetAction={
          settings.confirmQuit !== DEFAULT_CLIENT_SETTINGS.confirmQuit ? (
            <SettingResetButton
              label={webT("settings.general.confirmations.quitResetLabel")}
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
            <SelectTrigger
              size="sm"
              className="w-full sm:w-44"
              aria-label={webT("settings.general.confirmations.quitTitle")}
            >
              <SelectValue>{webT(QUIT_CONFIRMATION_MODE_KEYS[settings.confirmQuit])}</SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {(["direct", "hold", "double-click"] as const).map((value) => (
                <SelectItem key={value} hideIndicator value={value}>
                  {webT(QUIT_CONFIRMATION_MODE_KEYS[value])}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        }
      />
    </SettingsSection>
  );
}
