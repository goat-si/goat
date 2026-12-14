import { useDeferredValue } from "react";
import { terminalsChipCount, type ThreadsTabFilter } from "@goat2/client";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useTerminalSummariesAcross } from "../terminal/useTerminalSummariesAcross";
import { setThreadsTabFilter, useThreadsTabFilter } from "./threadsTabFilter";
import { WORKSPACE_TAB_HEADER } from "./WorkspaceTabHeader";

/** The phone Threads tab's chips (Part 7 MUX-4): All | Priority | >_ Terminals (live count). */
export function ThreadsTabFilterChips() {
  const gt = useSafeGT();
  const filter = useThreadsTabFilter();
  const { themeVariables } = useAppearancePreferences();
  const environments = useWorkspaceEnvironments();
  const connected = environments
    .filter((environment) => environment.isEnabled && environment.connectionState === "connected")
    .map((environment) => environment.environmentId);
  const ready = useDeferredValue(true, false);
  const terminals = useTerminalSummariesAcross(ready ? connected : []);
  const count = terminalsChipCount(terminals.map((entry) => entry.summary));
  const ink = themeVariables["--color-foreground"];
  const surface = themeVariables["--color-card"];
  const border = themeVariables["--color-border"];
  const chip = (value: ThreadsTabFilter, label: string) => {
    const selected = filter === value;
    return (
      <Pressable
        key={value}
        testID={"threads-filter-" + value}
        accessibilityRole="tab"
        accessibilityState={{ selected }}
        accessibilityLabel={value === "terminals" && ready ? gt("Terminals, {count} running", { count }) : label}
        onPress={() => setThreadsTabFilter(value)}
        hitSlop={6}
        style={{
          height: 32,
          paddingHorizontal: 12,
          flexDirection: "row",
          gap: 6,
          alignItems: "center",
          borderRadius: 16,
          borderWidth: 1,
          borderColor: selected ? ink : border,
          backgroundColor: selected ? ink : surface,
        }}
      >
        {value === "terminals" ? (
          <SymbolView name={{ ios: "terminal", android: "terminal" }} size={13} tintColor={selected ? surface : ink} type="monochrome" />
        ) : null}
        <Text style={{ color: selected ? surface : ink, fontSize: 13 }}>{label}</Text>
        {value === "terminals" ? (
          <Text testID="threads-filter-terminals-count" style={{ color: selected ? surface : ink, fontSize: 13, fontVariant: ["tabular-nums"] }}>
            {ready ? String(count) : null}
          </Text>
        ) : null}
      </Pressable>
    );
  };
  return (
    <View
      accessibilityRole="tablist"
      accessibilityLabel={gt("Thread filters")}
      style={{ flexDirection: "row", gap: 8, paddingHorizontal: WORKSPACE_TAB_HEADER.edge, paddingBottom: 8 }}
    >
      {chip("all", gt("All"))}
      {chip("priority", gt("Priority"))}
      {chip("terminals", gt("Terminals"))}
    </View>
  );
}
