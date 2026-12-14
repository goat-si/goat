import { terminalsChipCount } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useDeferredValue } from "react";
import { ScrollView, Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { EmptyState } from "../../components/ui/EmptyState";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { machineTransportId } from "../../lib/fleetMachineKey";
import { useThreadShells } from "../../state/entities";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { basename } from "../terminal/terminalMenu";
import { openTerminalInThread } from "../terminal/openThreadTerminal";
import { useTerminalSummariesAcross } from "../terminal/useTerminalSummariesAcross";
import { setThreadsTabFilter, terminalMatchesMachine, useThreadsTabFilter } from "./threadsTabFilter";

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
 * The Threads tab's Terminals view (Part 7 MUX-4): every terminal on the connected machines, grouped by machine. A row
 * opens that terminal on its own screen. With none running, the empty card opens the terminal launcher.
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
  const titleOf = (environmentId: string, threadId: string) =>
    shells.find((shell) => shell.environmentId === environmentId && shell.id === threadId)?.title ?? gt("Thread");
  if (terminals.length === 0) {
    return (
      <View style={{ paddingHorizontal: 16, paddingTop: 8 }}>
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
      </View>
    );
  }
  const muted = themeVariables["--color-foreground-muted"];
  const ink = themeVariables["--color-foreground"];
  return (
    <ScrollView contentContainerStyle={{ paddingBottom: 96 }}>
      {environments.map((environment) => {
        const rows = terminals.filter((entry) => entry.environmentId === environment.environmentId);
        if (rows.length === 0) return null;
        return (
          <View key={environment.environmentId} style={{ paddingTop: 12 }}>
            <Text style={{ color: muted, fontSize: 12, paddingHorizontal: 16, paddingBottom: 4 }}>
              {environment.environmentLabel}
            </Text>
            {rows.map(({ environmentId, summary }) => {
              const ended = summary.status === "exited" || summary.status === "error";
              return (
                <Pressable
                  key={summary.threadId + ":" + summary.terminalId}
                  testID={"threads-terminal-" + summary.terminalId}
                  accessibilityRole="button"
                  accessibilityLabel={gt("{thread}, terminal in {folder}", {
                    thread: titleOf(environmentId, summary.threadId),
                    folder: basename(summary.cwd) ?? summary.cwd,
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
                  style={{ minHeight: 56, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 16 }}
                >
                  <SymbolView name={{ ios: "terminal", android: "terminal" }} size={16} tintColor={ended ? muted : ink} type="monochrome" />
                  <View style={{ flex: 1, minWidth: 0 }}>
                    <Text numberOfLines={1} style={{ color: ink, fontSize: 15 }}>
                      {titleOf(environmentId, summary.threadId)}
                    </Text>
                    <Text numberOfLines={1} style={{ color: muted, fontSize: 13 }}>
                      {ended ? gt("{folder} · exited", { folder: basename(summary.cwd) ?? summary.cwd }) : (basename(summary.cwd) ?? summary.cwd)}
                    </Text>
                  </View>
                </Pressable>
              );
            })}
          </View>
        );
      })}
    </ScrollView>
  );
}
