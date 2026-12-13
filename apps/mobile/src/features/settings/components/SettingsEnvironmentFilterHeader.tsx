import type { NativeStackHeaderItem } from "@react-navigation/native-stack";
import type { MenuAction } from "@react-native-menu/menu";
import { resolveEnvironmentMachineKind } from "@goat2/contracts";
import { Platform } from "react-native";

import { AndroidAnchoredMenu } from "../../../components/ui/AndroidAnchoredMenu";
import { AndroidHeaderIconButton } from "../../../components/ui/AndroidScreenHeader";
import { ENVIRONMENT_MACHINE_SYMBOLS } from "../../../components/EnvironmentMachineSymbol";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import { NativeStackScreenOptions } from "../../../native/StackHeader";
import { withNativeGlassHeaderItem } from "../../layout/native-glass-header-items";
import { useSettingsEnvironmentFilter } from "../settings-environment-filter";

export function SettingsEnvironmentFilterHeader(props: {
  readonly trailingItems?: readonly NativeStackHeaderItem[];
}) {
  const gt = useSafeGT();
  const {
    availableTargets,
    selectedTargets,
    selectedIds,
    selectAll,
    toggleEnvironment,
    selectableProjectGroups,
    selectedProjectKey,
    selectProject,
  } = useSettingsEnvironmentFilter();
  if (Platform.OS !== "ios") return null;

  const filterIcon =
    selectedIds === null && selectedProjectKey === null
      ? "line.3.horizontal.decrease"
      : "line.3.horizontal.decrease.circle.fill";
  const environmentSummary =
    selectedIds === null
      ? gt("All environments")
      : selectedTargets.length === 1
        ? gt("1 environment")
        : gt("{count} environments", { count: selectedTargets.length });
  const selectedProjectLabel =
    selectableProjectGroups.find((group) => group.key === selectedProjectKey)?.label ??
    (selectedProjectKey === null ? gt("All projects") : gt("Unavailable project"));
  const filterVersion = JSON.stringify({
    selection: selectedIds === null ? null : [...selectedIds].sort(),
    targets: availableTargets.map((entry) => [
      entry.environmentId,
      entry.label,
      entry.displayUrl,
      resolveEnvironmentMachineKind(entry.serverConfig),
    ]),
    project: selectedProjectKey,
    projects: selectableProjectGroups.map((group) => [group.key, group.label, group.archived]),
    scopeTitle: gt("Settings scope"),
    environmentSummary,
    selectedProjectLabel,
    trailingItems: props.trailingItems,
  });

  return (
    <NativeStackScreenOptions
      optionsVersion={filterVersion}
      options={{
        unstable_headerRightItems: () => [
          withNativeGlassHeaderItem({
            accessibilityLabel: gt("Filter settings environments and projects"),
            icon: { name: filterIcon, type: "sfSymbol" },
            label: "",
            type: "menu",
            menu: {
              title: gt("Settings scope"),
              items: [
                {
                  type: "submenu",
                  label: environmentSummary,
                  items: [
                    {
                      type: "action",
                      label: gt("All connected environments"),
                      state: selectedIds === null ? "on" : undefined,
                      onPress: selectAll,
                    },
                    ...availableTargets.map((entry) => ({
                      type: "action" as const,
                      label: entry.label,
                      icon: {
                        type: "sfSymbol" as const,
                        name: ENVIRONMENT_MACHINE_SYMBOLS[
                          resolveEnvironmentMachineKind(entry.serverConfig)
                        ],
                      },
                      description: entry.displayUrl ?? undefined,
                      state:
                        selectedIds === null || selectedIds.has(entry.environmentId)
                          ? ("on" as const)
                          : undefined,
                      onPress: () => toggleEnvironment(entry.environmentId),
                    })),
                  ],
                },
                {
                  type: "submenu",
                  label: selectedProjectLabel,
                  items: [
                    {
                      type: "action",
                      label: gt("All projects"),
                      state: selectedProjectKey === null ? "on" : undefined,
                      onPress: () => selectProject(null),
                    },
                    ...selectableProjectGroups.map((group) => ({
                      type: "action" as const,
                      label: projectMenuLabel(group, gt),
                      state: selectedProjectKey === group.key ? ("on" as const) : undefined,
                      onPress: () => selectProject(group.key),
                    })),
                  ],
                },
              ],
            },
          }),
          ...(props.trailingItems ?? []),
        ],
      }}
    />
  );
}

export function AndroidSettingsEnvironmentFilter() {
  const gt = useSafeGT();
  const {
    availableTargets,
    selectedTargets,
    selectedIds,
    selectAll,
    toggleEnvironment,
    selectableProjectGroups,
    selectedProjectKey,
    selectProject,
  } = useSettingsEnvironmentFilter();
  const filterIcon =
    selectedIds === null && selectedProjectKey === null
      ? "line.3.horizontal.decrease"
      : "line.3.horizontal.decrease.circle.fill";
  const selectedProjectLabel =
    selectableProjectGroups.find((group) => group.key === selectedProjectKey)?.label ??
    (selectedProjectKey === null ? gt("All projects") : gt("Unavailable project"));
  const environmentSummary =
    selectedIds === null
      ? gt("All environments")
      : selectedTargets.length === 1
        ? gt("1 environment")
        : gt("{count} environments", { count: selectedTargets.length });
  const actions: MenuAction[] = [
    {
      id: "environments",
      title: environmentSummary,
      subactions: [
        {
          id: "all",
          title: gt("All connected environments"),
          state: selectedIds === null ? ("on" as const) : ("off" as const),
        },
        ...availableTargets.map((entry) => ({
          id: `environment:${entry.environmentId}`,
          title: entry.label,
          image: ENVIRONMENT_MACHINE_SYMBOLS[resolveEnvironmentMachineKind(entry.serverConfig)],
          subtitle: entry.displayUrl ?? undefined,
          state:
            selectedIds === null || selectedIds.has(entry.environmentId)
              ? ("on" as const)
              : ("off" as const),
        })),
      ],
    },
    {
      id: "projects",
      title: selectedProjectLabel,
      subactions: [
        {
          id: "project:all",
          title: gt("All projects"),
          state: selectedProjectKey === null ? ("on" as const) : ("off" as const),
        },
        ...selectableProjectGroups.map((group) => ({
          id: `project:${group.key}`,
          title: projectMenuLabel(group, gt),
          state: selectedProjectKey === group.key ? ("on" as const) : ("off" as const),
        })),
      ],
    },
  ];

  return (
    <AndroidAnchoredMenu
      title={gt("Settings scope")}
      actions={actions}
      onPressAction={({ nativeEvent }) => {
        if (nativeEvent.event === "all") selectAll();
        else if (nativeEvent.event === "project:all") selectProject(null);
        else if (nativeEvent.event.startsWith("project:")) {
          const group = selectableProjectGroups.find(
            (entry) => `project:${entry.key}` === nativeEvent.event,
          );
          if (group) selectProject(group.key);
        } else {
          const target = availableTargets.find(
            (entry) => `environment:${entry.environmentId}` === nativeEvent.event,
          );
          if (target) toggleEnvironment(target.environmentId);
        }
      }}
    >
      {/* The header icon button is a Compose button whose node a menu anchor cannot hide, so it
          is the one accessible control and opens the menu itself. */}
      {(open) => (
        <AndroidHeaderIconButton
          accessibilityLabel={gt("Filter settings environments and projects")}
          icon={filterIcon}
          onPress={open}
        />
      )}
    </AndroidAnchoredMenu>
  );
}

const projectMenuLabel = (
  group: { readonly label: string; readonly archived: boolean },
  gt: SafeGTFn,
) => (group.archived ? gt("{label} · Archived", { label: group.label }) : group.label);
