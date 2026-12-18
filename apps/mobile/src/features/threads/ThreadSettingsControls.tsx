import { getDescriptorStringValue } from "@goat2/client-runtime/model-traits";
import { stripModelQualifier } from "@goat2/client-runtime/model-short-name";
import type { ProviderOptionDescriptor } from "@goat2/contracts";
import { getProviderOptionCurrentLabel } from "@goat2/shared/model";
import { useAtomValue } from "@effect/atom-react";
import type { MenuAction } from "@react-native-menu/menu";
import { Pressable, StyleSheet, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { Menu } from "../../components/ui/Menu";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { PLAN_MODE_ENABLED, providerOffersPlan } from "../../state/legacy-plan-mode";
import { environmentServerConfigsAtom } from "../../state/server";
import { ReasoningStepSlider } from "./ReasoningStepSlider";
import { useThreadSettingsSession } from "./thread-settings-session";
import {
  effortStepChanges,
  extraOptionDescriptors,
  extraOptionsSummary,
  resolveEffortModel,
  resolveSpeedControl,
  type SpeedLevel,
} from "./thread-settings-traits-model";

type SelectDescriptor = Extract<ProviderOptionDescriptor, { type: "select" }>;
type MenuEntry = { readonly action: MenuAction; readonly handlers: ReadonlyMap<string, () => void> };

/** Everything the two stages of the sheet read from the session: one derivation for both. */
export function useThreadSettingsControls() {
  const session = useThreadSettingsSession();
  const configs = useAtomValue(environmentServerConfigsAtom);
  const selectedProvider = session.environmentId
    ? (configs
        .get(session.environmentId)
        ?.providers.find((provider) => provider.instanceId === session.providerInstanceId) ?? null)
    : null;
  const primaryId = session.promptTraits.primarySelectDescriptor?.id;
  const selectedValue = (descriptor: SelectDescriptor) =>
    descriptor.id === primaryId && session.promptTraits.ultrathinkPromptControlled
      ? "ultrathink"
      : getDescriptorStringValue(
          descriptor,
          session.appliedModelSelection,
          session.reportedModelSelection,
        );
  const effort = resolveEffortModel({ descriptors: session.descriptors, selectedValue });
  const speed = resolveSpeedControl(session.descriptors);
  const extras = extraOptionDescriptors({ descriptors: session.descriptors, effort, speed });
  const reasoningLocked =
    effort.reasoning !== null &&
    effort.reasoning.id === primaryId &&
    session.promptTraits.ultrathinkInBodyText;
  const ultrathink =
    effort.reasoning !== null &&
    effort.reasoning.id === primaryId &&
    session.promptTraits.ultrathinkPromptControlled;
  const persistence = session.persistence;
  const persistent = persistence?.enabled === true;
  const model = session.appliedModel;
  // Same label as the web composer: the short name, without the sub-provider prefix.
  const modelLabel = model
    ? stripModelQualifier(model.shortName ?? model.label, model.subtitle)
    : (session.appliedModelSelection?.model ?? "Choose a model");
  const fullModelLabel = model ? stripModelQualifier(model.label, model.subtitle) : modelLabel;
  const runtimeLabel =
    session.runtimeModeChoices.find((choice) => choice.mode === session.runtimeMode)?.label ??
    session.runtimeMode ??
    "";
  // Build/Plan only while the Plan switch is on and the host says this provider enforces Plan; a Plan thread on a
  // provider that lost it (or a thread this phone cannot switch) shows its mode read-only.
  const showInteractionMode =
    providerOffersPlan(selectedProvider) && session.onUpdateInteractionMode !== undefined;
  const showMirroredPlan =
    PLAN_MODE_ENABLED && !showInteractionMode && session.interactionMode === "plan";
  const commitStep = (index: number) => {
    const changes = effortStepChanges(effort, index);
    if (changes.length === 0) return;
    if (reasoningLocked) {
      Dialog.alert(
        "Reasoning controlled by prompt",
        'Your prompt contains "ultrathink" in the text. Remove it to change this option.',
      );
      return;
    }
    session.applyOptionChanges(changes, { leavePersistence: persistent });
  };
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
  const extrasSummary = extraOptionsSummary(
    extras,
    session.appliedModelSelection,
    session.reportedModelSelection,
  );
  return {
    session,
    selectedProvider,
    effort,
    speed,
    extras,
    extrasSummary,
    reasoningLocked,
    ultrathink,
    persistence,
    persistent,
    model,
    modelLabel,
    fullModelLabel,
    runtimeLabel,
    showInteractionMode,
    showMirroredPlan,
    commitStep,
    selectChoice,
  };
}

export type ThreadSettingsControls = ReturnType<typeof useThreadSettingsControls>;

/** The effort title: the step under the finger, Persistent, or what the model offers instead. */
export function effortTitle(controls: ThreadSettingsControls, previewIndex: number | null): string {
  if (controls.persistent && previewIndex === null) return "Persistent";
  if (controls.ultrathink && previewIndex === null) return "Ultrathink";
  if (controls.effort.reasoning) {
    return controls.effort.steps[previewIndex ?? controls.effort.index]?.label ?? "";
  }
  return controls.model || controls.session.appliedModelSelection ? "Standard" : "Reasoning";
}

function speedSymbol(level: SpeedLevel) {
  return level === "standard" ? "bolt" : "bolt.fill";
}

/** One bolt for Fast, two for Ultrafast, the outline for Standard: monochrome, no glow. */
export function SpeedGlyph(props: { readonly level: SpeedLevel; readonly size: number }) {
  return (
    <View className="flex-row items-center">
      <SymbolView
        name={speedSymbol(props.level)}
        size={props.size}
        tintColorClassName="accent-icon"
        type="monochrome"
      />
      {props.level === "ultrafast" ? (
        <SymbolView
          name="bolt.fill"
          size={props.size}
          tintColorClassName="accent-icon"
          type="monochrome"
          style={{ marginLeft: -Math.round(props.size / 4) }}
        />
      ) : null}
    </View>
  );
}

function runMenuAction(handlers: ReadonlyMap<string, () => void>, id: string) {
  handlers.get(id)?.();
}

function speedMenu(controls: ThreadSettingsControls): MenuEntry | null {
  const speed = controls.speed;
  if (!speed) return null;
  const handlers = new Map<string, () => void>();
  const subactions = speed.choices.map((choice) => {
    const id = "speed:" + choice.id;
    handlers.set(id, () => {
      const change = speed.changeFor(choice.id);
      if (change) controls.session.applyOptionChange(change.id, change.value);
    });
    return {
      id,
      title: choice.label,
      ...(choice.description ? { subtitle: choice.description } : {}),
      state: choice.id === speed.currentId ? ("on" as const) : ("off" as const),
    };
  });
  return { action: { id: "speed", title: "Speed", subactions }, handlers };
}

function optionActions(
  controls: ThreadSettingsControls,
  handlers: Map<string, () => void>,
): MenuAction[] {
  const { session } = controls;
  const actions: MenuAction[] = controls.extras.flatMap((descriptor): MenuAction[] => {
    if (descriptor.type === "boolean") {
      const id = "bool:" + descriptor.id;
      handlers.set(id, () => session.applyOptionChange(descriptor.id, descriptor.currentValue !== true));
      return [{ id, title: descriptor.label, state: descriptor.currentValue === true ? "on" : "off" }];
    }
    const current = getDescriptorStringValue(
      descriptor,
      session.appliedModelSelection,
      session.reportedModelSelection,
    );
    const currentLabel = getProviderOptionCurrentLabel(
      descriptor,
      session.appliedModelSelection,
      session.reportedModelSelection,
    );
    return [
      {
        id: "select:" + descriptor.id,
        title: descriptor.label,
        ...(currentLabel ? { subtitle: currentLabel } : {}),
        subactions: descriptor.options
          .filter((option) => !descriptor.promptInjectedValues?.includes(option.id))
          .map((option) => {
            const id = "select:" + descriptor.id + ":" + option.id;
            handlers.set(id, () => controls.selectChoice(descriptor, option.id));
            return {
              id,
              title: option.label,
              ...(option.description ? { subtitle: option.description } : {}),
              state: option.id === current ? ("on" as const) : ("off" as const),
            };
          }),
      },
    ];
  });
  if (controls.showInteractionMode) {
    const choices = [
      { id: "default", label: "Build" },
      { id: "plan", label: "Plan" },
    ] as const;
    actions.push({
      id: "mode",
      title: "Mode",
      subtitle: session.interactionMode === "plan" ? "Plan" : "Build",
      subactions: choices.map((choice) => {
        const id = "mode:" + choice.id;
        handlers.set(id, () => session.onUpdateInteractionMode?.(choice.id));
        return {
          id,
          title: choice.label,
          state: (session.interactionMode ?? "default") === choice.id ? ("on" as const) : ("off" as const),
        };
      }),
    });
  } else if (controls.showMirroredPlan) {
    actions.push({ id: "mode", title: "Mode", subtitle: "Plan", attributes: { disabled: true } });
  }
  return actions;
}

function runtimeActions(
  controls: ThreadSettingsControls,
  handlers: Map<string, () => void>,
): MenuAction[] {
  const { session } = controls;
  if (session.runtimeMode === null || !session.onUpdateRuntimeMode) return [];
  return session.runtimeModeChoices.map((choice) => {
    const id = "runtime:" + choice.mode;
    handlers.set(id, () => session.onUpdateRuntimeMode?.(choice.mode));
    return {
      id,
      title: choice.label,
      ...(choice.description ? { subtitle: choice.description } : {}),
      state: choice.mode === session.runtimeMode ? ("on" as const) : ("off" as const),
    };
  });
}

function DropdownMenu(props: {
  readonly title: string;
  readonly actions: MenuAction[];
  readonly handlers: ReadonlyMap<string, () => void>;
  readonly children: React.ReactNode;
}) {
  return (
    <Menu
      title={props.title}
      actions={props.actions}
      onPressAction={({ nativeEvent }) => runMenuAction(props.handlers, nativeEvent.event)}
    >
      {props.children}
    </Menu>
  );
}

const CORNER_CLASS = "size-11 items-center justify-center rounded-full active:bg-subtle";

/** Top-left: the Speed menu, or a spacer that keeps the title centred when the model has no Speed. */
export function SpeedCorner(props: { readonly controls: ThreadSettingsControls }) {
  const gt = useSafeGT();
  const menu = speedMenu(props.controls);
  const speed = props.controls.speed;
  if (!menu || !speed) return <View className="size-11" />;
  const current = speed.choices.find((choice) => choice.id === speed.currentId)?.label ?? "";
  return (
    <DropdownMenu title={gt("Speed")} actions={menu.action.subactions ?? []} handlers={menu.handlers}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Speed") + ", " + current}
        className={cn(CORNER_CLASS, speed.level !== "standard" && "bg-subtle-strong")}
      >
        <SpeedGlyph level={speed.level} size={16} />
      </Pressable>
    </DropdownMenu>
  );
}

/** Top-right: model options, Mode and Runtime in one native menu. */
export function OptionsCorner(props: { readonly controls: ThreadSettingsControls }) {
  const gt = useSafeGT();
  const { controls } = props;
  const handlers = new Map<string, () => void>();
  const options = optionActions(controls, handlers);
  const runtime = runtimeActions(controls, handlers);
  const actions: MenuAction[] = [
    ...options,
    ...(runtime.length > 0
      ? [{ id: "runtime", title: "Runtime", subtitle: controls.runtimeLabel, subactions: runtime }]
      : controls.session.runtimeMode !== null
        ? [{ id: "runtime", title: "Runtime", subtitle: controls.runtimeLabel, attributes: { disabled: true } }]
        : []),
  ];
  if (actions.length === 0) return <View className="size-11" />;
  return (
    <DropdownMenu title={gt("Options")} actions={actions} handlers={handlers}>
      <Pressable accessibilityRole="button" accessibilityLabel={gt("Options")} className={CORNER_CLASS}>
        <SymbolView
          name="slider.horizontal.3"
          size={16}
          tintColorClassName="accent-icon"
          type="monochrome"
        />
      </Pressable>
    </DropdownMenu>
  );
}

/** The slider with Persistent's ∞ beside it, shared by the effort sheet and the model picker's deck. */
export function EffortSliderRow(props: {
  readonly controls: ThreadSettingsControls;
  readonly showLabels: boolean;
  readonly onPreview: (index: number | null) => void;
}) {
  const gt = useSafeGT();
  const { controls } = props;
  const persistence = controls.persistence;
  return (
    <View className="flex-row items-start gap-2">
      <View className="min-w-0 flex-1">
        <ReasoningStepSlider
          label={controls.effort.reasoning?.label ?? "Reasoning"}
          steps={controls.effort.steps}
          index={controls.effort.index}
          disabled={controls.reasoningLocked || (controls.persistent && persistence?.disabled === true)}
          dimmed={controls.persistent}
          showLabels={props.showLabels}
          onPreview={props.onPreview}
          onCommit={controls.commitStep}
        />
      </View>
      {persistence ? (
        <Pressable
          accessibilityRole="switch"
          accessibilityState={{ checked: persistence.enabled, disabled: persistence.disabled }}
          accessibilityLabel={gt("Persistence mode")}
          accessibilityHint={gt("Keeps working on longer tasks in this thread. May use more time and tokens.")}
          onPress={persistence.toggle}
          disabled={persistence.disabled}
          hitSlop={5}
          className={cn(
            "mt-[5px] size-[34px] items-center justify-center rounded-full border border-border",
            persistence.enabled ? "bg-primary" : "bg-subtle-strong active:bg-subtle",
            persistence.disabled && "opacity-50",
          )}
        >
          <SymbolView
            name="infinity"
            size={16}
            tintColorClassName={persistence.enabled ? "accent-primary-foreground" : "accent-icon"}
            type="monochrome"
          />
        </Pressable>
      ) : null}
    </View>
  );
}

function FooterTrigger(props: {
  readonly accessibilityLabel: string;
  readonly icon?: React.ReactNode;
  readonly label: string;
  readonly interactive: boolean;
}) {
  return (
    <Pressable
      accessibilityRole={props.interactive ? "button" : undefined}
      accessibilityLabel={props.accessibilityLabel}
      disabled={!props.interactive}
      className="min-h-11 min-w-0 shrink flex-row items-center gap-1.5 rounded-lg px-2 active:bg-subtle"
    >
      {props.icon}
      <Text numberOfLines={1} className="shrink text-sm font-goat-medium text-foreground-muted">
        {props.label}
      </Text>
      {props.interactive ? (
        <SymbolView name="chevron.down" size={10} tintColorClassName="accent-icon-subtle" type="monochrome" />
      ) : null}
    </Pressable>
  );
}

/** The one hairline row of dropdowns: Speed and options on the left, Runtime on the right. */
export function ThreadSettingsFooter(props: { readonly controls: ThreadSettingsControls }) {
  const gt = useSafeGT();
  const { controls } = props;
  const speedEntry = speedMenu(controls);
  const speed = controls.speed;
  const optionHandlers = new Map<string, () => void>();
  const options = optionActions(controls, optionHandlers);
  const runtimeHandlers = new Map<string, () => void>();
  const runtime = runtimeActions(controls, runtimeHandlers);
  const speedLabel = speed?.choices.find((choice) => choice.id === speed.currentId)?.label ?? "";
  const optionsLabel = controls.extrasSummary || gt("Options");
  return (
    <View
      className="flex-row items-center justify-between gap-2 border-border-subtle px-2 pt-1"
      style={{ borderTopWidth: StyleSheet.hairlineWidth }}
    >
      <View className="min-w-0 shrink flex-row items-center">
        {speedEntry && speed ? (
          <DropdownMenu
            title={gt("Speed")}
            actions={speedEntry.action.subactions ?? []}
            handlers={speedEntry.handlers}
          >
            <FooterTrigger
              accessibilityLabel={gt("Speed") + ", " + speedLabel}
              icon={<SpeedGlyph level={speed.level} size={12} />}
              label={speedLabel}
              interactive
            />
          </DropdownMenu>
        ) : null}
        {options.length > 0 ? (
          <DropdownMenu title={gt("Options")} actions={options} handlers={optionHandlers}>
            <FooterTrigger
              accessibilityLabel={gt("Options") + ", " + optionsLabel}
              label={optionsLabel}
              interactive
            />
          </DropdownMenu>
        ) : null}
      </View>
      {controls.session.runtimeMode === null ? null : runtime.length > 0 ? (
        <DropdownMenu title="Runtime" actions={runtime} handlers={runtimeHandlers}>
          <FooterTrigger
            accessibilityLabel={"Runtime, " + controls.runtimeLabel}
            icon={<SymbolView name="checkmark.shield" size={13} tintColorClassName="accent-icon-muted" type="monochrome" />}
            label={controls.runtimeLabel}
            interactive
          />
        </DropdownMenu>
      ) : (
        <FooterTrigger
          accessibilityLabel={"Runtime, " + controls.runtimeLabel}
          icon={<SymbolView name="checkmark.shield" size={13} tintColorClassName="accent-icon-muted" type="monochrome" />}
          label={controls.runtimeLabel}
          interactive={false}
        />
      )}
    </View>
  );
}
