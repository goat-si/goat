import { useState } from "react";
import { Pressable, View } from "react-native";

import { ProviderIcon } from "../../components/ProviderIcon";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { ChatGptSharingStatus } from "./ChatGptSharingStatus";
import {
  EffortSliderRow,
  OptionsCorner,
  SpeedCorner,
  ThreadSettingsFooter,
  effortTitle,
  useThreadSettingsControls,
} from "./ThreadSettingsControls";

/**
 * The composer's effort sheet (stage one): Speed and options in the top corners, the effort as the
 * title, the model it applies to (opens the model picker), the slider with Persistent's ∞ beside it,
 * and one hairline row of dropdowns underneath.
 */
export function ThreadSettingsTraits(props: { readonly onOpenModelPicker: () => void }) {
  const controls = useThreadSettingsControls();
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  const { effort, model } = controls;
  const shownStep = effort.steps[previewIndex ?? effort.index];
  const showDefault =
    effort.reasoning !== null &&
    !controls.persistent &&
    !(controls.ultrathink && previewIndex === null) &&
    shownStep?.isDefault === true;

  return (
    <View className="gap-3 pt-3">
      <View className="flex-row items-start px-3">
        <SpeedCorner controls={controls} />
        <View className="min-w-0 flex-1 items-center">
          <View className="min-h-7 flex-row flex-wrap items-center justify-center gap-x-2 gap-y-1">
            <Text
              accessibilityRole="header"
              accessibilityLiveRegion="polite"
              className="text-center text-lg font-goat-semibold text-foreground"
            >
              {effortTitle(controls, previewIndex)}
            </Text>
            {showDefault ? (
              <View className="rounded-md bg-subtle-strong px-1.5 py-0.5">
                <Text className="text-2xs font-goat-medium text-foreground-muted">Default</Text>
              </View>
            ) : null}
          </View>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={"Change model, current " + controls.fullModelLabel}
            className="min-h-11 max-w-full flex-row items-center justify-center gap-1.5 px-2 active:opacity-60"
            onPress={props.onOpenModelPicker}
          >
            {model ? (
              <ProviderIcon iconUrl={model.providerIconUrl} provider={model.providerDriver} size={14} />
            ) : null}
            <Text numberOfLines={1} ellipsizeMode="middle" className="shrink text-center text-sm text-foreground-muted">
              {controls.fullModelLabel}
            </Text>
            <SymbolView name="chevron.right" size={12} tintColorClassName="accent-icon-subtle" type="monochrome" />
          </Pressable>
        </View>
        <OptionsCorner controls={controls} />
      </View>

      <View className="gap-2 px-4">
        <EffortSliderRow controls={controls} showLabels onPreview={setPreviewIndex} />
        {effort.reasoning ? null : (
          <Text className="text-center text-xs text-foreground-muted">
            {model?.capabilities === null
              ? controls.modelLabel + " has not reported its reasoning levels."
              : model || controls.session.appliedModelSelection
                ? controls.modelLabel + " has no reasoning levels to choose from."
                : "Choose a model to set its reasoning."}
          </Text>
        )}
        {controls.reasoningLocked && effort.reasoning ? (
          <Text className="text-center text-xs text-foreground-muted">
            {'Your prompt contains "ultrathink" in the text. Remove it to change ' +
              effort.reasoning.label.toLowerCase() +
              "."}
          </Text>
        ) : null}
      </View>

      <View className="px-4">
        <ChatGptSharingStatus provider={controls.selectedProvider} />
      </View>
      <ThreadSettingsFooter controls={controls} />
    </View>
  );
}
