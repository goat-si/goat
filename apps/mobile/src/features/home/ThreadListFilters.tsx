import { useNavigation } from "@react-navigation/native";
import { useState } from "react";
import { Pressable, ScrollView } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { useWorkspaceState } from "../../state/workspace";
import {
  computeFleetCounts,
  selectFleetMachine,
  togglePinFleetMachine,
  useFleetUiState,
} from "../fleet/fleetModel";
import { FleetSwitcherSheet } from "../fleet/FleetSwitcherSheet";
import { MachinePill } from "../fleet/MachinePill";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { openSettings } from "../settings/settings-navigation";
import { ListFilterMenu } from "../workspace/ListFilterMenu";
import type { HomeHeaderProps } from "./HomeHeader.types";

export function ThreadListFilters(
  props: Pick<
    HomeHeaderProps,
    | "environments"
    | "projects"
    | "selectedEnvironmentId"
    | "selectedProjectKey"
    | "onEnvironmentChange"
    | "onProjectChange"
  > & {
    /** List padding the scroller bleeds through so pills start where row content does. */
    readonly gutter: number;
  },
) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const fleetUi = useFleetUiState();
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);

  const selectedEnvironment = props.environments.find(
    (environment) => environment.environmentId === props.selectedEnvironmentId,
  );
  const selectedProject = props.projects.find(
    (project) => project.key === props.selectedProjectKey,
  );

  const liveById = new Map(
    workspace.environments.map((env) => [String(env.environmentId), env] as const),
  );
  const fleetMachines = useFleetMachines({
    environments: props.environments.map((environment) => {
      const live = liveById.get(String(environment.environmentId));
      return {
        environmentId: environment.environmentId,
        label: environment.label,
        connectionState: live?.connectionState ?? "connected",
        isEnabled: live?.isEnabled ?? true,
        displayUrl: live?.displayUrl,
      };
    }),
  });
  const fleetCounts = computeFleetCounts(fleetMachines);

  return (
    <>
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        style={{ marginHorizontal: -props.gutter }}
        contentContainerStyle={{ paddingHorizontal: 20, paddingTop: 2, paddingBottom: 10, gap: 8 }}
      >
        <MachinePill
          compact
          testID="thread-filters-machine-pill"
          machineName={selectedEnvironment?.label ?? null}
          onlineCount={fleetCounts.online}
          totalCount={fleetCounts.total}
          needsYouCount={fleetCounts.needsYou}
          active={selectedEnvironment !== undefined}
          onPress={() => setFleetSheetOpen(true)}
        />
        <ListFilterMenu
          label={selectedProject?.label ?? gt("All projects")}
          accessibilityLabel={gt("Filter threads by project")}
          active={selectedProject !== undefined}
          actions={[
            {
              id: "all",
              title: gt("All projects"),
              state: props.selectedProjectKey === null ? "on" : "off",
            },
            ...props.projects.map((project) => ({
              id: JSON.stringify(project.key),
              title: project.label,
              state: project.key === props.selectedProjectKey ? ("on" as const) : ("off" as const),
            })),
          ]}
          onSelect={(id) => {
            if (id === "all") props.onProjectChange(null);
            else {
              const project = props.projects.find(
                (candidate) => JSON.stringify(candidate.key) === id,
              );
              if (project) props.onProjectChange(project.key);
            }
          }}
        />
        {props.selectedEnvironmentId !== null || props.selectedProjectKey !== null ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Reset thread filters")}
            className="h-8 w-8 items-center justify-center"
            onPress={() => {
              props.onEnvironmentChange(null);
              props.onProjectChange(null);
            }}
          >
            <SymbolView name="xmark.circle.fill" size={18} tintColorClassName="accent-icon-muted" />
          </Pressable>
        ) : null}
      </ScrollView>

      <FleetSwitcherSheet
        open={fleetSheetOpen}
        machines={fleetMachines}
        selectedEnvironmentId={props.selectedEnvironmentId}
        pinnedIds={fleetUi.pinnedIds}
        recentIds={fleetUi.recentIds}
        allowAllOption
        onClose={() => setFleetSheetOpen(false)}
        onSelectMachine={(environmentId) => {
          selectFleetMachine(environmentId);
          props.onEnvironmentChange(environmentId);
        }}
        onTogglePin={togglePinFleetMachine}
        onPairMachine={() => openSettings(navigation, "SettingsEnvironmentNew")}
      />
    </>
  );
}
