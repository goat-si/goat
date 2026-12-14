import { terminalsChipCount } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useDeferredValue, useState } from "react";
import { Platform, Pressable, ScrollView, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { EmptyState } from "../../components/ui/EmptyState";
import { useSafeGT } from "../../i18n/safeGT";
import { machineTransportId } from "../../lib/fleetMachineKey";
import { useThreadShells } from "../../state/entities";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { openTerminalInThread } from "../terminal/openThreadTerminal";
import { basename } from "../terminal/terminalMenu";
import { useTerminalSummariesAcross } from "../terminal/useTerminalSummariesAcross";
import {
  countTerminalsByStatus,
  filterTerminalsByStatus,
  terminalRowStatusBadge,
  type EnrichedTerminalSummary,
  type TerminalStatusFilter,
} from "./threadsTerminalsModel";
import { setThreadsTabFilter, terminalMatchesMachine, useThreadsTabFilter } from "./threadsTabFilter";

const MONO_FONT_FAMILY = Platform.OS === "ios" ? "ui-monospace" : "monospace";

/** The button and list share one live subscription and one machine scope. */
export function useThreadsTabTerminals(selectedMachine: EnvironmentId | null) {
  const selected = useThreadsTabFilter() === "terminals";
  const transport = selectedMachine === null ? null : machineTransportId(selectedMachine);
  const environments = useWorkspaceEnvironments().filter(
    (environment) =>
      environment.isEnabled &&
      environment.connectionState === "connected" &&
      (transport === null || environment.environmentId === transport),
  );
  const ready = useDeferredValue(true, false);
  const summaries = useTerminalSummariesAcross(
    ready ? environments.map((environment) => environment.environmentId) : [],
  );
  const terminals = summaries.filter(({ environmentId, summary }) =>
    terminalMatchesMachine(selectedMachine, environmentId, summary.threadId),
  );
  return {
    environments,
    terminals,
    toggle: {
      selected,
      count: ready ? terminalsChipCount(terminals.map(({ summary }) => summary)) : null,
      onToggle: () => setThreadsTabFilter(selected ? "all" : "terminals"),
    },
  };
}

/**
 * The Threads tab's Terminals view (Part 7 MUX-4): a dedicated native terminal roster clearly
 * separated from Chat threads, with connected machine status, quick "+ New terminal", status
 * filter chips (All / Needs you / Running / Exited), and machine-grouped rows.
 */
export function ThreadsTerminalsView(props: {
  readonly onNewTerminal: () => void;
  readonly scope: ReturnType<typeof useThreadsTabTerminals>;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const { themeVariables } = useAppearancePreferences();
  const { environments, terminals } = props.scope;
  const shells = useThreadShells();
  const [statusFilter, setStatusFilter] = useState<TerminalStatusFilter>("all");

  const titleOf = (environmentId: string, threadId: string) =>
    shells.find((shell) => shell.environmentId === environmentId && shell.id === threadId)?.title ?? gt("Thread");

  const ink = themeVariables["--color-foreground"];
  const muted = themeVariables["--color-foreground-muted"];
  const border = themeVariables["--color-border"];
  const card = themeVariables["--color-card"];
  const groupedCard = themeVariables["--color-grouped-card"];
  const primary = themeVariables["--color-primary"];
  const onPrimary = themeVariables["--color-primary-foreground"];
  const needsSignal = themeVariables["--color-focus"];

  const counts = countTerminalsByStatus(terminals);
  const filteredTerminals = filterTerminalsByStatus(terminals, statusFilter);

  const filterChips: ReadonlyArray<{
    readonly id: TerminalStatusFilter;
    readonly label: string;
    readonly count: number;
    readonly showNeedsDot?: boolean;
  }> = [
    { id: "all", label: gt("All"), count: counts.all },
    {
      id: "needs_you",
      label: gt("Needs you"),
      count: counts.needs_you,
      showNeedsDot: counts.needs_you > 0,
    },
    { id: "running", label: gt("Running"), count: counts.running },
    { id: "exited", label: gt("Exited"), count: counts.exited },
  ];

  const connectedSummary =
    environments.length === 0
      ? gt("No machines connected")
      : environments.length === 1
        ? gt("{machine} connected", { machine: environments[0]!.environmentLabel })
        : gt("{count} machines connected", { count: environments.length });

  return (
    <ScrollView contentContainerStyle={{ paddingHorizontal: 16, paddingTop: 10, paddingBottom: 96, gap: 12 }}>
      <View
        testID="threads-terminals-header"
        style={{
          borderRadius: 14,
          borderWidth: 1,
          borderColor: border,
          backgroundColor: card,
          padding: 12,
          gap: 10,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
          <View
            style={{
              width: 34,
              height: 34,
              borderRadius: 9,
              backgroundColor: groupedCard,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <SymbolView name="terminal" size={16} tintColor={ink} type="monochrome" />
          </View>
          <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
            <Text numberOfLines={1} style={{ color: ink, fontSize: 15, fontWeight: "600" }}>
              {gt("Terminals")}
            </Text>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <View
                className={
                  environments.length > 0
                    ? "size-2 rounded-full bg-status-online"
                    : "size-2 rounded-full bg-icon-muted"
                }
              />
              <Text numberOfLines={1} style={{ color: muted, fontSize: 12, flexShrink: 1 }}>
                {connectedSummary}
              </Text>
            </View>
          </View>
          <Button
            tone="primary"
            compact
            icon="plus"
            label={gt("New terminal")}
            onPress={props.onNewTerminal}
          />
        </View>

        {environments.length > 1 ? (
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={{ flexDirection: "row", gap: 6 }}
          >
            {environments.map((environment) => {
              const machineCount = terminals.filter(
                (entry) => entry.environmentId === environment.environmentId,
              ).length;
              return (
                <View
                  key={environment.environmentId}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 6,
                    paddingHorizontal: 10,
                    paddingVertical: 5,
                    borderRadius: 999,
                    backgroundColor: groupedCard,
                  }}
                >
                  <View className="size-1.5 rounded-full bg-status-online" />
                  <Text numberOfLines={1} style={{ color: ink, fontSize: 12, fontWeight: "500" }}>
                    {environment.environmentLabel}
                  </Text>
                  <Text
                    style={{
                      color: muted,
                      fontSize: 12,
                      fontVariant: ["tabular-nums"],
                    }}
                  >
                    {machineCount}
                  </Text>
                </View>
              );
            })}
          </ScrollView>
        ) : null}
      </View>

      {terminals.length > 0 ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={{ flexDirection: "row", gap: 8, paddingVertical: 2 }}
        >
          {filterChips.map((chip) => {
            const active = statusFilter === chip.id;
            return (
              <Pressable
                key={chip.id}
                testID={"threads-terminals-filter-" + chip.id}
                accessibilityRole="button"
                accessibilityState={{ selected: active }}
                hitSlop={4}
                onPress={() => setStatusFilter(chip.id)}
                style={{
                  minHeight: 44,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingHorizontal: 14,
                  borderRadius: 999,
                  borderWidth: 1,
                  borderColor: active ? primary : border,
                  backgroundColor: active ? primary : card,
                }}
              >
                {chip.showNeedsDot ? (
                  <View
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: 3,
                      backgroundColor: active ? onPrimary : needsSignal,
                    }}
                  />
                ) : null}
                <Text
                  style={{
                    color: active ? onPrimary : ink,
                    fontSize: 13,
                    fontWeight: active ? "600" : "500",
                  }}
                >
                  {chip.label}
                </Text>
                <Text
                  style={{
                    color: active ? onPrimary : muted,
                    fontSize: 12,
                    fontVariant: ["tabular-nums"],
                  }}
                >
                  {chip.count}
                </Text>
              </Pressable>
            );
          })}
        </ScrollView>
      ) : null}

      {terminals.length === 0 ? (
        <EmptyState
          title={gt("No terminals")}
          detail={gt("Terminals run on your machines. Pick a machine and a folder to open one.")}
          action={
            <Button
              tone="primary"
              icon="terminal"
              label={gt("Open new terminal")}
              onPress={props.onNewTerminal}
            />
          }
        />
      ) : filteredTerminals.length === 0 ? (
        <View
          testID="threads-terminals-filter-empty"
          style={{
            borderRadius: 14,
            borderWidth: 1,
            borderColor: border,
            backgroundColor: card,
            padding: 16,
            alignItems: "center",
            gap: 10,
          }}
        >
          <Text style={{ color: muted, fontSize: 13 }}>
            {gt("No terminals match this filter.")}
          </Text>
          <Button
            tone="secondary"
            compact
            label={gt("Show all terminals")}
            onPress={() => setStatusFilter("all")}
          />
        </View>
      ) : (
        environments.map((environment) => {
          const rows = filteredTerminals.filter(
            (entry) => entry.environmentId === environment.environmentId,
          );
          if (rows.length === 0) return null;
          return (
            <View key={environment.environmentId} style={{ gap: 6 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 4 }}>
                <View className="size-1.5 rounded-full bg-status-online" />
                <Text style={{ color: muted, fontSize: 12, fontWeight: "500", flex: 1 }}>
                  {environment.environmentLabel}
                </Text>
                <Text style={{ color: muted, fontSize: 12, fontVariant: ["tabular-nums"] }}>
                  {rows.length}
                </Text>
              </View>
              <View
                style={{
                  borderRadius: 14,
                  borderWidth: 1,
                  borderColor: border,
                  backgroundColor: card,
                  overflow: "hidden",
                }}
              >
                {rows.map(({ environmentId, summary }, index) => {
                  const enriched = summary as EnrichedTerminalSummary;
                  const badge = terminalRowStatusBadge(enriched, gt);
                  const ended = badge.kind === "exited";
                  const folder = basename(summary.cwd) ?? summary.cwd;
                  const headline = enriched.programState?.title || titleOf(environmentId, summary.threadId);
                  const detail = enriched.programState?.message
                    ? `${folder} · ${enriched.programState.message}`
                    : folder;
                  return (
                    <Pressable
                      key={summary.threadId + ":" + summary.terminalId}
                      testID={"threads-terminal-" + summary.terminalId}
                      accessibilityRole="button"
                      accessibilityLabel={gt("{thread}, terminal in {folder}", {
                        thread: headline,
                        folder,
                      })}
                      onPress={() =>
                        openTerminalInThread(navigation as never, {
                          environmentId,
                          threadId: summary.threadId as never,
                          terminalId: summary.terminalId,
                          listedTerminalIds: rows
                            .filter((row) => row.summary.threadId === summary.threadId)
                            .map((row) => row.summary.terminalId),
                        })
                      }
                      style={({ pressed }) => ({
                        minHeight: 60,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 12,
                        paddingHorizontal: 12,
                        paddingVertical: 10,
                        borderTopWidth: index === 0 ? 0 : 1,
                        borderTopColor: border,
                        opacity: pressed ? 0.72 : 1,
                      })}
                    >
                      <View
                        style={{
                          width: 32,
                          height: 32,
                          borderRadius: 8,
                          backgroundColor: groupedCard,
                          alignItems: "center",
                          justifyContent: "center",
                        }}
                      >
                        <SymbolView
                          name={{ ios: "terminal", android: "terminal" }}
                          size={15}
                          tintColor={ended ? muted : ink}
                          type="monochrome"
                        />
                      </View>
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <Text
                          numberOfLines={1}
                          style={{ color: ink, fontSize: 14, fontWeight: "500" }}
                        >
                          {headline}
                        </Text>
                        <Text
                          numberOfLines={1}
                          style={{
                            color: muted,
                            fontSize: 12,
                            fontFamily: MONO_FONT_FAMILY,
                          }}
                        >
                          {detail}
                        </Text>
                      </View>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 5,
                          paddingHorizontal: 8,
                          paddingVertical: 4,
                          borderRadius: 999,
                          backgroundColor: groupedCard,
                        }}
                      >
                        {badge.kind === "needs_you" ? (
                          <View
                            style={{
                              width: 6,
                              height: 6,
                              borderRadius: 3,
                              backgroundColor: needsSignal,
                            }}
                          />
                        ) : null}
                        <Text
                          style={{
                            color: badge.kind === "exited" ? muted : ink,
                            fontSize: 12,
                            fontWeight: "500",
                          }}
                        >
                          {badge.label}
                        </Text>
                      </View>
                    </Pressable>
                  );
                })}
              </View>
            </View>
          );
        })
      )}
    </ScrollView>
  );
}
