import { TransitionRows } from "../../components/ui/TransitionRows";
import type { EnvironmentId } from "@goat2/contracts";
import { LegendList } from "@legendapp/list/react-native";
import { useDeferredValue, useState } from "react";
import { KeyboardAvoidingView, Platform, Pressable, ScrollView, View } from "react-native";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { isSleepProneMachine } from "@goat2/client";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import {
  buildFleetSwitcherListItems,
  computeFleetCounts,
  type FleetHealthFilter,
  type FleetMachineStatus,
  type FleetMachineSummary,
  type FleetSwitcherListItem,
  type FleetSwitcherSectionKind,
} from "./fleetModel";

export interface FleetSwitcherSheetProps {
  readonly open: boolean;
  readonly machines: ReadonlyArray<FleetMachineSummary>;
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly hubEnvironmentId?: EnvironmentId | null;
  readonly pinnedIds: ReadonlyArray<EnvironmentId>;
  readonly recentIds: ReadonlyArray<EnvironmentId>;
  readonly allowAllOption?: boolean;
  /** Lists machines in the order given instead of the fleet order (Needs you -> Online -> Offline -> Error). */
  readonly preserveOrder?: boolean;
  readonly onClose: () => void;
  readonly onSelectMachine: (environmentId: EnvironmentId | null) => void;
  readonly onSetHub?: (environmentId: EnvironmentId) => void;
  readonly onTogglePin?: (environmentId: EnvironmentId) => void;
  readonly onPairMachine: () => void;
}

export function statusDotClassName(machine: FleetMachineSummary): string {
  if (machine.waitingCount > 0) return "bg-attention";
  switch (machine.status) {
    case "online":
      return "bg-status-online";
    case "connecting":
      return "bg-attention";
    case "error":
      return "bg-danger-foreground";
    case "sleeping":
    case "offline":
    case "switched_off":
      return "bg-icon-muted";
  }
}

export function statusLabel(status: FleetMachineStatus, gt: ReturnType<typeof useSafeGT>): string {
  switch (status) {
    case "online":
      return gt("Online");
    case "connecting":
      return gt("Connecting");
    case "sleeping":
      return gt("Sleeping");
    case "offline":
      return gt("Offline");
    case "switched_off":
      return gt("Switched off");
    case "error":
      return gt("Error");
  }
}

function sectionTitle(section: FleetSwitcherSectionKind, gt: ReturnType<typeof useSafeGT>): string {
  switch (section) {
    case "pinned":
      return gt("Pinned");
    case "recent":
      return gt("Recent");
    case "all":
      return gt("All machines");
  }
}

/**
 * 30-machine Fleet Switcher Sheet:
 * Search bar, neutral health filter chips (All / Needs you / Online / Offline),
 * Pinned (<=5), Recent (<=5), virtualized LegendList sorted
 * Needs you -> Online -> Sleeping/Offline -> Error, and + Pair machine CTA.
 */
export function FleetSwitcherSheet(props: FleetSwitcherSheetProps) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<FleetHealthFilter>("all");

  const opened = useDeferredValue(props.open, false);
  const deferredFilter = useDeferredValue(filter);
  const deferredQuery = useDeferredValue(query);
  if (!props.open) return null;

  const counts = computeFleetCounts(props.machines);
  const listItems = !opened || deferredQuery !== query || deferredFilter !== filter ? null : buildFleetSwitcherListItems(props.machines, {
    query,
    filter,
    pinnedIds: props.pinnedIds,
    recentIds: props.recentIds,
    includeAllOption: props.allowAllOption,
    preserveOrder: props.preserveOrder,
  });

  const filterChips: ReadonlyArray<{
    readonly id: FleetHealthFilter;
    readonly label: string;
    readonly count: number;
  }> = [
    { id: "all", label: gt("All"), count: counts.total },
    { id: "needs_you", label: gt("Needs you"), count: counts.needsYou },
    { id: "online", label: gt("Online"), count: counts.online },
    { id: "offline", label: gt("Offline"), count: counts.offline },
  ];

  const handleClose = () => {
    setQuery("");
    setFilter("all");
    props.onClose();
  };

  const handleSelect = (environmentId: EnvironmentId | null) => {
    props.onSelectMachine(environmentId);
    handleClose();
  };

  const handlePair = () => {
    handleClose();
    props.onPairMachine();
  };

  const renderItem = ({ item }: { readonly item: FleetSwitcherListItem }) => {
    if (item.kind === "section") {
      return (
        <View
          testID={`fleet-section-${item.section}`}
          className="flex-row items-center justify-between px-4 pt-4 pb-1.5"
        >
          <Text className="font-goat-medium text-xs text-foreground-muted">
            {sectionTitle(item.section, gt)}
          </Text>
          <Text tabular className="text-xs text-foreground-muted">
            {item.count}
          </Text>
        </View>
      );
    }

    if (item.kind === "all_machines") {
      const selected = props.selectedEnvironmentId === null;
      return (
        <Pressable
          testID="fleet-option-all"
          accessibilityRole="button"
          accessibilityState={{ selected }}
          accessibilityLabel={gt("All machines")}
          onPress={() => handleSelect(null)}
          className={cn(
            "mx-3 mt-2 min-h-[52px] flex-row items-center gap-3 rounded-2xl border px-3.5 py-2.5 active:opacity-80",
            selected ? "border-border bg-grouped-card" : "border-transparent bg-transparent",
          )}
        >
          <View className="size-2.5 rounded-full bg-status-online" />
          <View className="min-w-0 flex-1">
            <Text className="font-goat-medium text-[15px] text-foreground">
              {gt("All machines")}
            </Text>
            <Text tabular className="text-xs text-foreground-muted">
              {gt("{online} of {total} online", { online: item.online, total: item.total })}
            </Text>
          </View>
          {selected ? (
            <SymbolView
              name="checkmark"
              size={15}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
          ) : null}
        </Pressable>
      );
    }

    const { machine } = item;
    const selected = props.selectedEnvironmentId === machine.environmentId;
    const isHub =
      props.machines.length >= 2 &&
      props.hubEnvironmentId != null &&
      props.hubEnvironmentId === machine.environmentId;
    const dotClass = statusDotClassName(machine);
    const metaLabel =
      machine.waitingCount > 0
        ? gt("Needs you · {count}", { count: machine.waitingCount })
        : machine.runningCount > 0
          ? gt("{status} · {count} working", {
              status: statusLabel(machine.status, gt),
              count: machine.runningCount,
            })
          : statusLabel(machine.status, gt);

    return (
      <View className="mx-3 my-0.5 flex-row items-center gap-1">
        <Pressable
          testID={`fleet-machine-${String(machine.environmentId)}`}
          accessibilityRole="button"
          accessibilityState={{ selected }}
          accessibilityLabel={`${machine.label}, ${metaLabel}`}
          onPress={() => handleSelect(machine.environmentId)}
          className={cn(
            "min-h-[54px] flex-1 flex-row items-center gap-3 rounded-2xl border px-3.5 py-2.5 active:opacity-80",
            selected ? "border-border bg-grouped-card" : "border-transparent bg-transparent",
          )}
        >
          <View className={cn("size-2.5 rounded-full", dotClass)} />
          <View className="min-w-0 flex-1">
            <View className="flex-row items-center gap-1.5">
              <Text numberOfLines={1} className="min-w-0 flex-shrink font-goat-medium text-[15px] text-foreground">
                {machine.label}
              </Text>
              {isHub ? (
                <View
                  testID={`fleet-hub-badge-${String(machine.environmentId)}`}
                  className="rounded-full bg-foreground px-1.5 py-0.5"
                >
                  <Text className="font-goat-semibold text-2xs leading-tight text-screen">
                    {gt("Hub")}
                  </Text>
                </View>
              ) : null}
            </View>
            <Text
              tabular
              numberOfLines={1}
              className={cn(
                "text-xs",
                machine.waitingCount > 0
                  ? "text-attention"
                  : machine.status === "error"
                    ? "text-danger-foreground"
                    : "text-foreground-muted",
              )}
            >
              {metaLabel}
            </Text>
          </View>
          {selected ? (
            <SymbolView
              name="checkmark"
              size={15}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
          ) : null}
        </Pressable>
        {props.onTogglePin ? (
          <Pressable
            testID={`fleet-pin-${String(machine.environmentId)}`}
            accessibilityRole="button"
            accessibilityLabel={
              item.pinned
                ? gt("Unpin {name}", { name: machine.label })
                : gt("Pin {name}", { name: machine.label })
            }
            accessibilityState={{ selected: item.pinned }}
            onPress={() => props.onTogglePin?.(machine.environmentId)}
            hitSlop={Platform.OS === "android" ? 5 : undefined}
            className="size-11 items-center justify-center rounded-full active:bg-row-hover"
          >
            <SymbolView
              name={item.pinned ? "pin.slash" : "pin"}
              size={14}
              tintColorClassName={item.pinned ? "accent-foreground" : "accent-icon-muted"}
              type="monochrome"
            />
          </Pressable>
        ) : null}
      </View>
    );
  };

  const currentHubMachine =
    props.hubEnvironmentId != null
      ? props.machines.find((m) => m.environmentId === props.hubEnvironmentId) ?? null
      : null;
  const hubOfflineStandby =
    currentHubMachine !== null &&
    currentHubMachine.status !== "online" &&
    props.onSetHub !== undefined
      ? [...props.machines]
          .filter((m) => m.environmentId !== currentHubMachine.environmentId && m.status === "online")
          .sort((a, b) => Number(isSleepProneMachine(a.label)) - Number(isSleepProneMachine(b.label)))[0] ?? null
      : null;

  const confirmPromoteStandby = () => {
    if (!hubOfflineStandby || !currentHubMachine || !props.onSetHub) return;
    const sleepNote = isSleepProneMachine(hubOfflineStandby.label)
      ? `\n\n${gt("Laptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server.")}`
      : "";
    Dialog.alert(
      gt("Set {name} as Hub?", { name: hubOfflineStandby.label }),
      `${gt("Make {target} your primary Hub? {current} stays saved on this phone and will reconnect automatically when it returns.", { target: hubOfflineStandby.label, current: currentHubMachine.label })}${sleepNote}`,
      [
        { text: gt("Cancel"), style: "cancel" },
        {
          text: gt("Set as Hub"),
          onPress: () => props.onSetHub?.(hubOfflineStandby.environmentId),
        },
      ],
    );
  };

  const sheetContent = (
    <View
      testID="fleet-switcher-sheet"
      className={cn(
        "bg-sheet-solid",
        Platform.OS !== "ios"
          ? "h-[88%] max-h-[88%] w-full max-w-[640px] self-center overflow-hidden rounded-t-[28px] border-t border-border"
          : "flex-1",
      )}
      style={{ paddingBottom: Math.max(insets.bottom, 16) }}
    >
          {/* Sheet grabber */}
          <View className="items-center pt-2.5">
            <View className="h-1 w-9 rounded-full bg-border" />
          </View>

          {/* Sheet header */}
          <View className="flex-row items-center justify-between border-b border-border px-4 pt-3 pb-3">
            <View className="flex-row items-center gap-2">
              <Text className="font-goat-semibold text-lg text-foreground">{gt("Machines")}</Text>
              <Text tabular className="text-xs text-foreground-muted">
                {`${counts.online}/${counts.total}`}
              </Text>
            </View>
            <Pressable
              testID="fleet-switcher-close"
              accessibilityRole="button"
              accessibilityLabel={gt("Close")}
              onPress={handleClose}
              hitSlop={Platform.OS === "android" ? 5 : undefined}
              className="size-11 items-center justify-center rounded-full bg-grouped-card active:opacity-80"
            >
              <SymbolView
                name="xmark"
                size={14}
                tintColorClassName="accent-icon"
                type="monochrome"
              />
            </Pressable>
          </View>

          {hubOfflineStandby && currentHubMachine ? (
            <View
              testID="fleet-switcher-offline-hub-banner"
              className="mx-4 mt-3 gap-2 rounded-2xl border border-border bg-grouped-card p-3"
            >
              <Text className="font-goat-semibold text-xs text-foreground">
                {gt("Hub ({offline}) is offline", { offline: currentHubMachine.label })}
              </Text>
              <Text className="text-xs text-foreground-muted">
                {gt("Switch to {standby} now or promote it as your primary Hub.", {
                  standby: hubOfflineStandby.label,
                })}
              </Text>
              <View className="flex-row items-center gap-2">
                <Pressable
                  testID="fleet-switcher-promote-hub"
                  accessibilityRole="button"
                  accessibilityLabel={gt("Set {name} as Hub", { name: hubOfflineStandby.label })}
                  onPress={confirmPromoteStandby}
                  className="min-h-11 items-center justify-center rounded-full bg-foreground px-4 active:opacity-70"
                >
                  <Text className="font-goat-semibold text-xs text-screen">
                    {gt("Set {name} as Hub", { name: hubOfflineStandby.label })}
                  </Text>
                </Pressable>
              </View>
            </View>
          ) : null}

          {/* Search bar */}
          <View className="px-4 pt-3 pb-2">
            <View className="min-h-[44px] flex-row items-center gap-2 rounded-2xl border border-input-border bg-input px-3">
              <SymbolView
                name="magnifyingglass"
                size={15}
                tintColorClassName="accent-icon-muted"
                type="monochrome"
              />
              <TextInput
                testID="fleet-search-input"
                accessibilityLabel={gt("Search machines")}
                placeholder={gt("Search machines")}
                value={query}
                onChangeText={setQuery}
                autoCapitalize="none"
                autoCorrect={false}
                className="min-h-[44px] flex-1 border-0 bg-transparent p-0 text-sm text-foreground"
              />
              {query.length > 0 ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={gt("Clear search")}
                  onPress={() => setQuery("")}
                  hitSlop={Platform.OS === "android" ? 5 : undefined}
                  className="size-11 items-center justify-center"
                >
                  <SymbolView
                    name="xmark.circle.fill"
                    size={16}
                    tintColorClassName="accent-icon-muted"
                    type="monochrome"
                  />
                </Pressable>
              ) : null}
            </View>
          </View>

          {/* Neutral health filter chips */}
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={{ paddingHorizontal: 16, paddingBottom: 10, gap: 8 }}
            style={{ flexGrow: 0 }}
          >
            {filterChips.map((chip) => {
              const active = filter === chip.id;
              return (
                <Pressable
                  key={chip.id}
                  testID={`fleet-filter-${chip.id}`}
                  accessibilityRole="button"
                  accessibilityState={{ selected: active }}
                  accessibilityLabel={`${chip.label} ${chip.count}`}
                  onPress={() => setFilter(chip.id)}
                  className={cn(
                    "min-h-[44px] flex-row items-center gap-1.5 rounded-full border px-3 py-1.5 active:opacity-80",
                    active ? "border-primary bg-primary" : "border-border bg-grouped-card",
                  )}
                >
                  <Text
                    className={cn(
                      "font-goat-medium text-xs",
                      active ? "text-primary-foreground" : "text-foreground",
                    )}
                  >
                    {chip.label}
                  </Text>
                  <Text
                    tabular
                    className={cn(
                      "text-xs",
                      active ? "text-primary-foreground" : "text-foreground-muted",
                    )}
                  >
                    {chip.count}
                  </Text>
                </Pressable>
              );
            })}
          </ScrollView>

          {/* Virtualized 30-machine list */}
          {listItems === null ? <TransitionRows /> : listItems.length > 0 ? (
            <LegendList
              data={listItems}
              keyExtractor={(item) => item.id}
              renderItem={renderItem}
              estimatedItemSize={56}
              recycleItems
              keyboardShouldPersistTaps="handled"
              contentContainerStyle={{ paddingBottom: 16 }}
            />
          ) : (
            <View className="flex-1 items-center justify-center px-8">
              <Text className="font-goat-semibold text-base text-foreground">
                {props.machines.length === 0
                  ? gt("No machines paired yet")
                  : gt("No matching machines")}
              </Text>
              <Text className="mt-1 text-center text-sm text-foreground-muted">
                {props.machines.length === 0
                  ? gt("Pair your desktop with a QR code to control bots and threads from here.")
                  : gt("Try a different search term or health filter.")}
              </Text>
            </View>
          )}

          {/* Footer + Pair machine CTA */}
          <View className="border-t border-border px-4 pt-3">
            <Pressable
              testID="fleet-pair-machine-cta"
              accessibilityRole="button"
              accessibilityLabel={gt("Pair machine")}
              onPress={handlePair}
              className={cn(
                "flex-row items-center justify-center gap-2 rounded-full bg-primary px-4 py-2.5 active:opacity-80",
                Platform.OS === "android" ? "min-h-[48px]" : "min-h-[46px]",
              )}
            >
              <SymbolView
                name="plus"
                size={15}
                tintColorClassName="accent-primary-foreground"
                type="monochrome"
              />
              <Text className="font-goat-semibold text-sm text-primary-foreground">
                {gt("Pair machine")}
              </Text>
            </Pressable>
          </View>
    </View>
  );

  return (
    <AdaptiveSheetContainer
      layout={Platform.OS === "ios" ? "column" : "window"}
      className="flex-1 bg-sheet-solid"
      visible={props.open}
      transparent={Platform.OS !== "ios"}
      statusBarTranslucent={Platform.OS !== "ios"}
      navigationBarTranslucent={Platform.OS !== "ios"}
      presentationStyle={Platform.OS === "ios" ? "formSheet" : "overFullScreen"}
      allowSwipeDismissal={Platform.OS === "ios"}
      animationType="slide"
      onRequestClose={handleClose}
    >
      {Platform.OS === "ios" ? (
        <View className="flex-1 bg-sheet-solid">{sheetContent}</View>
      ) : (
        <View className="flex-1 bg-backdrop">
          <Pressable
            testID="fleet-switcher-backdrop"
            accessibilityRole="button"
            accessibilityLabel={gt("Close")}
            onPress={handleClose}
            className="absolute inset-0"
          />
          {/* On a tablet the card stays a centered bottom sheet; on a spanned fold, on one side of it. */}
          <AdaptiveOverlayFrame>
            <KeyboardAvoidingView behavior="padding" pointerEvents="box-none" className="flex-1 justify-end">
              {sheetContent}
            </KeyboardAvoidingView>
          </AdaptiveOverlayFrame>
        </View>
      )}
    </AdaptiveSheetContainer>
  );
}
