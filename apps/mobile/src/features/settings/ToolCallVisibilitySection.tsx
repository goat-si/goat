import type { ToolCallVisibility } from "@goat2/contracts/settings";
import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { ListChoiceRow } from "../../components/ui/ListChoiceRow";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import { SettingsSection } from "./components/SettingsSection";
import { useGT } from "../../i18n/I18nProvider";

function toolCallVisibilityOptions(gt: ReturnType<typeof useGT>): ReadonlyArray<{
  readonly value: ToolCallVisibility;
  readonly label: string;
}> {
  return [
    { value: "showAll", label: gt("Show all") },
    { value: "hideSuccessful", label: gt("Hide successful") },
    { value: "hideAll", label: gt("Hide all") },
    { value: "zen", label: gt("Zen") },
  ];
}

/** Beta: how much of an agent's tool work threads show on this device. Show all is the way back. */
export function ToolCallVisibilitySection() {
  const gt = useGT();
  const savePreferences = useAtomSet(updateMobilePreferencesAtom);
  const preferences = useAtomValue(mobilePreferencesAtom);
  const selected = AsyncResult.isSuccess(preferences)
    ? (preferences.value.toolCallVisibility ?? "showAll")
    : null;

  return (
    <View className="gap-3">
      <SettingsSection title={gt("Beta: Tool calls in chat")}>
        {toolCallVisibilityOptions(gt).map((option, index) => (
          <ListChoiceRow
            key={option.value}
            label={option.label}
            selected={selected === option.value}
            separated={index > 0}
            disabled={selected === null}
            onPress={() => savePreferences({ toolCallVisibility: option.value })}
          />
        ))}
      </SettingsSection>
      <Text className="px-2 text-sm text-foreground-muted">
        {gt(
          "Hide the commands, edits, and searches agents run, so a thread reads like a conversation. Hide successful keeps calls that fail. Zen also hides the agent's in-between messages and shows only final answers. Approvals, questions, and errors always show.",
        )}
      </Text>
    </View>
  );
}
