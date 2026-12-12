import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import { nativeLanguageName, SYSTEM_LANGUAGE } from "@goat2/client/locales";
import { T, useGT } from "gt-react";
import { useWebT } from "./i18n/index.ts";
import {
  SettingResetButton,
  SettingsRow,
  SettingsSection,
} from "./components/settings/settingsLayout";
import { CheckIcon } from "./components/solar";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "./components/ui/select";
import { Switch } from "./components/ui/switch";
import { isMacPlatform } from "./lib/utils";
import { SUPPORTED_LOCALES } from "./i18n/locales";
import { updateClientSettings, useClientSettings } from "./hooks/useSettings";
import type { HostGeneralSettingsState } from "./generalSettingsHost";

/** Adapted from GOAT v1 apps/web/src/components/settings/ComposerSettingsSection.tsx @916b5ccc1b2. */
export function ComposerSettingsSection({ host }: { readonly host?: HostGeneralSettingsState | undefined } = {}) {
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
      {host ? (
        <SettingsRow
          id="prompt-suggestions"
          title={webT("settings.general.composer.promptSuggestionsTitle")}
          description={webT("settings.general.composer.promptSuggestionsDescription")}
          status={
            host.errors.promptSuggestions ??
            (host.status === "unavailable" ? host.unavailableReason ?? undefined : undefined)
          }
          resetAction={
            host.settings.promptSuggestions === false ? (
              <SettingResetButton
                label={webT("settings.general.composer.promptSuggestionsResetLabel")}
                onClick={() => void host.save("promptSuggestions", { promptSuggestions: true })}
              />
            ) : null
          }
          control={
            <Switch
              aria-label={webT("settings.general.composer.promptSuggestionsTitle")}
              checked={host.settings.promptSuggestions !== false}
              disabled={host.status !== "live" || host.saving.promptSuggestions}
              onCheckedChange={(checked) =>
                void host.save("promptSuggestions", { promptSuggestions: Boolean(checked) })
              }
            />
          }
        />
      ) : null}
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
 * browser languages, the others are shown in their own language; the runtime (src/i18n) applies the choice. */
export function LanguageRow() {
  const gt = useGT();
  const language = useClientSettings((s) => s.language);
  const languageValue = SUPPORTED_LOCALES.includes(language) ? language : SYSTEM_LANGUAGE;
  return (
    <SettingsRow
      id="language"
      title={gt("Language")}
      description={<T>System default follows your browser or OS language.</T>}
      resetAction={
        language !== SYSTEM_LANGUAGE ? (
          <SettingResetButton
            label={gt("language")}
            onClick={() => void updateClientSettings({ language: SYSTEM_LANGUAGE })}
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
