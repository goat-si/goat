import { formatTokens, formatUsd } from "@goat2/shared/usageFormat";
import { Platform, Pressable, View } from "react-native";

import { SymbolView } from "../../../components/ui/AppSymbol";
import { AppText as Text } from "../../../components/ui/AppText";
import { Button } from "../../../components/ui/Button";
import { Menu } from "../../../components/ui/Menu";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import { cn } from "../../../lib/cn";
import { SettingsSection } from "../../settings/components/SettingsSection";
import type { UsageChartMetric } from "../usageChartData";
import {
  machineRangeTotals,
  type MachineRef,
  type UsageLedgerMachineReport,
  type UsageLedgerScopeReport,
  type UsageScope,
} from "./scopedLedgerView";
import type { ScopedUsageLedgerStatus } from "./useScopedUsageLedger";
import type { UsageRange } from "./usageRange";

const CONNECTED_ACTION = "connected";
const FLEET_ACTION = "fleet";
const MACHINE_ACTION_PREFIX = "machine:";

export function usageScopeLabel(scope: UsageScope, gt: SafeGTFn): string {
  if (scope.kind === "connected") return gt("Connected machines");
  return scope.kind === "fleet" ? gt("All machines") : scope.machine.name || scope.machine.nodeId;
}

/** Why a machine of a scoped answer has no numbers, in the person's language. */
export function machineStatusText(entry: UsageLedgerMachineReport, gt: SafeGTFn): string {
  return entry.status === "unsupported"
    ? gt("Runs an older build that doesn't share its usage")
    : gt("Didn't answer: it may be offline or asleep");
}

/**
 * Picks whose usage Tokens & cost shows. All machines and single machines are read through a connected host that
 * reaches them over Pen; the machine list comes from that host's latest All machines answer.
 */
export function UsageScopePicker(props: {
  readonly scope: UsageScope;
  readonly machines: readonly UsageLedgerMachineReport[];
  readonly viaLabel: string | null;
  readonly onSelect: (scope: UsageScope) => void;
}) {
  const gt = useSafeGT();
  const { scope } = props;
  const machineIsListed = (nodeId: string) =>
    props.machines.some((entry) => entry.machine.nodeId === nodeId);
  const machines: readonly MachineRef[] = [
    ...props.machines.map((entry) => entry.machine),
    ...(scope.kind === "machine" && !machineIsListed(scope.machine.nodeId) ? [scope.machine] : []),
  ];
  const actions = [
    {
      id: CONNECTED_ACTION,
      title: gt("Connected machines"),
      subtitle: gt("Each machine this phone connects to"),
      state: scope.kind === "connected" ? ("on" as const) : ("off" as const),
    },
    {
      id: FLEET_ACTION,
      title: gt("All machines"),
      subtitle: gt("Every machine a connected host reaches"),
      state: scope.kind === "fleet" ? ("on" as const) : ("off" as const),
    },
    ...machines.map((machine) => ({
      id: `${MACHINE_ACTION_PREFIX}${machine.nodeId}`,
      title: machine.name || machine.nodeId,
      subtitle: undefined,
      state:
        scope.kind === "machine" && scope.machine.nodeId === machine.nodeId
          ? ("on" as const)
          : ("off" as const),
    })),
  ];
  const select = (id: string) => {
    if (id === CONNECTED_ACTION) props.onSelect({ kind: "connected" });
    else if (id === FLEET_ACTION) props.onSelect({ kind: "fleet" });
    else if (id.startsWith(MACHINE_ACTION_PREFIX)) {
      const nodeId = id.slice(MACHINE_ACTION_PREFIX.length);
      const machine = machines.find((entry) => entry.nodeId === nodeId);
      if (machine) props.onSelect({ kind: "machine", machine });
    }
  };
  const label = usageScopeLabel(scope, gt);
  return (
    <View className="gap-1">
      <View className="flex-row items-center justify-between gap-3">
        <Text className="text-sm text-foreground-muted">{gt("Machines")}</Text>
        <Menu
          accessible
          accessibilityRole="button"
          accessibilityLabel={gt("Show usage of: {scope}", { scope: label })}
          title={gt("Machines")}
          actions={actions}
          onPressAction={({ nativeEvent }) => select(nativeEvent.event)}
        >
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Show usage of: {scope}", { scope: label })}
            className={cn(
              "min-w-0 shrink flex-row items-center gap-1 rounded-full border border-border-subtle px-3",
              Platform.OS === "ios" ? "h-8" : "h-11",
            )}
          >
            <Text className="shrink text-sm font-goat-medium text-foreground" numberOfLines={1}>
              {label}
            </Text>
            <SymbolView name="chevron.down" size={12} tintColorClassName="accent-icon-muted" />
          </Pressable>
        </Menu>
      </View>
      {scope.kind !== "connected" && props.viaLabel !== null ? (
        <Text textRole="footnote" className="text-foreground-tertiary" numberOfLines={1}>
          {gt("Read through {host}", { host: props.viaLabel })}
        </Text>
      ) : null}
    </View>
  );
}

/** The machines an All machines ledger covers: each one's tokens or cost for the range, or why it has none. */
export function UsageMachinesBreakdown(props: {
  readonly report: UsageLedgerScopeReport;
  readonly range: UsageRange;
  readonly metric: UsageChartMetric;
  readonly onSelectMachine: (machine: MachineRef) => void;
}) {
  const gt = useSafeGT();
  const { report } = props;
  if (report.machines.length === 0) return null;
  return (
    <View className="gap-2">
    <SettingsSection title={gt("By machine")}>
      {report.machines.map((entry, index) => {
        const totals = machineRangeTotals(entry, props.range);
        const name = entry.machine.name || entry.machine.nodeId;
        return (
          <Pressable
            key={entry.machine.nodeId}
            accessibilityRole="button"
            accessibilityLabel={gt("Show usage of: {scope}", { scope: name })}
            onPress={() => props.onSelectMachine(entry.machine)}
            className={cn(
              "flex-row items-center gap-3 p-4 active:bg-row-hover",
              index > 0 && "border-t border-border-subtle",
            )}
          >
            <View className="min-w-0 flex-1 gap-0.5">
              <Text className="text-base text-foreground" numberOfLines={1}>
                {name}
              </Text>
              {totals === null ? (
                <Text className="text-sm text-foreground-muted">{machineStatusText(entry, gt)}</Text>
              ) : (
                <Text className="text-sm tabular-nums text-foreground-muted">
                  {props.metric === "tokens"
                    ? formatUsd(totals.effectiveCostUsd)
                    : gt("{tokens} tokens", { tokens: formatTokens(totals.totalTokens) })}
                </Text>
              )}
            </View>
            {totals !== null ? (
              <Text className="text-base tabular-nums text-foreground">
                {props.metric === "tokens" ? formatTokens(totals.totalTokens) : formatUsd(totals.effectiveCostUsd)}
              </Text>
            ) : null}
            <SymbolView name="chevron.right" size={12} tintColorClassName="accent-icon-muted" />
          </Pressable>
        );
      })}
    </SettingsSection>
      {report.omittedMachines > 0 ? (
        <Text textRole="footnote" className="px-2 text-foreground-muted">
          {gt("Machines not asked: {count}", { count: report.omittedMachines })}
        </Text>
      ) : null}
    </View>
  );
}

/**
 * What the screen says instead of numbers while a scoped read waits or when it has none: the host cannot read other
 * machines (older build), the read failed, or the selected machine did not answer or runs an older build.
 */
export function scopedNoticeText(input: {
  readonly scope: Exclude<UsageScope, { readonly kind: "connected" }>;
  readonly status: Exclude<ScopedUsageLedgerStatus, "local">;
  readonly viaLabel: string | null;
  readonly entry: UsageLedgerMachineReport | null;
  readonly gt: SafeGTFn;
}): string | null {
  const { scope, status, gt } = input;
  const host = input.viaLabel ?? gt("The connected host");
  if (status === "unsupported") {
    return gt("{host} runs an older build that can't read other machines' usage. Update GOAT there to see it.", {
      host,
    });
  }
  if (scope.kind === "fleet") {
    if (status === "loading") return gt("Reading every machine…");
    if (status === "failed") return gt("Couldn't read the other machines' usage. Try again.");
    return null;
  }
  const machine = scope.machine.name || scope.machine.nodeId;
  if (status === "loading") return gt("Reading {machine}…", { machine });
  if (status === "failed") return gt("Couldn't read {machine}'s usage. Try again.", { machine });
  if (input.entry?.status === "reporting") return null;
  return input.entry?.status === "unsupported"
    ? gt("{machine} runs an older build that doesn't share its usage. Update GOAT there to see it.", { machine })
    : gt("{machine} didn't answer. It may be offline or asleep.", { machine });
}

export function UsageScopeNotice(props: {
  readonly message: string;
  readonly status: string;
  readonly onRetry: (() => void) | null;
  readonly onShowAllMachines: (() => void) | null;
}) {
  const gt = useSafeGT();
  return (
    <View
      accessibilityRole="summary"
      accessibilityLiveRegion="polite"
      testID={`usage-scope-notice-${props.status}`}
      className="gap-3 rounded-[24px] border-continuous bg-grouped-card p-4"
    >
      <Text className="text-base text-foreground-muted">{props.message}</Text>
      {props.onRetry !== null || props.onShowAllMachines !== null ? (
        <View className="flex-row flex-wrap gap-2">
          {props.onRetry !== null ? (
            <Button label={gt("Try again")} tone="secondary" onPress={props.onRetry} />
          ) : null}
          {props.onShowAllMachines !== null ? (
            <Button label={gt("All machines")} tone="secondary" onPress={props.onShowAllMachines} />
          ) : null}
        </View>
      ) : null}
    </View>
  );
}
