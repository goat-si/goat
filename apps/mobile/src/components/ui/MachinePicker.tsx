import {
  defaultExecutionMachineOptions,
  type DefaultExecutionMachineOption,
  type ResolvedExecutionMachine,
} from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { useState } from "react";
import { Pressable, View } from "react-native";
import { parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { AppText as Text } from "./AppText";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import type { mobileExecutionMachines } from "../../state/execution-machine/mobileExecutionMachine";

type Catalog = ReturnType<typeof mobileExecutionMachines>;

function optionTitle(gt: SafeGTFn, option: DefaultExecutionMachineOption) {
  if (option.kind === "last") return gt("Last used");
  if (option.missing) return gt("{id} · Removed", { id: option.value });
  const name = option.name ?? option.nodeId;
  const title =
    option.kind === "hub"
      ? name
        ? gt("Hub · {name}", { name })
        : gt("Hub")
      : option.isLocal
        ? gt("This machine · {name}", { name })
        : (name ?? option.value);
  return option.available ? title : title + " · " + gt("Offline");
}

export function MachineAction(props: { title: string; onPress: () => void; disabled?: boolean }) {
  return (
    <Pressable
      accessibilityRole="button"
      disabled={props.disabled}
      onPress={props.onPress}
      className="min-h-12 justify-center py-2 active:opacity-70"
    >
      <Text className="text-sm font-goat-medium text-foreground">{props.title}</Text>
    </Pressable>
  );
}

export function MachinePicker(props: {
  catalog: Catalog;
  mode: "bot" | "settings";
  value: string | null;
  onChange: (value: string | null) => void;
  disabled?: boolean;
}) {
  const gt = useSafeGT();
  const [expanded, setExpanded] = useState(false);
  const bot = props.mode === "bot";
  const options = defaultExecutionMachineOptions({ ...props.catalog, setting: props.value }).filter(
    (option) => !bot || option.kind === "machine",
  );
  const selected = options.find((o) => o.value === props.value);
  const label = bot ? gt("Default work machine") : gt("Default machine");
  const choose = (value: string | null) => {
    setExpanded(false);
    props.onChange(value);
  };
  const row = (value: string | null, title: string, hint?: string, disabled = false) => (
    <Pressable
      key={value ?? ""}
      accessibilityRole="radio"
      accessibilityState={{ checked: value === props.value }}
      disabled={disabled || props.disabled}
      onPress={() => choose(value)}
      className="min-h-12 justify-center border-t border-border-subtle py-2 active:opacity-70"
    >
      <Text className="text-base text-foreground">{title}</Text>
      {hint ? <Text className="text-sm text-foreground-muted">{hint}</Text> : null}
    </Pressable>
  );
  return (
    <View>
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded }}
        disabled={props.disabled}
        onPress={() => setExpanded(!expanded)}
        className="min-h-12 justify-center gap-1 py-3 active:opacity-70"
      >
        <Text className="text-base font-goat-medium text-foreground">{label}</Text>
        <Text className="text-sm text-foreground-muted">
          {bot
            ? gt("The bot starts its work on this machine unless you name another one.")
            : gt("Where new threads, bots and terminals start.")}
        </Text>
        <Text numberOfLines={2} className="text-sm text-foreground">
          {selected ? optionTitle(gt, selected) : gt("Not set")}
        </Text>
      </Pressable>
      {expanded ? (
        <View accessibilityRole="radiogroup" accessibilityLabel={label}>
          {bot ? row(null, gt("Not set"), gt("Uses the bot's usual behavior")) : null}
          {options.map((o) =>
            row(
              o.value,
              optionTitle(gt, o),
              o.kind === "last"
                ? gt("The machine you last started work on from this device")
                : o.kind === "hub" && o.nodeId === null
                  ? gt("No Hub is set; uses this machine")
                  : undefined,
              o.missing,
            ),
          )}
        </View>
      ) : null}
    </View>
  );
}

export function machineBlockMessage(gt: SafeGTFn, resolution: ResolvedExecutionMachine) {
  if (resolution.kind === "pending") return gt("Finding your default machine…");
  if (resolution.kind !== "unavailable") return null;
  const machine = resolution.name ?? resolution.nodeId;
  return resolution.reason === "offline"
    ? gt("{machine} is offline.", { machine })
    : gt("{machine} is no longer in your fleet.", { machine });
}

export function MachineNotice(props: {
  message: string;
  catalog: Catalog;
  onPick: (id: EnvironmentId) => void;
  pairedOnly?: boolean;
  retry?: () => void;
}) {
  const gt = useSafeGT();
  const [choosing, setChoosing] = useState(false);
  const { primary, machines } = props.catalog;
  return (
    <View className="gap-1 py-2">
      <Text accessibilityRole="alert" className="text-sm text-foreground">
        {props.message}
      </Text>
      <View className="flex-row flex-wrap gap-x-4">
        {primary !== null ? (
          <MachineAction title={gt("Use this machine")} onPress={() => props.onPick(primary)} />
        ) : null}
        <MachineAction title={gt("Choose machine")} onPress={() => setChoosing(!choosing)} />
        {props.retry ? <MachineAction title={gt("Retry")} onPress={props.retry} /> : null}
      </View>
      {choosing
        ? machines
            .filter((m) => !props.pairedOnly || !parseRemoteMachineKey(m.environmentId))
            .map((m) => (
              <MachineAction
                key={m.nodeId}
                title={m.available ? m.name : m.name + " · " + gt("Offline")}
                disabled={!m.available}
                onPress={() => props.onPick(m.environmentId)}
              />
            ))
        : null}
    </View>
  );
}
