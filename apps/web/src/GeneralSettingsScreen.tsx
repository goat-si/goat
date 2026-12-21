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
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "./i18n/groups/settings.ts";
import {
  DEFAULT_CLIENT_SETTINGS,
  type QuitConfirmationMode,
  type TimestampFormat,
} from "@goat2/contracts/settings";
import { useGT } from "gt-react";
import { useEffect, useState, type ReactNode } from "react";
import { useOptionalHostClient } from "./host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "./i18n/index.ts";
import {
  SettingResetButton,
  SettingsPageContainer,
  SettingsRow,
  SettingsSection,
} from "./components/settings/settingsLayout";
import { ToolCallVisibilityRow } from "./components/settings/ToolCallVisibilityRow";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "./components/ui/select";
import { Switch } from "./components/ui/switch";
import { updateClientSettings, useClientSettings } from "./hooks/useSettings";
import { DefaultMachineSection } from "./DefaultMachineSection.tsx";
import { useHostGeneralSettings, type HostGeneralSettingsState } from "./generalSettingsHost";
import { FallbackToastProviders } from "./V1AppRootOverlay";
import { ComposerSettingsSection, LanguageRow } from "./GeneralSettingsComposer";
import { LocalOnlyNotice, SnoozeSettingsSections } from "./GeneralSettingsSnooze";
import { OpenAtLoginRow } from "./OpenAtLoginRow.tsx";
import {
  TextGenerationSection,
  type GeneralSettingsModelPickerSlotProps,
} from "./GeneralSettingsTextGeneration";

export type { GeneralSettingsModelPickerSlotProps };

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
        <DefaultMachineSection host={host} />
        <ComposerSettingsSection host={host} />
        <SnoozeSettingsSections host={host} />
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
      <OpenAtLoginRow />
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
        id="keep-awake-display"
        title={webT("settings.general.keepAwake.displayTitle")}
        description={webT("settings.general.keepAwake.displayDescription")}
        status={
          !host.isRemoteScope && keepAwakeSupported === false
            ? webT("settings.general.keepAwake.unsupported")
            : host.errors.keepAwakeDisplay ??
              (host.status === "unavailable" ? host.unavailableReason ?? undefined : undefined)
        }
        control={<Switch
          aria-label={webT("settings.general.keepAwake.displayTitle")}
          checked={host.settings.keepAwakeDisplay === true}
          disabled={
            (!host.isRemoteScope && !keepAwakeSupported) ||
            !host.settings.keepAwakeWhileAgentsWork ||
            host.status !== "live" ||
            host.saving.keepAwakeDisplay
          }
          onCheckedChange={(checked) => void host.save("keepAwakeDisplay", { keepAwakeDisplay: Boolean(checked) })}
        />}
      />
      <SettingsRow
        id="final-confirm"
        title={webT("settings.general.finalConfirm.title")}
        description={webT("settings.general.finalConfirm.description")}
        status={
          host.errors.finalConfirm ??
          (host.status === "unavailable" ? host.unavailableReason ?? undefined : undefined)
        }
        control={
          <Switch
            aria-label={webT("settings.general.finalConfirm.title")}
            checked={host.settings.finalConfirm === true}
            disabled={host.status !== "live" || host.saving.finalConfirm}
            onCheckedChange={(checked) =>
              void host.save("finalConfirm", { finalConfirm: Boolean(checked) })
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
