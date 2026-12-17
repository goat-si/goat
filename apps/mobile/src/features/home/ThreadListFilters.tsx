import { LegendList } from "@legendapp/list/react-native";
import { useNavigation } from "@react-navigation/native";
import { useState } from "react";
import { KeyboardAvoidingView, Platform, Pressable, ScrollView, View } from "react-native";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { Chip } from "../../components/ui/Chip";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import { useWorkspaceState } from "../../state/workspace";
import { computeFleetCounts, togglePinFleetMachine, useFleetUiState } from "../fleet/fleetModel";
import { FleetSwitcherSheet } from "../fleet/FleetSwitcherSheet";
import { MachinePill } from "../fleet/MachinePill";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { openSettings } from "../settings/settings-navigation";
import { ListFilterMenu } from "../workspace/ListFilterMenu";
import type { HomeHeaderProps } from "./HomeHeader.types";
import type { HomeListFilterMenuProject } from "./home-list-filter-menu";

export const PROJECT_PICKER_SHEET_THRESHOLD = 8;

/** The filter row's content: chips and the clear button share one centre line. */
export const THREAD_FILTER_ROW_STYLE = {
  paddingHorizontal: 20,
  paddingTop: 2,
  paddingBottom: 10,
  gap: 8,
  alignItems: "center",
} as const;

type ProjectPickerRow =
  | { readonly kind: "all"; readonly id: "all" }
  | { readonly kind: "project"; readonly id: string; readonly project: HomeListFilterMenuProject };

function ProjectPickerSheet(props: {
  readonly open: boolean;
  readonly projects: ReadonlyArray<HomeListFilterMenuProject>;
  readonly selectedProjectKey: string | null;
  readonly onClose: () => void;
  readonly onSelectProject: (projectKey: string | null) => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const [query, setQuery] = useState("");

  if (!props.open) return null;

  const normalized = query.trim().toLowerCase();
  const titleOf = (project: HomeListFilterMenuProject) =>
    project.scratch ? gt("No project") : project.label;
  const matchingProjects =
    normalized.length === 0
      ? props.projects
      : props.projects.filter((project) =>
          [titleOf(project), project.machines ?? ""].some((text) =>
            text.toLowerCase().includes(normalized),
          ),
        );

  const rows: ProjectPickerRow[] = [
    ...(normalized.length === 0 ? [{ kind: "all" as const, id: "all" as const }] : []),
    ...matchingProjects.map((project) => ({
      kind: "project" as const,
      id: project.key,
      project,
    })),
  ];

  const handleClose = () => {
    setQuery("");
    props.onClose();
  };

  const handleSelect = (projectKey: string | null) => {
    props.onSelectProject(projectKey);
    handleClose();
  };

  const sheetContent = (
    <View
      testID="project-picker-sheet"
      className={cn(
        "bg-sheet-solid",
        Platform.OS !== "ios"
          ? "h-[85%] max-h-[85%] w-full max-w-[640px] self-center overflow-hidden rounded-t-[28px] border-t border-border"
          : "flex-1",
      )}
      style={{ paddingBottom: Math.max(insets.bottom, 16) }}
    >
          <View className="items-center pt-2.5">
            <View className="h-1 w-9 rounded-full bg-border" />
          </View>

          <View className="flex-row items-center justify-between border-b border-border px-4 pt-3 pb-3">
            <View className="flex-row items-center gap-2">
              <Text className="font-goat-semibold text-lg text-foreground">{gt("Projects")}</Text>
              <Text tabular className="text-xs text-foreground-muted">
                {props.projects.length}
              </Text>
            </View>
            <Pressable
              testID="project-picker-close"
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

          <View className="px-4 pt-3 pb-2">
            <View className="min-h-[44px] flex-row items-center gap-2 rounded-2xl border border-input-border bg-input px-3">
              <SymbolView
                name="magnifyingglass"
                size={15}
                tintColorClassName="accent-icon-muted"
                type="monochrome"
              />
              <TextInput
                testID="project-picker-search-input"
                accessibilityLabel={gt("Search projects")}
                placeholder={gt("Search projects")}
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

          {rows.length > 0 ? (
            <LegendList
              data={rows}
              keyExtractor={(row) => row.id}
              estimatedItemSize={52}
              recycleItems
              keyboardShouldPersistTaps="handled"
              contentContainerStyle={{ paddingBottom: 16 }}
              renderItem={({ item }) => {
                if (item.kind === "all") {
                  const selected = props.selectedProjectKey === null;
                  return (
                    <Pressable
                      testID="project-picker-option-all"
                      accessibilityRole="button"
                      accessibilityState={{ selected }}
                      accessibilityLabel={gt("All projects")}
                      onPress={() => handleSelect(null)}
                      className={cn(
                        "mx-3 my-0.5 min-h-[48px] flex-row items-center justify-between gap-3 rounded-2xl border px-3.5 py-2.5 active:opacity-80",
                        selected
                          ? "border-border bg-grouped-card"
                          : "border-transparent bg-transparent",
                      )}
                    >
                      <Text className="font-goat-medium text-[15px] text-foreground">
                        {gt("All projects")}
                      </Text>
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

                const selected = props.selectedProjectKey === item.project.key;
                return (
                  <Pressable
                    testID={`project-picker-option-${item.project.key}`}
                    accessibilityRole="button"
                    accessibilityState={{ selected }}
                    accessibilityLabel={
                      item.project.machines
                        ? `${titleOf(item.project)}, ${item.project.machines}`
                        : titleOf(item.project)
                    }
                    onPress={() => handleSelect(item.project.key)}
                    className={cn(
                      "mx-3 my-0.5 min-h-[48px] flex-row items-center justify-between gap-3 rounded-2xl border px-3.5 py-2.5 active:opacity-80",
                      selected
                        ? "border-border bg-grouped-card"
                        : "border-transparent bg-transparent",
                    )}
                  >
                    <View className="min-w-0 flex-1">
                      <Text
                        numberOfLines={1}
                        className="font-goat-medium text-[15px] text-foreground"
                      >
                        {titleOf(item.project)}
                      </Text>
                      {item.project.machines ? (
                        <Text numberOfLines={1} className="text-xs text-foreground-muted">
                          {item.project.machines}
                        </Text>
                      ) : null}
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
              }}
            />
          ) : (
            <View className="flex-1 items-center justify-center px-8">
              <Text className="font-goat-semibold text-base text-foreground">
                {gt("No matching projects")}
              </Text>
              <Text className="mt-1 text-center text-sm text-foreground-muted">
                {gt("Try a different search term.")}
              </Text>
            </View>
          )}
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
            testID="project-picker-backdrop"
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
    readonly terminals?: {
      readonly count: number | null;
      readonly selected: boolean;
      readonly onToggle: () => void;
    } | undefined;
  },
) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const fleetUi = useFleetUiState();
  const { themeAppearance } = useAppearancePreferences();
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);
  const [projectSheetOpen, setProjectSheetOpen] = useState(false);

  const selectedProject = props.projects.find(
    (project) => project.key === props.selectedProjectKey,
  );
  const projectTitleOf = (project: HomeListFilterMenuProject) =>
    project.scratch ? gt("No project") : project.label;
  const useSearchableProjectSheet = props.projects.length > PROJECT_PICKER_SHEET_THRESHOLD;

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
  const { terminals } = props;
  const showProjects = !terminals?.selected;

  return (
    <>
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        style={{ marginHorizontal: -props.gutter, flexGrow: 0, flexShrink: 0 }}
        // One centre line for the row: MachinePill and the clear button are 44pt touch targets around
        // a shorter chip, while a ListFilterMenu chip has no wrapper, so top alignment offsets them.
        contentContainerStyle={THREAD_FILTER_ROW_STYLE}
      >
        <MachinePill
          compact
          colorScheme={themeAppearance}
          testID="thread-filters-machine-pill"
          machineName={
            fleetMachines.find((machine) => machine.environmentId === props.selectedEnvironmentId)
              ?.label ?? null
          }
          onlineCount={fleetCounts.online}
          totalCount={fleetCounts.total}
          needsYouCount={fleetCounts.needsYou}
          active={props.selectedEnvironmentId !== null}
          onPress={() => setFleetSheetOpen(true)}
        />
        {terminals ? (
          <Pressable
            testID="threads-filter-terminals"
            accessibilityRole="button"
            accessibilityLabel={
              terminals.count === null
                ? gt("Terminals")
                : gt("Terminals, {count} running", { count: terminals.count })
            }
            accessibilityState={{ selected: terminals.selected }}
            onPress={terminals.onToggle}
            className="min-h-[44px] justify-center active:opacity-70"
            hitSlop={Platform.OS === "android" ? 2 : undefined}
          >
            <Chip
              label={terminals.count === null ? gt("Terminals") : `${gt("Terminals")} ${terminals.count}`}
              icon={{ ios: "terminal", android: "terminal" }}
              selected={terminals.selected}
              glass
              colorScheme={themeAppearance}
              maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
            />
          </Pressable>
        ) : null}
        {!showProjects ? null : useSearchableProjectSheet ? (
          <Pressable
            testID="thread-filters-project-picker-trigger"
            accessibilityRole="button"
            accessibilityLabel={gt("Filter threads by project")}
            accessibilityState={{ selected: selectedProject !== undefined }}
            className="min-h-[44px] justify-center"
            onPress={() => setProjectSheetOpen(true)}
          >
            <Chip
              label={selectedProject ? projectTitleOf(selectedProject) : gt("All projects")}
              selected={selectedProject !== undefined}
              trailingIcon="chevron.down"
              glass
              colorScheme={themeAppearance}
              maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
            />
          </Pressable>
        ) : (
          <ListFilterMenu
            label={selectedProject ? projectTitleOf(selectedProject) : gt("All projects")}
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
                title: project.machines
                  ? `${projectTitleOf(project)} · ${project.machines}`
                  : projectTitleOf(project),
                state:
                  project.key === props.selectedProjectKey ? ("on" as const) : ("off" as const),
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
        )}
        {props.selectedEnvironmentId !== null || (showProjects && props.selectedProjectKey !== null) ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Reset thread filters")}
            className="h-11 w-11 items-center justify-center"
            onPress={() => {
              props.onEnvironmentChange(null);
              if (showProjects) props.onProjectChange(null);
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
          props.onEnvironmentChange(environmentId);
        }}
        onTogglePin={togglePinFleetMachine}
        onPairMachine={() => openSettings(navigation, "SettingsEnvironmentNew")}
      />

      <ProjectPickerSheet
        open={projectSheetOpen}
        projects={props.projects}
        selectedProjectKey={props.selectedProjectKey}
        onClose={() => setProjectSheetOpen(false)}
        onSelectProject={props.onProjectChange}
      />
    </>
  );
}
