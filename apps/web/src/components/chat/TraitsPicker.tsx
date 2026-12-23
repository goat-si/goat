import {
  buildTraitsTriggerDisplay,
  findReasoningDescriptor,
  resolveEffortStepIndex,
  getDescriptorStringValue,
  getTraitSelectChange,
  replaceDescriptorCurrentValue,
  selectableProviderOptionChoices,
  isReasoningSelect,
} from "@goat2/client/runtime/modelTraits";
import {
  type ModelSelection,
  type ProviderDriverKind,
  type ProviderInstanceId,
  type ProviderOptionDescriptor,
  type ProviderOptionSelection,
  type ScopedThreadRef,
  type ServerProviderModel,
} from "@goat2/contracts";
import {
  buildProviderOptionSelectionsFromDescriptors,
  getProviderOptionCurrentLabel,
  getProviderOptionDescriptors,
  isClaudeUltrathinkPrompt,
  normalizeModelSlug,
} from "@goat2/client/runtime/shared/model";
import { memo, useRef } from "react";
import { ChevronRightIcon, GaugeIcon } from "~/components/solar";
import { isImeComposingEvent } from "../../ui-state/ime";
import {
  Menu,
  MenuGroup,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSeparator as MenuDivider,
  MenuTrigger,
} from "../ui/menu";
import { useComposerDraftStore, DraftId } from "../../composerDraftStore";
import { getProviderModelCapabilities, keepsUnavailableModelOptions } from "../../providerModels";
import { cn } from "~/lib/utils";
import { Badge } from "../ui/badge";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { Switch } from "../ui/switch";
import { ToggleGroup, ToggleGroupItem } from "../ui/toggle-group";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import {
  ComposerControl,
  ComposerControlChevron,
  ComposerControlIcon,
  type ComposerControlSize,
} from "./ComposerControl";
import { useComposerMenuProps } from "./composerEventScope";
import { getDisplayModelName, getTriggerDisplayModelName } from "./providerIconUtils";
import { useComposerMenuState } from "./useComposerMenuState";

type ProviderOptions = ReadonlyArray<ProviderOptionSelection>;

/**
 * All the picker reads from the prompt while rendering. Passing this instead of
 * the prompt keeps the picker from re-rendering on every keystroke.
 */
export type PromptUltrathink = "none" | "prefix" | "body";

export function readPromptUltrathink(prompt: string): PromptUltrathink {
  if (!isClaudeUltrathinkPrompt(prompt)) return "none";
  return isClaudeUltrathinkPrompt(prompt.replace(/^Ultrathink:\s*/i, "")) ? "body" : "prefix";
}

const SAVED_OPTION_LABELS: Readonly<Record<string, string>> = {
  agent: "Agent",
  effort: "Effort",
  reasoningEffort: "Reasoning effort",
  variant: "Reasoning",
};

function savedOptionLabel(id: string): string {
  return (
    SAVED_OPTION_LABELS[id] ??
    id.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/^./, (character) => character.toUpperCase())
  );
}

function buildUnavailableModelOptionDescriptors(
  selections: ProviderOptions | null | undefined,
): ReadonlyArray<ProviderOptionDescriptor> {
  return (selections ?? []).map((selection) =>
    typeof selection.value === "boolean"
      ? {
          id: selection.id,
          label: savedOptionLabel(selection.id),
          type: "boolean" as const,
          currentValue: selection.value,
        }
      : {
          id: selection.id,
          label: savedOptionLabel(selection.id),
          type: "select" as const,
          options: [{ id: selection.value, label: selection.value }],
          currentValue: selection.value,
        },
  );
}

type TraitsPersistence =
  | {
      threadRef?: ScopedThreadRef;
      draftId?: DraftId;
      onDraftModelOptionsChange?: () => void;
      onModelOptionsChange?: never;
    }
  | {
      threadRef?: undefined;
      onDraftModelOptionsChange?: never;
      onModelOptionsChange: (nextOptions: ProviderOptions | undefined) => void;
    };

function DefaultBadge() {
  return (
    <Badge variant="outline" size="sm" className="min-w-0">
      Default
    </Badge>
  );
}

function getSelectedTraits(
  provider: ProviderDriverKind,
  models: ReadonlyArray<ServerProviderModel>,
  model: string | null | undefined,
  promptUltrathink: PromptUltrathink,
  modelOptions: ProviderOptions | null | undefined,
  allowPromptInjectedEffort: boolean,
  planModeEnabled: boolean,
) {
  const caps = getProviderModelCapabilities(models, model, provider, planModeEnabled);
  const modelIsUnavailable = keepsUnavailableModelOptions(provider, model, models);
  const descriptors = modelIsUnavailable
    ? buildUnavailableModelOptionDescriptors(
        planModeEnabled
          ? modelOptions
          : modelOptions?.filter((option) => option.id !== "agent" || option.value !== "plan"),
      )
    : getProviderOptionDescriptors({
        caps,
        selections: modelOptions,
      });
  const selectDescriptors = descriptors.filter(
    (descriptor): descriptor is Extract<ProviderOptionDescriptor, { type: "select" }> =>
      descriptor.type === "select",
  );
  const booleanDescriptors = descriptors.filter(
    (descriptor): descriptor is Extract<ProviderOptionDescriptor, { type: "boolean" }> =>
      descriptor.type === "boolean",
  );
  const primarySelectDescriptor = selectDescriptors[0] ?? null;
  const contextWindowDescriptor =
    selectDescriptors.find((descriptor) => descriptor.id === "contextWindow") ?? null;
  const agentDescriptor = selectDescriptors.find((descriptor) => descriptor.id === "agent") ?? null;
  const fastModeDescriptor =
    booleanDescriptors.find((descriptor) => descriptor.id === "fastMode") ?? null;
  const thinkingDescriptor =
    booleanDescriptors.find((descriptor) => descriptor.id === "thinking") ?? null;

  const ultrathinkPromptControlled =
    allowPromptInjectedEffort &&
    (primarySelectDescriptor?.promptInjectedValues?.length ?? 0) > 0 &&
    promptUltrathink !== "none";
  const ultrathinkInBodyText = ultrathinkPromptControlled && promptUltrathink === "body";
  const effort =
    (ultrathinkPromptControlled
      ? "ultrathink"
      : getDescriptorStringValue(primarySelectDescriptor)) ?? null;
  const thinkingEnabled =
    typeof thinkingDescriptor?.currentValue === "boolean" ? thinkingDescriptor.currentValue : null;
  const contextWindow = getDescriptorStringValue(contextWindowDescriptor);
  const selectedAgent = getDescriptorStringValue(agentDescriptor);
  const selectedAgentLabel = agentDescriptor
    ? getProviderOptionCurrentLabel(agentDescriptor)
    : null;

  return {
    caps,
    descriptors,
    selectDescriptors,
    booleanDescriptors,
    primarySelectDescriptor,
    contextWindowDescriptor,
    agentDescriptor,
    fastModeDescriptor,
    thinkingDescriptor,
    effort,
    thinkingEnabled,
    contextWindow,
    ultrathinkPromptControlled,
    ultrathinkInBodyText,
    selectedAgent,
    selectedAgentLabel,
    modelIsUnavailable,
  };
}

function getTraitsSectionVisibility(input: {
  provider: ProviderDriverKind;
  models: ReadonlyArray<ServerProviderModel>;
  model: string | null | undefined;
  promptUltrathink?: PromptUltrathink | undefined;
  modelOptions: ProviderOptions | null | undefined;
  allowPromptInjectedEffort?: boolean;
  planModeEnabled: boolean;
}) {
  const selected = getSelectedTraits(
    input.provider,
    input.models,
    input.model,
    input.promptUltrathink ?? "none",
    input.modelOptions,
    input.allowPromptInjectedEffort ?? true,
    input.planModeEnabled,
  );

  const showEffort = selected.primarySelectDescriptor !== null;
  const showThinking = selected.thinkingDescriptor !== null;
  const showFastMode = selected.fastModeDescriptor !== null;
  const showContextWindow = selected.contextWindowDescriptor !== null;
  const showAgent = selected.agentDescriptor !== null;

  return {
    ...selected,
    showEffort,
    showThinking,
    showFastMode,
    showContextWindow,
    showAgent,
    hasAnyControls:
      showEffort ||
      showThinking ||
      showFastMode ||
      showContextWindow ||
      showAgent ||
      (selected.modelIsUnavailable && selected.descriptors.length > 0),
  };
}

/**
 * `modelOptions` must already carry the composer's implicit defaults (see
 * `withImplicitFastModeDefault`) so the persisted selection matches what the
 * picker would write.
 */
export function getReasoningTraitStep(input: {
  provider: ProviderDriverKind;
  instanceId: ProviderInstanceId;
  model: string;
  models: ReadonlyArray<ServerProviderModel>;
  modelOptions: ProviderOptions | undefined;
  reportedModelSelection: ModelSelection | null | undefined;
  prompt: string;
  planModeEnabled: boolean;
  direction: 1 | -1;
}) {
  const selected = getSelectedTraits(
    input.provider,
    input.models,
    input.model,
    readPromptUltrathink(input.prompt),
    input.modelOptions,
    true,
    input.planModeEnabled,
  );
  if (selected.modelIsUnavailable || selected.ultrathinkInBodyText) return null;
  const descriptor = selected.selectDescriptors.find((entry) => isReasoningSelect(entry));
  const choices = descriptor ? selectableProviderOptionChoices(descriptor) : [];
  if (!descriptor || choices.length < 2) return null;
  const isPrimary = descriptor.id === selected.primarySelectDescriptor?.id;
  const current =
    isPrimary && selected.ultrathinkPromptControlled
      ? "ultrathink"
      : getDescriptorStringValue(
          descriptor,
          { instanceId: input.instanceId, model: input.model, options: input.modelOptions ?? [] },
          input.reportedModelSelection,
        );
  const ordered = input.direction > 0 ? descriptor.options : descriptor.options.toReversed();
  const position =
    [current, getDescriptorStringValue(descriptor)]
      .map((value) => ordered.findIndex((option) => option.id === value))
      .find((index) => index >= 0) ?? -1;
  const next = [...ordered.slice(position + 1), ...ordered.slice(0, Math.max(position, 0))].find(
    (option) => choices.includes(option),
  );
  const change = next && getTraitSelectChange(selected, descriptor, input.prompt, next.id);
  return change?.modelOptions ? { prompt: change.prompt, modelOptions: change.modelOptions } : null;
}

export function shouldRenderTraitsControls(input: {
  provider: ProviderDriverKind;
  models: ReadonlyArray<ServerProviderModel>;
  model: string | null | undefined;
  promptUltrathink?: PromptUltrathink | undefined;
  modelOptions: ProviderOptions | null | undefined;
  allowPromptInjectedEffort?: boolean;
  planModeEnabled: boolean;
}): boolean {
  return getTraitsSectionVisibility(input).hasAnyControls;
}

export interface TraitsMenuContentProps {
  provider: ProviderDriverKind;
  instanceId?: ProviderInstanceId;
  models: ReadonlyArray<ServerProviderModel>;
  model: string | null | undefined;
  promptUltrathink?: PromptUltrathink | undefined;
  /** Receives an edit of the live prompt; the picker never holds the prompt text itself. */
  onPromptEdit?: (edit: (prompt: string) => string) => void;
  modelOptions?: ProviderOptions | null | undefined;
  reportedModelSelection?: ModelSelection | null | undefined;
  allowPromptInjectedEffort?: boolean;
  planModeEnabled: boolean;
  triggerClassName?: string;
  isComposerOwned?: boolean;
  /** Composer only: the effort popover's model row reopens the model picker. */
  onOpenModelPicker?: () => void;
}

type SelectDescriptor = Extract<ProviderOptionDescriptor, { type: "select" }>;

/** Shared selection state and writers for the traits menu and the composer effort popover. */
function useTraitsController({
  provider,
  instanceId,
  models,
  model,
  promptUltrathink,
  onPromptEdit,
  modelOptions,
  reportedModelSelection,
  allowPromptInjectedEffort = true,
  planModeEnabled,
  persistence,
}: Omit<TraitsMenuContentProps, "triggerClassName" | "isComposerOwned" | "onOpenModelPicker"> & {
  persistence: TraitsPersistence;
}) {
  const modelSelection =
    instanceId && model ? { instanceId, model, options: modelOptions ?? [] } : null;
  const setProviderModelOptions = useComposerDraftStore((store) => store.setProviderModelOptions);
  const updateModelOptions = (nextOptions: ProviderOptions | undefined) => {
    if ("onModelOptionsChange" in persistence) {
      persistence.onModelOptionsChange(nextOptions);
      return;
    }
    const threadTarget = persistence.threadRef ?? persistence.draftId;
    if (!threadTarget) {
      return;
    }
    setProviderModelOptions(threadTarget, provider, nextOptions, {
      ...(instanceId ? { instanceId } : {}),
      model,
      persistSticky: true,
    });
    persistence.onDraftModelOptionsChange?.();
  };
  const visibility = getTraitsSectionVisibility({
    provider,
    models,
    model,
    promptUltrathink,
    modelOptions,
    allowPromptInjectedEffort,
    planModeEnabled,
  });
  const { descriptors, primarySelectDescriptor, ultrathinkPromptControlled, ultrathinkInBodyText } =
    visibility;
  const updateDescriptors = (nextDescriptors: ReadonlyArray<ProviderOptionDescriptor>) => {
    updateModelOptions(buildProviderOptionSelectionsFromDescriptors(nextDescriptors));
  };

  const handleSelectChange = (descriptor: SelectDescriptor, value: string) => {
    // Whether a pick applies, and the options it writes, do not depend on the prompt text.
    const change = getTraitSelectChange(visibility, descriptor, "", value);
    if (!change) return;
    onPromptEdit?.(
      (prompt) => getTraitSelectChange(visibility, descriptor, prompt, value)?.prompt ?? prompt,
    );
    updateModelOptions(change.modelOptions);
  };
  const handleBooleanChange = (descriptorId: string, value: boolean) => {
    updateDescriptors(replaceDescriptorCurrentValue(descriptors, descriptorId, value));
  };
  /** The selected value, reading prompt-controlled ultrathink back into the primary select. */
  const selectedSelectValue = (descriptor: SelectDescriptor) =>
    ultrathinkPromptControlled && descriptor.id === primarySelectDescriptor?.id
      ? "ultrathink"
      : getDescriptorStringValue(descriptor, modelSelection, reportedModelSelection);
  /** Body text that says "ultrathink" pins the primary select until the user removes it. */
  const isSelectLocked = (descriptor: SelectDescriptor) =>
    ultrathinkInBodyText && descriptor.id === primarySelectDescriptor?.id;

  return {
    ...visibility,
    modelSelection,
    handleSelectChange,
    handleBooleanChange,
    selectedSelectValue,
    isSelectLocked,
  };
}

export const TraitsMenuContent = memo(function TraitsMenuContentImpl({
  provider,
  instanceId,
  models,
  model,
  promptUltrathink,
  onPromptEdit,
  modelOptions,
  reportedModelSelection,
  allowPromptInjectedEffort = true,
  planModeEnabled,
  triggerClassName: _triggerClassName,
  isComposerOwned: _isComposerOwned,
  onOpenModelPicker: _onOpenModelPicker,
  ...persistence
}: TraitsMenuContentProps & TraitsPersistence) {
  const {
    descriptors,
    selectDescriptors,
    booleanDescriptors,
    hasAnyControls,
    modelIsUnavailable,
    modelSelection,
    handleSelectChange,
    handleBooleanChange,
    selectedSelectValue,
    isSelectLocked,
  } = useTraitsController({
    provider,
    ...(instanceId ? { instanceId } : {}),
    models,
    model,
    promptUltrathink,
    ...(onPromptEdit ? { onPromptEdit } : {}),
    modelOptions,
    reportedModelSelection,
    allowPromptInjectedEffort,
    planModeEnabled,
    persistence,
  });

  if (!hasAnyControls) {
    return null;
  }

  if (modelIsUnavailable) {
    return (
      <>
        {descriptors.map((descriptor, index) => {
          const value = getProviderOptionCurrentLabel(
            descriptor,
            modelSelection,
            reportedModelSelection,
          );
          if (!value) return null;
          return (
            <div key={descriptor.id}>
              {index > 0 ? <MenuDivider /> : null}
              <MenuGroup>
                <div className="px-2 pt-1.5 pb-1 font-medium text-muted-foreground text-xs">
                  {descriptor.label}
                </div>
                <div className="px-2 pb-1.5 text-muted-foreground/80 text-xs">{value}</div>
              </MenuGroup>
            </div>
          );
        })}
      </>
    );
  }

  return (
    <>
      {selectDescriptors.map((descriptor, index) => {
        const selectedValue = selectedSelectValue(descriptor) ?? "";

        return (
          <div key={descriptor.id}>
            {index > 0 ? <MenuDivider /> : null}
            <MenuGroup>
              <div className="px-2 pt-1.5 pb-1 font-medium text-muted-foreground text-xs">
                {descriptor.label}
              </div>
              {isSelectLocked(descriptor) ? (
                <div className="px-2 pb-1.5 text-muted-foreground/80 text-xs">
                  Your prompt contains &quot;ultrathink&quot; in the text. Remove it to change this
                  option.
                </div>
              ) : null}
              <MenuRadioGroup
                value={selectedValue}
                onValueChange={(value) => handleSelectChange(descriptor, value)}
              >
                {selectableProviderOptionChoices(descriptor).map((option) => (
                  <MenuRadioItem
                    key={option.id}
                    value={option.id}
                    hideIndicator
                    closeOnClick
                    disabled={isSelectLocked(descriptor)}
                  >
                    <span className="flex w-full min-w-0 flex-col">
                      <span className="flex min-w-0 items-center gap-1">
                        <span className="min-w-0 truncate">{option.label}</span>
                        {option.isDefault ? <DefaultBadge /> : null}
                      </span>
                      {option.description ? (
                        <span className="max-w-56 text-pretty text-muted-foreground/80 text-xs">
                          {option.description}
                        </span>
                      ) : null}
                    </span>
                  </MenuRadioItem>
                ))}
              </MenuRadioGroup>
            </MenuGroup>
          </div>
        );
      })}
      {booleanDescriptors.map((descriptor, index) => {
        const selectedValue = descriptor.currentValue === true ? "on" : "off";

        return (
          <div key={descriptor.id}>
            {index > 0 || selectDescriptors.length > 0 ? <MenuDivider /> : null}
            <MenuGroup>
              <div className="px-2 py-1.5 font-medium text-muted-foreground text-xs">
                {descriptor.label}
              </div>
              <MenuRadioGroup
                value={selectedValue}
                onValueChange={(value) => {
                  handleBooleanChange(descriptor.id, value === "on");
                }}
              >
                {(["on", "off"] as const).map((value) => (
                  <MenuRadioItem key={value} value={value} hideIndicator closeOnClick>
                    <span className="flex w-full min-w-0 items-center justify-between gap-3">
                      <span>{value === "on" ? "On" : "Off"}</span>
                    </span>
                  </MenuRadioItem>
                ))}
              </MenuRadioGroup>
            </MenuGroup>
          </div>
        );
      })}
    </>
  );
});

export const TraitsPicker = memo(function TraitsPicker({
  provider,
  instanceId,
  models,
  model,
  promptUltrathink,
  onPromptEdit,
  modelOptions,
  reportedModelSelection,
  allowPromptInjectedEffort = true,
  planModeEnabled,
  triggerClassName,
  isComposerOwned,
  onOpenModelPicker,
  size = "sm",
  hidden = false,
  disabled = false,
  ...persistence
}: TraitsMenuContentProps &
  TraitsPersistence & {
    size?: ComposerControlSize;
    hidden?: boolean;
    disabled?: boolean;
  }) {
  const composerFloatingLayerProps = useComposerMenuProps();
  const [isMenuOpen, setIsMenuOpen] = useComposerMenuState(hidden || disabled);
  const { descriptors, primarySelectDescriptor, ultrathinkPromptControlled } =
    getTraitsSectionVisibility({
      provider,
      models,
      model,
      promptUltrathink,
      modelOptions,
      allowPromptInjectedEffort,
      planModeEnabled,
    });
  if (
    !shouldRenderTraitsControls({
      provider,
      models,
      model,
      promptUltrathink,
      modelOptions,
      allowPromptInjectedEffort,
      planModeEnabled,
    })
  ) {
    return null;
  }

  const { label: triggerLabel } = buildTraitsTriggerDisplay({
    provider,
    descriptors,
    primarySelectDescriptorId: primarySelectDescriptor?.id ?? null,
    ultrathinkPromptControlled,
    modelSelection: instanceId && model ? { instanceId, model, options: modelOptions ?? [] } : null,
    reportedModelSelection,
  });
  const isCodexStyle = provider === "codex";

  if (isComposerOwned) {
    return (
      <ComposerTraitsPicker
        traitsInput={{
          provider,
          ...(instanceId ? { instanceId } : {}),
          models,
          model,
          promptUltrathink,
          ...(onPromptEdit ? { onPromptEdit } : {}),
          modelOptions,
          reportedModelSelection,
          allowPromptInjectedEffort,
          planModeEnabled,
          persistence,
        }}
        triggerLabel={triggerLabel}
        size={size}
        hidden={hidden}
        disabled={disabled}
        {...(triggerClassName !== undefined ? { triggerClassName } : {})}
        {...(onOpenModelPicker ? { onOpenModelPicker } : {})}
      />
    );
  }

  return (
    <Menu
      open={isMenuOpen}
      onOpenChange={(open) => {
        setIsMenuOpen(open && !disabled);
      }}
    >
      <Tooltip>
        <TooltipTrigger
          render={
            <MenuTrigger
              render={
                <ComposerControl
                  disabled={disabled}
                  aria-label={triggerLabel}
                  data-composer-shortcut={isComposerOwned ? "composer.effort" : undefined}
                  size={size}
                  className={cn(
                    isCodexStyle
                      ? "min-w-0 max-w-40 shrink justify-start overflow-hidden whitespace-nowrap sm:max-w-48"
                      : "shrink-0 whitespace-nowrap",
                    triggerClassName,
                  )}
                />
              }
            />
          }
        >
          {isCodexStyle ? (
            <span
              className={cn(
                "flex min-w-0 w-full items-center",
                size === "xs" ? "gap-1" : "gap-1.5",
              )}
            >
              <ComposerControlIcon icon={GaugeIcon} size={size} />
              <span data-composer-control-label className="min-w-0 truncate">
                {triggerLabel}
              </span>
              <ComposerControlChevron size={size} />
            </span>
          ) : (
            <>
              <ComposerControlIcon icon={GaugeIcon} size={size} />
              <span data-composer-control-label>{triggerLabel}</span>
              <ComposerControlChevron size={size} />
            </>
          )}
        </TooltipTrigger>
        <TooltipPopup side="top">{triggerLabel}</TooltipPopup>
      </Tooltip>
      <MenuPopup align="start" {...(isComposerOwned ? composerFloatingLayerProps : {})}>
        <TraitsMenuContent
          provider={provider}
          {...(instanceId ? { instanceId } : {})}
          models={models}
          model={model}
          promptUltrathink={promptUltrathink}
          {...(onPromptEdit ? { onPromptEdit } : {})}
          modelOptions={modelOptions}
          reportedModelSelection={reportedModelSelection}
          allowPromptInjectedEffort={allowPromptInjectedEffort}
          planModeEnabled={planModeEnabled}
          {...persistence}
        />
      </MenuPopup>
    </Menu>
  );
});

/**
 * The composer's reasoning control: a bare label that opens the current step, the model it
 * applies to, and a segmented control over the model's reasoning steps. Remaining traits (speed,
 * context, agent) stay reachable below the segmented control.
 */
function ComposerTraitsPicker({
  traitsInput,
  triggerLabel,
  size,
  hidden,
  disabled,
  triggerClassName,
  onOpenModelPicker,
}: {
  traitsInput: Parameters<typeof useTraitsController>[0];
  triggerLabel: string;
  size: ComposerControlSize;
  hidden: boolean;
  disabled: boolean;
  triggerClassName?: string;
  onOpenModelPicker?: () => void;
}) {
  const composerFloatingLayerProps = useComposerMenuProps();
  const [open, setOpen] = useComposerMenuState(hidden || disabled);
  const activeSegmentRef = useRef<HTMLButtonElement>(null);
  const radioGroupRef = useRef<HTMLDivElement>(null);
  const controller = useTraitsController(traitsInput);
  const reasoningDescriptor = controller.modelIsUnavailable
    ? null
    : findReasoningDescriptor(controller.selectDescriptors);
  const stepIndex = reasoningDescriptor
    ? resolveEffortStepIndex(
        reasoningDescriptor,
        controller.selectedSelectValue(reasoningDescriptor),
      )
    : 0;
  const steps = reasoningDescriptor ? selectableProviderOptionChoices(reasoningDescriptor) : [];
  const reasoningLocked = reasoningDescriptor
    ? controller.isSelectLocked(reasoningDescriptor)
    : false;
  const selectedStep = steps[stepIndex];
  const heading = controller.ultrathinkPromptControlled
    ? triggerLabel
    : (selectedStep?.label ?? triggerLabel);
  const otherSelects = controller.modelIsUnavailable
    ? []
    : controller.selectDescriptors.filter((descriptor) => descriptor !== reasoningDescriptor);
  const booleans = controller.modelIsUnavailable ? [] : controller.booleanDescriptors;
  const normalizedModel = normalizeModelSlug(traitsInput.model, traitsInput.provider);
  const modelEntry = traitsInput.models.find((candidate) => candidate.slug === normalizedModel);
  const modelLabel = modelEntry
    ? getTriggerDisplayModelName(modelEntry, traitsInput.provider)
    : (traitsInput.model ?? "");
  const fullModelLabel = modelEntry ? getDisplayModelName(modelEntry) : modelLabel;

  const selectStepByIndex = (nextIndex: number) => {
    if (!reasoningDescriptor || reasoningLocked || steps.length === 0) return;
    const clamped = Math.max(0, Math.min(steps.length - 1, nextIndex));
    const option = steps[clamped];
    if (!option) return;
    const radios = radioGroupRef.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    radios?.[clamped]?.focus();
    if (clamped !== stepIndex || controller.ultrathinkPromptControlled) {
      controller.handleSelectChange(reasoningDescriptor, option.id);
    }
  };

  return (
    <Popover open={open} onOpenChange={(next) => setOpen(next && !disabled)}>
      <PopoverTrigger
        render={
          <ComposerControl
            disabled={disabled}
            aria-label={`Reasoning: ${triggerLabel}`}
            data-composer-shortcut="composer.effort"
            data-chat-composer-traits-trigger="true"
            size={size}
            className={cn(
              "min-w-0 max-w-40 shrink-0 text-muted-foreground sm:max-w-48",
              triggerClassName,
            )}
          />
        }
      >
        <span className="min-w-0 truncate [text-box:trim-both_cap_alphabetic] supports-[text-box:trim-both_cap_alphabetic]:py-1.5">
          {triggerLabel}
        </span>
      </PopoverTrigger>
      <PopoverPopup
        {...composerFloatingLayerProps}
        side="top"
        align="end"
        padding="none"
        width="sm"
        initialFocus={reasoningDescriptor && !reasoningLocked ? activeSegmentRef : true}
      >
        <div className="flex flex-col gap-2.5 p-3" data-chat-composer-traits-popover="true">
          <div className="flex min-w-0 flex-col gap-0.5">
            <div className="flex items-baseline justify-between gap-2">
              <span className="text-xs font-medium text-(--fg-muted)">
                {reasoningDescriptor?.label ?? "Reasoning"}
              </span>
              <div className="text-[13px] font-semibold leading-5 text-(--fg-primary)" aria-live="polite">
                {heading}
              </div>
            </div>
            {modelLabel ? (
              onOpenModelPicker ? (
                <button
                  type="button"
                  className="flex max-w-full cursor-pointer items-center gap-0.5 self-start rounded-md text-xs text-(--fg-muted) outline-none hover:text-(--fg-primary) focus-visible:ring-2 focus-visible:ring-ring"
                  aria-label={`Change model, current ${fullModelLabel}`}
                  onClick={() => {
                    setOpen(false);
                    onOpenModelPicker();
                  }}
                >
                  <span className="min-w-0 truncate">{modelLabel}</span>
                  <ChevronRightIcon aria-hidden="true" className="size-3.5 shrink-0" />
                </button>
              ) : (
                <div className="max-w-full truncate text-xs text-(--fg-muted)">
                  {modelLabel}
                </div>
              )
            ) : null}
          </div>
          {reasoningDescriptor ? (
            <div
              ref={radioGroupRef}
              role="radiogroup"
              aria-label={reasoningDescriptor.label}
              aria-disabled={reasoningLocked || undefined}
              data-effort-segmented=""
              onKeyDown={(event) => {
                if (isImeComposingEvent(event) || reasoningLocked || steps.length === 0) return;
                if (event.key === "ArrowRight" || event.key === "ArrowDown") {
                  event.preventDefault();
                  selectStepByIndex(stepIndex + 1);
                } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
                  event.preventDefault();
                  selectStepByIndex(stepIndex - 1);
                } else if (event.key === "Home") {
                  event.preventDefault();
                  selectStepByIndex(0);
                } else if (event.key === "End") {
                  event.preventDefault();
                  selectStepByIndex(steps.length - 1);
                }
              }}
              className={cn(
                "flex w-full items-center gap-0.5 rounded-lg bg-(--surface-bevel-outer) p-[3px]",
                reasoningLocked && "opacity-64",
              )}
            >
              {steps.map((option, index) => {
                const active = index === stepIndex;
                return (
                  <button
                    key={option.id}
                    ref={active ? activeSegmentRef : undefined}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    aria-disabled={reasoningLocked || undefined}
                    tabIndex={active ? 0 : -1}
                    onClick={() => {
                      if (!reasoningLocked && (index !== stepIndex || controller.ultrathinkPromptControlled)) {
                        controller.handleSelectChange(reasoningDescriptor, option.id);
                      }
                    }}
                    className={cn(
                      "min-w-0 flex-1 cursor-pointer truncate rounded-[6px] px-2 py-1 text-center text-xs outline-none transition-[background-color,color] duration-90 ease-out hover:duration-0 focus-visible:ring-2 focus-visible:ring-ring",
                      reasoningLocked && "cursor-not-allowed",
                      active
                        ? "bg-(--surface-row-active) font-semibold text-(--fg-primary) ring-1 ring-inset ring-(--border-bevel-inner) shadow-xs"
                        : "font-medium text-(--fg-muted) hover:bg-(--surface-row-hover) hover:text-(--fg-primary)",
                    )}
                  >
                    {option.label}
                  </button>
                );
              })}
            </div>
          ) : null}
          {selectedStep?.description && !reasoningLocked ? (
            <div className="text-pretty text-xs leading-[1.4] text-(--fg-muted)">
              {selectedStep.description}
            </div>
          ) : null}
          {reasoningLocked ? (
            <div className="text-pretty text-xs leading-[1.4] text-(--fg-muted)">
              Your prompt contains &quot;ultrathink&quot; in the text. Remove it to change{" "}
              {reasoningDescriptor?.label.toLowerCase()}.
            </div>
          ) : null}
          {controller.modelIsUnavailable
            ? controller.descriptors.map((descriptor) => {
                const value = getProviderOptionCurrentLabel(
                  descriptor,
                  controller.modelSelection,
                  traitsInput.reportedModelSelection,
                );
                if (!value) return null;
                return (
                  <div
                    key={descriptor.id}
                    className="flex items-center justify-between gap-3 text-xs"
                  >
                    <span className="text-muted-foreground">{descriptor.label}</span>
                    <span className="truncate text-foreground">{value}</span>
                  </div>
                );
              })
            : null}
          {otherSelects.map((descriptor) => {
            const selectedValue = controller.selectedSelectValue(descriptor) ?? "";
            return (
              <div key={descriptor.id} className="flex flex-col gap-1.5">
                <span className="font-medium text-muted-foreground text-xs">
                  {descriptor.label}
                </span>
                <ToggleGroup
                  aria-label={descriptor.label}
                  className="w-full flex-wrap"
                  value={[selectedValue]}
                  disabled={controller.isSelectLocked(descriptor)}
                  onValueChange={(values) => {
                    const value = values[0];
                    if (typeof value === "string") controller.handleSelectChange(descriptor, value);
                  }}
                >
                  {selectableProviderOptionChoices(descriptor).map((option) => (
                    <ToggleGroupItem
                      key={option.id}
                      value={option.id}
                      className="flex-auto"
                      {...(option.description ? { title: option.description } : {})}
                    >
                      {option.label}
                    </ToggleGroupItem>
                  ))}
                </ToggleGroup>
              </div>
            );
          })}
          {booleans.map((descriptor) => (
            <label
              key={descriptor.id}
              className="flex cursor-pointer items-center justify-between gap-3 text-xs"
            >
              <span className="font-medium text-muted-foreground">{descriptor.label}</span>
              <Switch
                size="sm"
                checked={descriptor.currentValue === true}
                onCheckedChange={(checked) =>
                  controller.handleBooleanChange(descriptor.id, checked)
                }
              />
            </label>
          ))}
        </div>
      </PopoverPopup>
    </Popover>
  );
}
