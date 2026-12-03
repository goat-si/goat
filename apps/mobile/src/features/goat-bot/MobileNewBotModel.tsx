import { deriveGoatBotModelSettings } from "@goat/client-runtime/goatBot";
import type { EnvironmentId, ModelSelection, ProviderOptionDescriptor } from "@goat/contracts";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import {
  applyProviderOptionSelection,
  resolveProviderOptionDescriptors,
} from "../../lib/providerOptions";
import { useEnvironmentServerConfig } from "../../state/entities";

type SelectDescriptor = Extract<ProviderOptionDescriptor, { readonly type: "select" }>;

interface ModelOptionEntry {
  readonly key: string;
  readonly label: string;
  readonly subtitle: string;
  readonly selection: ModelSelection | null;
}

interface ProviderModelGroup {
  readonly providerLabel: string;
  readonly options: ReadonlyArray<ModelOptionEntry>;
}

function groupChoicesByProvider(
  choices: ReturnType<typeof deriveGoatBotModelSettings>["choices"],
): ReadonlyArray<ProviderModelGroup> {
  const groups = new Map<string, ModelOptionEntry[]>();
  for (const choice of choices) {
    const entry: ModelOptionEntry = {
      key: choice.key,
      label: choice.label,
      subtitle: choice.providerLabel,
      selection: choice.selection,
    };
    const existing = groups.get(choice.providerLabel);
    if (existing) {
      existing.push(entry);
    } else {
      groups.set(choice.providerLabel, [entry]);
    }
  }
  return [...groups.entries()].map(([providerLabel, options]) => ({ providerLabel, options }));
}

function ModelOptionRow(props: {
  readonly option: ModelOptionEntry;
  readonly isSelected: boolean;
  readonly separated?: boolean;
  readonly showSubtitle?: boolean;
  readonly onPress: () => void;
}) {
  return (
    <Pressable
      accessibilityRole="radio"
      accessibilityLabel={props.option.label}
      accessibilityState={{ selected: props.isSelected, checked: props.isSelected }}
      onPress={props.onPress}
      className={cn(
        "min-h-[44px] flex-row items-center justify-between px-3.5 py-2.5 active:opacity-70",
        props.isSelected ? "bg-subtle" : "bg-grouped-card",
        props.separated && "border-t border-border-subtle",
      )}
    >
      <View className="min-w-0 flex-1 pr-3">
        <Text
          className={cn(
            "text-sm",
            props.isSelected ? "font-goat-medium text-foreground" : "text-foreground",
          )}
        >
          {props.option.label}
        </Text>
        {props.showSubtitle !== false && props.option.subtitle.length > 0 ? (
          <Text numberOfLines={1} className="text-xs text-foreground-muted">
            {props.option.subtitle}
          </Text>
        ) : null}
      </View>
      <View
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        className="size-5 items-center justify-center"
      >
        {props.isSelected ? (
          <SymbolView
            name="checkmark"
            size={15}
            weight="semibold"
            tintColorClassName="accent-foreground"
            type="monochrome"
          />
        ) : null}
      </View>
    </Pressable>
  );
}

/** A new or edited bot's model (plus reasoning effort when the chosen model offers steps). */
export function MobileNewBotModel(props: {
  readonly environmentId: EnvironmentId;
  readonly model: ModelSelection | null;
  readonly onChange: (model: ModelSelection | null) => void;
  readonly mainName?: string;
  readonly isMainBot?: boolean;
  /** False on update_bot paths where clearing defaultModelSelection to null is unsupported. */
  readonly allowAutomatic?: boolean;
}) {
  const gt = useSafeGT();
  const config = useEnvironmentServerConfig(props.environmentId);
  if (!config) return null;
  const state = deriveGoatBotModelSettings({
    settings: config.settings,
    providers: config.providers,
    hostProviderEnablement: config.environment?.capabilities?.hostProviderEnablement === true,
  });
  const showDefaultOption = !(props.isMainBot === true && props.allowAutomatic === false);
  const defaultOption: ModelOptionEntry =
    props.isMainBot === true
      ? {
          key: "automatic",
          label: gt("Automatic"),
          subtitle: state.automaticDescription,
          selection: null,
        }
      : {
          key: "same",
          label: gt("Same as {mainName}", { mainName: props.mainName ?? "GOAT Bot" }),
          subtitle: state.summaryLabel,
          selection: null,
        };
  const providerGroups = groupChoicesByProvider(state.choices);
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
    <View className="gap-3.5">
      <View
        accessibilityRole="radiogroup"
        accessibilityLabel={gt("Model")}
        className="gap-2.5"
      >
        <Text className="text-sm font-goat-medium text-foreground">{gt("Model")}</Text>
        {showDefaultOption ? (
          <View className="overflow-hidden rounded-xl border border-border-subtle bg-grouped-card">
            <ModelOptionRow
              option={defaultOption}
              isSelected={selected(defaultOption.selection)}
              onPress={() => props.onChange(defaultOption.selection)}
            />
          </View>
        ) : null}
        {providerGroups.map((group) => (
          <View key={group.providerLabel} className="gap-1">
            <Text className="px-1 text-xs font-goat-medium text-foreground-muted">
              {group.providerLabel}
            </Text>
            <View className="overflow-hidden rounded-xl border border-border-subtle bg-grouped-card">
              {group.options.map((option, index) => (
                <ModelOptionRow
                  key={option.key}
                  option={option}
                  isSelected={selected(option.selection)}
                  separated={index > 0}
                  showSubtitle={false}
                  onPress={() => props.onChange(option.selection)}
                />
              ))}
            </View>
          </View>
        ))}
      </View>
      {props.model !== null && effortDescriptor && effortChoices.length >= 2 ? (
        <View className="gap-1.5">
          <Text className="text-sm font-goat-medium text-foreground">
            {effortDescriptor.label || gt("Effort")}
          </Text>
          <View
            accessibilityRole="radiogroup"
            accessibilityLabel={effortDescriptor.label || gt("Effort")}
            className="flex-row flex-wrap gap-2"
          >
            {effortChoices.map((choice) => {
              const isSelected = choice.id === activeEffort;
              return (
                <Pressable
                  key={choice.id}
                  accessibilityRole="radio"
                  accessibilityLabel={choice.label}
                  accessibilityState={{ selected: isSelected, checked: isSelected }}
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
                  className={cn(
                    "min-h-[44px] justify-center rounded-lg border px-3.5 py-2 active:opacity-70",
                    isSelected
                      ? "border-foreground bg-subtle"
                      : "border-border-subtle bg-grouped-card",
                  )}
                >
                  <Text
                    className={cn(
                      "text-sm",
                      isSelected ? "font-goat-medium text-foreground" : "text-foreground-muted",
                    )}
                  >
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
