import {
  findReasoningDescriptor,
  getDescriptorStringValue,
  resolveEffortStepIndex,
} from "@goat2/client-runtime/model-traits";
import { stripModelQualifier } from "@goat2/client-runtime/model-short-name";
import type { ProviderOptionDescriptor } from "@goat2/contracts";
import { getProviderOptionCurrentLabel } from "@goat2/shared/model";
import { useAtomValue } from "@effect/atom-react";
import { useState } from "react";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { Menu } from "../../components/ui/Menu";
import { ThemedSwitch } from "../../components/ui/ThemedSwitch";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { PLAN_MODE_ENABLED, providerOffersPlan } from "../../state/legacy-plan-mode";
import { environmentServerConfigsAtom } from "../../state/server";
import { ChatGptSharingStatus } from "./ChatGptSharingStatus";
import { ReasoningStepSlider } from "./ReasoningStepSlider";
import { useThreadSettingsSession } from "./thread-settings-session";

type SelectDescriptor = Extract<ProviderOptionDescriptor, { type: "select" }>;

// Label and value wrap at word boundaries instead of truncating, so large text stays readable.
function OptionRow(props: {
  readonly label: string;
  readonly value: string;
  readonly isLast: boolean;
  readonly choices: ReadonlyArray<{
    readonly id: string;
    readonly label: string;
    readonly description?: string | undefined;
  }>;
  readonly selectedId: string | undefined;
  readonly onSelect: (id: string) => void;
}) {
  return (
    <Menu
      title={props.label}
      actions={props.choices.map((choice) => ({
        id: choice.id,
        title: choice.label,
        ...(choice.description ? { subtitle: choice.description } : {}),
        state: choice.id === props.selectedId ? ("on" as const) : ("off" as const),
      }))}
      onPressAction={({ nativeEvent }) => props.onSelect(nativeEvent.event)}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`${props.label}, ${props.value}`}
        className={cn(
          "min-h-11 flex-row flex-wrap items-center justify-between gap-x-3 gap-y-0.5 bg-grouped-card px-4 py-2 active:bg-subtle",
          !props.isLast && "border-b border-border-subtle",
        )}
      >
        <Text className="text-sm font-goat-medium text-foreground">{props.label}</Text>
        <View className="max-w-full flex-row items-center gap-1">
          <Text className="shrink text-sm text-foreground-muted">{props.value}</Text>
          <SymbolView
            name="chevron.down"
            size={11}
            tintColorClassName="accent-icon-subtle"
            type="monochrome"
          />
        </View>
      </Pressable>
    </Menu>
  );
}

function SwitchOptionRow(props: {
  readonly label: string;
  readonly value: boolean;
  readonly isLast: boolean;
  readonly onValueChange: (value: boolean) => void;
}) {
  return (
    <View
      className={cn(
        "min-h-11 flex-row items-center justify-between gap-3 bg-grouped-card px-4 py-1",
        !props.isLast && "border-b border-border-subtle",
      )}
    >
      <Text className="shrink text-sm font-goat-medium text-foreground">{props.label}</Text>
      <ThemedSwitch
        accessibilityLabel={props.label}
        onValueChange={props.onValueChange}
        value={props.value}
      />
    </View>
  );
}

/**
 * The web composer's reasoning popover: the current step as the title, the model it applies to
 * (opens the model picker), and a slider over the model's steps. Remaining options sit below.
 */
export function ThreadSettingsTraits(props: { readonly onOpenModelPicker: () => void }) {
  const session = useThreadSettingsSession();
  const gt = useSafeGT();
  const configs = useAtomValue(environmentServerConfigsAtom);
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  const selectedProvider = session.environmentId
    ? (configs
        .get(session.environmentId)
        ?.providers.find((provider) => provider.instanceId === session.providerInstanceId) ?? null)
    : null;
  const selects = session.descriptors.filter(
    (descriptor): descriptor is SelectDescriptor => descriptor.type === "select",
  );
  const reasoning = findReasoningDescriptor(selects);
  const primaryId = session.promptTraits.primarySelectDescriptor?.id;
  const selectedValue = (descriptor: SelectDescriptor) =>
    descriptor.id === primaryId && session.promptTraits.ultrathinkPromptControlled
      ? "ultrathink"
      : getDescriptorStringValue(
          descriptor,
          session.appliedModelSelection,
          session.reportedModelSelection,
        );
  const steps = reasoning?.options ?? [];
  const stepIndex = reasoning ? resolveEffortStepIndex(reasoning, selectedValue(reasoning)) : 0;
  const shownStep = steps[previewIndex ?? stepIndex];
  const reasoningLocked =
    reasoning !== null && reasoning.id === primaryId && session.promptTraits.ultrathinkInBodyText;
  const model = session.appliedModel;
  // Same label as the web composer: the short name, without the sub-provider prefix.
  const modelLabel = model
    ? stripModelQualifier(model.shortName ?? model.label, model.subtitle)
    : (session.appliedModelSelection?.model ?? "Choose a model");
  const fullModelLabel = model ? stripModelQualifier(model.label, model.subtitle) : modelLabel;
  const otherSelects = selects.filter((descriptor) => descriptor !== reasoning);
  const booleans = session.descriptors.filter((descriptor) => descriptor.type === "boolean");
  const selectChoice = (descriptor: SelectDescriptor, id: string) => {
    if (descriptor.id === primaryId && session.promptTraits.ultrathinkInBodyText) {
      Dialog.alert(
        "Reasoning controlled by prompt",
        'Your prompt contains "ultrathink" in the text. Remove it to change this option.',
      );
      return;
    }
    session.applyOptionChange(descriptor.id, id);
  };
  const runtimeLabel =
    session.runtimeModeChoices.find((choice) => choice.mode === session.runtimeMode)?.label ??
    session.runtimeMode ?? "";
  // Build/Plan only while the Plan switch is on and the host says this provider enforces Plan; a Plan thread on a
  // provider that lost it (or a thread this phone cannot switch) shows its mode read-only.
  const showInteractionMode =
    providerOffersPlan(selectedProvider) && session.onUpdateInteractionMode !== undefined;
  const showMirroredPlan =
    PLAN_MODE_ENABLED && !showInteractionMode && session.interactionMode === "plan";
  const optionCount =
    otherSelects.length + booleans.length + 1 + (showInteractionMode || showMirroredPlan ? 1 : 0);

  return (
    <View className="gap-3 px-4 pb-1 pt-4">
      <View className="items-center">
        <View className="flex-row flex-wrap items-center justify-center gap-x-2 gap-y-1">
          <Text
            accessibilityRole="header"
            accessibilityLiveRegion="polite"
            className="text-center text-lg font-goat-semibold text-primary"
          >
            {reasoning ? (shownStep?.label ?? "") : "Reasoning"}
          </Text>
          {reasoning && shownStep?.isDefault ? (
            <View className="rounded-md bg-subtle-strong px-1.5 py-0.5">
              <Text className="text-2xs font-goat-bold text-foreground-muted">Default</Text>
            </View>
          ) : null}
        </View>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Change model, current ${fullModelLabel}`}
          className="min-h-11 max-w-full flex-row items-center justify-center gap-1 px-2 active:opacity-60"
          onPress={props.onOpenModelPicker}
        >
          <Text className="shrink text-center text-sm text-foreground-muted">{modelLabel}</Text>
          <SymbolView
            name="chevron.right"
            size={12}
            tintColorClassName="accent-icon-subtle"
            type="monochrome"
          />
        </Pressable>
      </View>

      {reasoning ? (
        <ReasoningStepSlider
          label={reasoning.label}
          steps={steps}
          index={stepIndex}
          disabled={reasoningLocked}
          onPreview={setPreviewIndex}
          onCommit={(index) => {
            const step = steps[index];
            if (step) session.applyOptionChange(reasoning.id, step.id);
          }}
        />
      ) : (
        <Text className="text-center text-sm text-foreground-muted">
          {model?.capabilities === null
            ? `${modelLabel} has not reported its reasoning levels.`
            : model || session.appliedModelSelection
              ? `${modelLabel} has no reasoning levels to choose from.`
              : "Choose a model to set its reasoning."}
        </Text>
      )}
      {reasoningLocked ? (
        <Text className="text-center text-xs text-foreground-muted">
          {`Your prompt contains "ultrathink" in the text. Remove it to change ${reasoning.label.toLowerCase()}.`}
        </Text>
      ) : null}

      <ChatGptSharingStatus provider={selectedProvider} />
      <View className="overflow-hidden rounded-2xl bg-grouped-card">
        {otherSelects.map((descriptor, index) => (
          <OptionRow
            key={descriptor.id}
            label={descriptor.label}
            value={
              getProviderOptionCurrentLabel(
                descriptor,
                session.appliedModelSelection,
                session.reportedModelSelection,
              ) ?? ""
            }
            isLast={index === optionCount - 1}
            choices={descriptor.options}
            selectedId={selectedValue(descriptor) ?? undefined}
            onSelect={(id) => selectChoice(descriptor, id)}
          />
        ))}
        {booleans.map((descriptor, index) =>
          descriptor.type === "boolean" ? (
            <SwitchOptionRow
              key={descriptor.id}
              label={descriptor.label}
              value={descriptor.currentValue ?? false}
              isLast={otherSelects.length + index === optionCount - 1}
              onValueChange={(value) => session.applyOptionChange(descriptor.id, value)}
            />
          ) : null,
        )}
        {session.persistence ? (
          <Pressable
            accessibilityRole="switch"
            accessibilityState={{ checked: session.persistence.enabled, disabled: session.persistence.disabled }}
            accessibilityLabel={gt("Persistence mode")}
            accessibilityHint={gt("Keeps working on longer tasks in this thread. May use more time and tokens.")}
            onPress={session.persistence.toggle}
            disabled={session.persistence.disabled}
            className="min-h-12 flex-row items-center gap-3 border-b border-border-subtle bg-grouped-card px-4 py-2 active:bg-subtle"
          >
            <View className="flex-1 gap-1">
              <Text className="text-sm font-goat-medium text-foreground">{gt("Persistence mode")}</Text>
              <Text className="text-xs text-foreground-muted">
                {gt("Keeps working on longer tasks in this thread. May use more time and tokens.")}
              </Text>
            </View>
            <View pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
              <ThemedSwitch disabled={session.persistence.disabled} value={session.persistence.enabled} />
            </View>
          </Pressable>
        ) : null}
        {showInteractionMode ? (
          <OptionRow
            isLast={false}
            label="Mode"
            value={session.interactionMode === "plan" ? "Plan" : "Build"}
            choices={[{ id: "default", label: "Build" }, { id: "plan", label: "Plan" }]}
            selectedId={session.interactionMode ?? "default"}
            onSelect={(id) => {
              if (id === "default" || id === "plan") session.onUpdateInteractionMode?.(id);
            }}
          />
        ) : showMirroredPlan ? (
          <View className="min-h-11 flex-row items-center justify-between border-b border-border-subtle bg-grouped-card px-4 py-2">
            <Text className="text-sm font-goat-medium text-foreground">Mode</Text>
            <Text className="text-sm text-foreground-muted">Plan</Text>
          </View>
        ) : null}
        {session.runtimeMode === null ? null : session.onUpdateRuntimeMode ? (
          <OptionRow
            isLast
            label="Runtime"
            value={runtimeLabel}
            choices={session.runtimeModeChoices.map((choice) => ({
              id: choice.mode,
              label: choice.label,
              description: choice.description,
            }))}
            selectedId={session.runtimeMode}
            onSelect={(id) => {
              const choice = session.runtimeModeChoices.find((entry) => entry.mode === id);
              if (choice) session.onUpdateRuntimeMode?.(choice.mode);
            }}
          />
        ) : (
          <View accessibilityState={{ disabled: true }} className="min-h-11 flex-row items-center justify-between bg-grouped-card px-4 py-2">
            <Text className="text-sm font-goat-medium text-foreground">Runtime</Text>
            <Text className="text-sm text-foreground-muted">{runtimeLabel}</Text>
          </View>
        )}
      </View>
    </View>
  );
}
