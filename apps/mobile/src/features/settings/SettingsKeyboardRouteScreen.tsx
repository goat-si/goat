import { HostExecutionMachineSetting } from "./HostExecutionMachineSetting";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import {
  DEFAULT_COMPOSER_ENTER_BEHAVIOR,
  type ComposerEnterBehavior,
} from "../../lib/composerEnterBehavior";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsSectionEntrance } from "./components/SettingsMotion";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import { HostPromptSuggestionsSetting } from "./HostPromptSuggestionsSetting";
import { useGT } from "../../i18n/I18nProvider";

function enterBehaviorOptions(gt: ReturnType<typeof useGT>): ReadonlyArray<{
  readonly behavior: ComposerEnterBehavior;
  readonly label: string;
  readonly description: string;
}> {
  return [
    {
      behavior: "send",
      label: gt("Send message"),
      description: gt("Return sends the message. Shift-Return inserts a new line."),
    },
    {
      behavior: "newline",
      label: gt("Insert new line"),
      description: gt("Return inserts a new line. Command-Return sends the message."),
    },
  ];
}

export function SettingsKeyboardRouteScreen() {
  const gt = useGT();
  const insets = useSafeAreaInsets();
  const preferencesResult = useAtomValue(mobilePreferencesAtom);
  const savePreferences = useAtomSet(updateMobilePreferencesAtom);
  const preferencesReady = AsyncResult.isSuccess(preferencesResult) && !preferencesResult.waiting;
  const selectedBehavior = AsyncResult.isSuccess(preferencesResult)
    ? (preferencesResult.value.composerEnterBehavior ?? DEFAULT_COMPOSER_ENTER_BEHAVIOR)
    : null;

  return (
    <SettingsScreen title={gt("Keyboard")}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        <SettingsSectionEntrance enabled>
          <SettingsSection
            title={gt("Return key")}
            footer={gt("Applies to the composer when a hardware keyboard is connected.")}
          >
            {enterBehaviorOptions(gt).map((option, index) => (
              <SettingsChoiceRow
                key={option.behavior}
                label={option.label}
                description={option.description}
                selected={selectedBehavior === option.behavior}
                separated={index > 0}
                disabled={!preferencesReady}
                onPress={() => savePreferences({ composerEnterBehavior: option.behavior })}
              />
            ))}
          </SettingsSection>
        </SettingsSectionEntrance>
        <HostPromptSuggestionsSetting />
        <HostExecutionMachineSetting />
      </ScrollView>
    </SettingsScreen>
  );
}
