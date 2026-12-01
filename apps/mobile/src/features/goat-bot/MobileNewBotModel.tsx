import { deriveGoatBotModelSettings } from "@goat/client-runtime/goatBot";
import type { EnvironmentId, ModelSelection, ProviderOptionDescriptor } from "@goat/contracts";
import { Pressable, Text, View } from "react-native";

import {
  applyProviderOptionSelection,
  resolveProviderOptionDescriptors,
} from "../../lib/providerOptions";
import { useEnvironmentServerConfig } from "../../state/entities";

type SelectDescriptor = Extract<ProviderOptionDescriptor, { readonly type: "select" }>;

/** A new or edited bot's model (plus reasoning effort when the chosen model offers steps). */
export function MobileNewBotModel(props: {
  readonly environmentId: EnvironmentId;
  readonly model: ModelSelection | null;
  readonly onChange: (model: ModelSelection | null) => void;
  readonly mainName?: string;
}) {
  const config = useEnvironmentServerConfig(props.environmentId);
  if (!config) return null;
  const state = deriveGoatBotModelSettings({
    settings: config.settings,
    providers: config.providers,
  });
  const options = [
    {
      key: "same",
      label: `Same as ${props.mainName ?? "GOAT Bot"}`,
      subtitle: state.summaryLabel,
      selection: null,
    },
    ...state.choices.map((choice) => ({
      key: choice.key,
      label: choice.label,
      subtitle: choice.providerLabel,
      selection: choice.selection,
    })),
  ];
  const selected = (selection: ModelSelection | null) =>
    selection === null
      ? props.model === null
      : props.model?.instanceId === selection.instanceId && props.model.model === selection.model;
  const selectedModel =
    props.model === null
      ? undefined
      : config.providers
          .find((provider) => provider.instanceId === props.model?.instanceId)
          ?.models.find((model) => model.slug === props.model?.model);
  const descriptors =
    props.model === null
      ? []
      : resolveProviderOptionDescriptors({
          capabilities: selectedModel?.capabilities,
          selections: props.model.options,
        });
  const effortDescriptor = descriptors.find(
    (descriptor): descriptor is SelectDescriptor =>
      descriptor.type === "select" &&
      (descriptor.role === "reasoning" ||
        descriptor.id === "reasoningEffort" ||
        descriptor.id === "effort" ||
        descriptor.id === "thinkingLevel" ||
        descriptor.id === "thought_level"),
  );
  const effortChoices = effortDescriptor?.options ?? [];
  const activeEffort =
    effortDescriptor?.currentValue ??
    effortChoices.find((option) => option.isDefault)?.id ??
    effortChoices[0]?.id;
  return (
    <View className="gap-3">
      <View className="gap-1">
        <Text className="text-foreground">Model</Text>
        {options.map((option) => (
          <Pressable
            key={option.key}
            accessibilityRole="radio"
            accessibilityState={{ selected: selected(option.selection) }}
            onPress={() => props.onChange(option.selection)}
            className="min-h-[44px] flex-row items-center justify-between rounded-lg px-3 py-2"
          >
            <View className="min-w-0 flex-1">
              <Text className="text-foreground">{option.label}</Text>
              <Text numberOfLines={1} className="text-xs text-foreground-muted">
                {option.subtitle}
              </Text>
            </View>
            {selected(option.selection) ? <Text className="text-foreground">✓</Text> : null}
          </Pressable>
        ))}
      </View>
      {props.model !== null && effortDescriptor && effortChoices.length >= 2 ? (
        <View className="gap-1">
          <Text className="text-foreground">{effortDescriptor.label || "Effort"}</Text>
          <View className="flex-row flex-wrap gap-2">
            {effortChoices.map((choice) => {
              const isSelected = choice.id === activeEffort;
              return (
                <Pressable
                  key={choice.id}
                  accessibilityRole="radio"
                  accessibilityState={{ selected: isSelected }}
                  onPress={() => {
                    if (props.model === null || isSelected) return;
                    const nextOptions = applyProviderOptionSelection(descriptors, {
                      id: effortDescriptor.id,
                      value: choice.id,
                    });
                    if (nextOptions === null) return;
                    props.onChange({
                      ...props.model,
                      ...(nextOptions.length > 0 ? { options: nextOptions } : {}),
                    });
                  }}
                  className={
                    isSelected
                      ? "min-h-[44px] justify-center rounded-lg border border-foreground px-3 py-2"
                      : "min-h-[44px] justify-center rounded-lg border border-border px-3 py-2"
                  }
                >
                  <Text className={isSelected ? "font-medium text-foreground" : "text-foreground-muted"}>
                    {choice.label}
                  </Text>
                </Pressable>
              );
            })}
          </View>
        </View>
      ) : null}
    </View>
  );
}
