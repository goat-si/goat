import { folderStartLocation, noProjectStartLocation, normalizeStartFolderPath, rememberNewTaskStartLocation } from "./new-task-start-locations";
import { isDraftThreadRoute } from "./thread-route-state";
import * as Dialog from "../../components/ui/Dialog";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { NavigationRow } from "../../components/ui/NavigationRow";
import { AppBar } from "../../components/ui/AppBar";
import {
  StackActions,
  useIsFocused,
  useNavigation,
  type StaticScreenProps,
} from "@react-navigation/native";
import { SymbolView } from "../../components/ui/AppSymbol";
import { availableScratchWorkspaceRoot } from "@goat2/client-runtime/operations/projects";
import { isScratchProject } from "@goat2/client-runtime/state/projects";
import { pickableProjectGroups } from "@goat2/client-runtime/state/project-grouping";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Platform, Pressable, View, type TextInputInstance } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { cn } from "../../lib/cn";
import { ScreenContent } from "../../components/ui/ScreenContent";
import { Button } from "../../components/ui/Button";
import { SearchField } from "../../components/ui/SearchField";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { AppText as Text } from "../../components/ui/AppText";
import { ProjectFavicon } from "../../components/ProjectFavicon";
import { useProjects, useQuietThreadShells, useServerConfigs } from "../../state/entities";
import { projectEnvironment } from "../../state/projects";
import { useAtomCommand } from "../../state/use-atom-command";
import { retargetSavedNewTaskDraft } from "../../state/retarget-saved-draft";
import { useRemoteConnectionStatus } from "../../state/use-remote-environment-registry";
import type { WorkspaceState } from "../../state/workspaceModel";
import { useWorkspaceState } from "../../state/workspace";

import { usePromptLinkResolver } from "../prompt-links/usePromptLinkResolver";
import { useIncomingShare } from "../sharing/IncomingShareProvider";
import { parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { useExecutionMachine } from "../../state/execution-machine/useExecutionMachine";
import { MachineNotice, machineBlockMessage } from "../../components/ui/MachinePicker";
import { useNewTaskFlow } from "./new-task-flow-provider";
import { getProjectScopeSelectionTarget } from "./new-task-project-selection";
import { buildProjectPickerRows, filterProjectPickerRows } from "./new-task-project-picker";
import { useConnectHubEntryLabel } from "../connection/useConnectHubEntryLabel";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";
import { type SafeGTFn, useSafeGT } from "../../i18n/safeGT";

/** Connection phases in which a machine cannot add a project until something changes (#5649). */
const UNREACHABLE_PHASES: ReadonlySet<string> = new Set(["offline", "error", "reconnecting", "unsupported"]);

type NewTaskRouteParams = {
  readonly defaultMachine?: string;
  readonly incomingShareId?: string | string[];
  /** An existing draft whose project is gone; the chosen project takes it over. */
  readonly draftId?: string | string[];
  readonly prompt?: string | string[];
  readonly repo?: string | string[];
  readonly pr?: string | string[];
  readonly provider?: string | string[];
  readonly model?: string | string[];
  /** A fleet machine picked for the new task without a copy of its project: list that machine's projects. */
  readonly machine?: string | string[];
};

function deriveProjectEmptyState(
  catalogState: WorkspaceState,
  gt: SafeGTFn,
): {
  readonly title: string;
  readonly detail: string;
  readonly loading: boolean;
} {
  if (catalogState.isLoadingConnections) {
    return {
      title: gt("Loading environments"),
      detail: gt("Checking saved environments on this device."),
      loading: true,
    };
  }

  if (!catalogState.hasConnections) {
    return {
      title: gt("Connect your hub"),
      detail: gt("Connect your hub before creating a task."),
      loading: false,
    };
  }

  if (
    (catalogState.connectionState === "available" ||
      catalogState.connectionState === "offline" ||
      catalogState.connectionState === "error" ||
      catalogState.connectionState === "unsupported") &&
    !catalogState.hasLoadedShellSnapshot
  ) {
    return {
      title:
        catalogState.connectionState === "unsupported"
          ? gt("Client not supported")
          : gt("Environment unavailable"),
      detail:
        catalogState.connectionError ??
        gt("The saved environment is offline. Check the URL or start the environment, then retry."),
      loading: false,
    };
  }

  if (
    catalogState.hasConnectingEnvironment &&
    !catalogState.hasLoadedShellSnapshot &&
    catalogState.connectionError === null
  ) {
    return {
      title: gt("Connecting to environment"),
      detail: gt("Loading projects from the saved environment."),
      loading: true,
    };
  }

  return {
    title: gt("No projects found"),
    detail: gt("The connected environment did not report any projects."),
    loading: false,
  };
}

function NewTaskHeader(props: {
  readonly title: string;
  readonly subtitle: string | null;
  readonly canAddProject: boolean;
  /** Add project opens on the machine the new task runs on (owner P0 2026-12-07). */
  readonly onAddProject: () => void;
  readonly searchText: string;
  readonly onSearchTextChange: (text: string) => void;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const goBack = () => {
    if (navigation.canGoBack()) navigation.goBack();
    else navigation.getParent()?.goBack();
  };
  return (
    <>
      <AppBar
        title={props.title}
        subtitle={props.subtitle ?? undefined}
        sidebar={false}
        options={{ headerBackVisible: true }}
        hideBottomBorder
        onBack={goBack}
        actions={
          props.canAddProject
            ? [
                {
                  accessibilityLabel: gt("Add project"),
                  icon: "plus",
                  onPress: props.onAddProject,
                },
              ]
            : []
        }
        // On iPhone the header's search becomes the iOS 26 bottom toolbar pill, which floated over
        // the end of this list (owner report 2026-12-04); iOS searches at the top of the list instead.
        search={
          Platform.OS === "android"
            ? {
                value: props.searchText,
                onChangeText: props.onSearchTextChange,
                placeholder: gt("Search projects"),
              }
            : undefined
        }
      />
    </>
  );
}

/** A place a new thread can start without a registered project (No project, Folder path), in the picker's row style. */
function StartLocationRow(props: {
  readonly title: string;
  readonly subtitle: string;
  readonly icon: "text.bubble" | "folder";
  readonly onPress: () => void;
}) {
  if (Platform.OS === "android") {
    return (
      <NavigationRow
        className="bg-grouped-card"
        accessibilityLabel={props.title}
        title={props.title}
        subtitle={props.subtitle}
        subtitleNumberOfLines={1}
        onPress={props.onPress}
        leading={
          <SymbolView name={props.icon} size={22} tintColorClassName="accent-icon-muted" type="monochrome" />
        }
      />
    );
  }
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.title}
      onPress={props.onPress}
      className="flex-row items-center gap-3 bg-grouped-card px-4 py-3.5"
    >
      <View className="h-7 w-7 items-center justify-center">
        <SymbolView name={props.icon} size={18} tintColorClassName="accent-icon-muted" type="monochrome" />
      </View>
      <View className="min-w-0 flex-1">
        <Text className="text-base font-goat-bold leading-snug">{props.title}</Text>
        <Text className="text-xs leading-snug text-foreground-muted" numberOfLines={1}>
          {props.subtitle}
        </Text>
      </View>
      <SymbolView name="chevron.right" size={14} tintColorClassName="accent-chevron" type="monochrome" />
    </Pressable>
  );
}

type PickerProps = StaticScreenProps<NewTaskRouteParams | undefined>;

export function NewTaskRouteScreen(props: PickerProps) {
  return props.route.params?.defaultMachine === "1" ? (
    <InitialProjectPicker {...props} />
  ) : (
    <ProjectPicker {...props} />
  );
}

// New thread can open the project picker directly, with no draft underneath (#5610).
function InitialProjectPicker(props: PickerProps) {
  const host = useExecutionMachine();
  const gt = useSafeGT();
  const navigation = useNavigation();
  const flow = useNewTaskFlow();
  const [picked, setPicked] = useState<EnvironmentId | null>(null);
  const [opened, setOpened] = useState<{ id: EnvironmentId; ok: boolean }>();
  const target = picked ?? host.environmentId;
  const remote = target !== null && parseRemoteMachineKey(target) !== null;
  const open = useEffectEvent((id: EnvironmentId, current: () => boolean) =>
    flow.openMachineProjects(id, current),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- load projects through the selected fleet relay before showing any choices
  useEffect(() => {
    if (!target || !remote || opened?.id === target) return;
    let active = true;
    void open(target, () => active).then((projects) => {
      if (active) setOpened({ id: target, ok: projects !== null });
    });
    return () => {
      active = false;
    };
  }, [target, remote, opened]);
  if (target && (!remote || (opened?.id === target && opened.ok))) {
    return <ProjectPicker {...props} initialMachine={target} />;
  }
  const failed = opened?.id === target && !opened.ok;
  const message = failed
    ? gt("Could not open {machine}", {
        machine: host.machines.find((m) => m.environmentId === target)?.name ?? target,
      })
    : (machineBlockMessage(gt, host.resolution) ?? gt("Finding your default machine…"));
  return (
    <View className="flex-1 bg-sheet">
      <AppBar title={gt("Choose project")} onBack={() => navigation.goBack()} sidebar={false} />
      <ScrollView contentContainerClassName="px-5">
        <MachineNotice
          catalog={host}
          message={message}
          onPick={setPicked}
          retry={failed ? () => setOpened(undefined) : host.failed ? host.retry : undefined}
        />
      </ScrollView>
    </View>
  );
}

function ProjectPicker({
  route,
  initialMachine,
}: PickerProps & { initialMachine?: EnvironmentId }) {
  const gt = useSafeGT();
  const projects = useProjects();
  const threads = useQuietThreadShells();
  const [searchText, setSearchText] = useState("");
  const searchInputRef = useRef<TextInputInstance | null>(null);
  const {
    projectScopes,
    selectedEnvironmentId: flowEnvironmentId,
    selectedEnvironmentChosen: flowEnvironmentChosen,
    setProject,
    environments,
    fleetTarget,
  } = useNewTaskFlow();
  const selectedEnvironmentId = initialMachine ?? flowEnvironmentId;
  const selectedEnvironmentChosen = initialMachine !== undefined || flowEnvironmentChosen;
  const { connectedEnvironments } = useRemoteConnectionStatus();
  // A machine that cannot answer now. "available" (a saved machine the 1-hop policy dials on demand, which naming it in
  // the route does) and "connecting" can still answer.
  const cannotAnswer = (environmentId: EnvironmentId) =>
    connectedEnvironments.some(
      (environment) =>
        environment.environmentId === environmentId &&
        UNREACHABLE_PHASES.has(environment.connectionState),
    );
  // Owner P0 2026-12-07: Add project opened on whichever connected machine sorted first, so a
  // project meant for the machine the new task runs on landed elsewhere. Its route names that
  // machine, which also makes the 1-hop policy dial it (connection-surface.ts).
  // #5649: a machine the flow only fell back to (the first project's) is not named while it cannot answer and another
  // one is connected, so Add project opens on a connected machine instead of one that can add nothing.
  const sendsSelectedEnvironment =
    selectedEnvironmentId !== null &&
    (selectedEnvironmentChosen ||
      !cannotAnswer(selectedEnvironmentId) ||
      !connectedEnvironments.some((environment) => environment.connectionState === "connected"));
  const addProjectParams =
    sendsSelectedEnvironment && selectedEnvironmentId !== null
      ? { environmentId: String(selectedEnvironmentId) }
      : undefined;
  const routeMachineId =
    initialMachine ??
    (Array.isArray(route.params?.machine) ? route.params.machine[0] : route.params?.machine);
  // A fleet machine picked without its copy of the draft's project: only its projects, starting there.
  const choosingOn =
    environments.find(
      (environment) =>
        environment.fleet !== undefined && String(environment.environmentId) === routeMachineId,
    ) ??
    null;
  // A phone adds projects only on machines it reaches itself (phone_policy.rs keeps browse_directory, create_project
  // and open_project_folder with machine desktop-only), so on a fleet machine Add project says where to do it.
  const addProject = () => {
    const fleetLabel = fleetTarget?.label ?? choosingOn?.environmentLabel ?? null;
    if (fleetLabel !== null) {
      Dialog.alert(
        gt("Add the project on {machine} from a computer", { machine: fleetLabel }),
        gt(
          "This phone adds projects only on machines it is paired with. Add it on {machine} from GOAT on a computer, or pair this phone with {machine}.",
          { machine: fleetLabel },
        ),
      );
      return;
    }
    navigation.dispatch(StackActions.push("AddProject", addProjectParams));
  };
  const { state: catalogState } = useWorkspaceState();
  const navigation = useNavigation();
  const connectHubLabel = useConnectHubEntryLabel();
  const selectDetail = useSelectWorkspaceDetail();
  const isFocused = useIsFocused();
  const insets = useSafeAreaInsets();
  const { getShare, releaseShareReservation } = useIncomingShare();
  usePromptLinkResolver(route.params);
  const routeShareId = Array.isArray(route.params?.incomingShareId)
    ? route.params.incomingShareId[0]
    : route.params?.incomingShareId;
  const incomingShare = routeShareId ? getShare(routeShareId) : null;
  const routeDraftId = Array.isArray(route.params?.draftId)
    ? route.params.draftId[0]
    : route.params?.draftId;
  const incomingShareSubtitle = incomingShare
    ? incomingShare.attachments.length === 0
      ? gt("Choose a project for what you shared")
      : incomingShare.attachments.length === 1
        ? incomingShare.attachments[0]?.type === "image"
          ? gt("Choose a project for the image you shared")
          : gt("Choose a project for the file you shared")
        : incomingShare.attachments.every((attachment) => attachment.type === "image")
          ? gt("Choose a project for the {count} images you shared", {
              count: incomingShare.attachments.length,
            })
          : gt("Choose a project for the {count} files you shared", {
              count: incomingShare.attachments.length,
            })
    : null;
  const screenTitle = incomingShare ? gt("Start a task") : gt("Choose project");
  const screenSubtitle =
    incomingShareSubtitle ??
    (choosingOn === null
      ? null
      : gt("Projects on {machine}", { machine: choosingOn.environmentLabel }));
  const preferredEnvironmentId = choosingOn?.environmentId ?? selectedEnvironmentId;
  const projectEmptyState = deriveProjectEmptyState(catalogState, gt);
  const serverConfigs = useServerConfigs();
  const listScopes = pickableProjectGroups(projectScopes).filter(
    (scope) =>
      !scope.projects.every((project) =>
        isScratchProject(project, serverConfigs.get(project.environmentId)?.scratchWorkspaceRoot),
      ) &&
      (choosingOn === null ||
        scope.projects.some((project) => project.environmentId === choosingOn.environmentId)),
  );
  const connectedEnvironmentIds = new Set(
    connectedEnvironments
      .filter((environment) => environment.connectionState === "connected")
      .map((environment) => environment.environmentId),
  );
  // New Thread's fleet machine counts as reachable here, so its copy of a project is the one picked while it runs it.
  if (fleetTarget !== null) connectedEnvironmentIds.add(fleetTarget.environmentId);
  if (choosingOn !== null) connectedEnvironmentIds.add(choosingOn.environmentId);
  const projectRows = buildProjectPickerRows({
    scopes: listScopes,
    threads,
    environmentLabels: new Map([
      ...connectedEnvironments.map(
        (environment) => [environment.environmentId, environment.environmentLabel] as const,
      ),
      ...environments
        .filter((environment) => environment.fleet !== undefined)
        .map((environment) => [environment.environmentId, environment.environmentLabel] as const),
    ]),
    startsOn: (scope) =>
      getProjectScopeSelectionTarget(scope, preferredEnvironmentId, connectedEnvironmentIds)
        .environmentId,
  });
  const visibleRows = filterProjectPickerRows(projectRows, searchText);
  const resumedDestinationKeyRef = useRef<string | null>(null);
  const reservedDestinationProject = incomingShare?.destination
    ? (projects.find(
        (project) =>
          project.environmentId === incomingShare.destination?.environmentId &&
          project.id === incomingShare.destination?.projectId,
      ) ?? null)
    : null;
  const openScratch = useAtomCommand(projectEnvironment.openScratch, {
    reportFailure: false,
  });
  const scratchEnvironments = connectedEnvironments.filter(
    (environment) =>
      availableScratchWorkspaceRoot(
        environment.connectionState,
        serverConfigs.get(environment.environmentId),
      ) !== null,
  );
  const scratchEnvironment =
    scratchEnvironments.find(
      (environment) => environment.environmentId === selectedEnvironmentId,
    ) ??
    scratchEnvironments[0] ??
    null;
  // Where No project and Folder path start: the fleet machine being chosen, else the selected paired machine, else the
  // first connected one. Every machine takes both, registered projects or not.
  const startTarget = reservedDestinationProject
    ? null
    : (choosingOn ??
      connectedEnvironments.find(
        (environment) =>
          environment.environmentId === selectedEnvironmentId &&
          environment.connectionState === "connected",
      ) ??
      connectedEnvironments.find((environment) => environment.connectionState === "connected") ??
      null);
  const scratchStartInFlightRef = useRef(false);

  async function selectProject(project: EnvironmentProject): Promise<void> {
    if (incomingShare?.destination && !reservedDestinationProject) {
      try {
        await releaseShareReservation(incomingShare.id, incomingShare.destination);
      } catch (error) {
        Dialog.alert(
          gt("Could not change project"),
          error instanceof Error
            ? error.message
            : gt("The shared content reservation could not be updated."),
        );
        return;
      }
    }
    const root = navigation.getState()?.routeNames.includes("NewTaskProject")
      ? navigation
      : navigation.getParent();
    const rootState = root?.getState();
    const threadRoute = rootState?.routes[rootState.index - 1];
    if (!initialMachine && routeDraftId === undefined && isDraftThreadRoute(threadRoute)) {
      setProject(project);
      root?.goBack();
      return;
    }
    // Restamp only on choice, so backing out leaves the draft as it was.
    const retargeted =
      routeDraftId === undefined
        ? false
        : await retargetSavedNewTaskDraft(routeDraftId, {
            environmentId: project.environmentId,
            projectId: project.id,
          }).then(
            (found) => found,
            () => null,
          );
    if (retargeted === null) {
      Dialog.alert(
        gt("Could not change project"),
        gt("Saved drafts could not be loaded. Try again."),
      );
      return;
    }
    const draftId = retargeted ? routeDraftId : undefined;
    selectDetail({
      name: "Thread",
      params: {
        draft: {
          environmentId: String(project.environmentId),
          projectId: String(project.id),
          draftId,
          incomingShareId: incomingShare?.id,
        },
      },
    });
  }

  async function startScratch(): Promise<void> {
    if (!scratchEnvironment || scratchStartInFlightRef.current) return;
    const environmentId = scratchEnvironment.environmentId;
    scratchStartInFlightRef.current = true;
    const result = await openScratch({ environmentId, input: {} });
    if (result._tag === "Failure") {
      scratchStartInFlightRef.current = false;
      if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        Dialog.alert(
          gt("Could not start without a project"),
          error instanceof Error
            ? error.message
            : gt("The folder for threads without a project could not be created."),
        );
      }
      return;
    }
    // selectProject handles its own failures, so this never throws.
    await selectProject(result.value);
    scratchStartInFlightRef.current = false;
  }

  function selectStartLocation(project: EnvironmentProject) {
    rememberNewTaskStartLocation(project);
    void selectProject(project);
  }
  function startInFolder() {
    if (!startTarget) return;
    const target = startTarget;
    Dialog.prompt({
      title: gt("Folder path"),
      message: gt("Enter a folder on {machine}. The thread starts there.", {
        machine: target.environmentLabel,
      }),
      placeholder: gt("~/project"),
      initialValue: "",
      confirmText: gt("Start here"),
      onConfirm: (raw) => {
        const normalized = normalizeStartFolderPath(raw);
        if (!normalized.ok) {
          if (normalized.reason === "empty") {
            Dialog.alert(gt("Enter a folder path"), gt("The folder path cannot be empty."));
          } else {
            Dialog.alert(
              gt("Enter a full folder path"),
              gt("Start with /, ~ or a drive letter such as C:\\."),
            );
          }
          return;
        }
        selectStartLocation(folderStartLocation(target.environmentId, normalized.path));
      },
    });
  }

  useEffect(() => {
    const destination = incomingShare?.destination;
    if (!destination) {
      resumedDestinationKeyRef.current = null;
      return;
    }
    if (!isFocused) {
      // Reset on return so reserved-draft resume can retry without leaving project rows disabled.
      resumedDestinationKeyRef.current = null;
      return;
    }
    const destinationKey = `${incomingShare.id}:${destination.environmentId}:${destination.projectId}`;
    if (resumedDestinationKeyRef.current === destinationKey) {
      return;
    }
    if (!reservedDestinationProject) {
      return;
    }
    resumedDestinationKeyRef.current = destinationKey;
    selectDetail({
      name: "Thread",
      params: {
        draft: {
          environmentId: reservedDestinationProject.environmentId,
          projectId: reservedDestinationProject.id,
          title: reservedDestinationProject.title,
          incomingShareId: incomingShare.id,
        },
      },
    });
  }, [incomingShare, isFocused, reservedDestinationProject, selectDetail]);

  return (
    <View collapsable={false} className="flex-1 bg-sheet">
      <NewTaskHeader
        title={screenTitle}
        subtitle={screenSubtitle}
        canAddProject={catalogState.hasReadyEnvironment}
        onAddProject={addProject}
        searchText={searchText}
        onSearchTextChange={setSearchText}
      />

      <ScreenContent>
        <ScrollView
          contentInsetAdjustmentBehavior="automatic"
          automaticallyAdjustKeyboardInsets={Platform.OS === "ios"}
          showsVerticalScrollIndicator={false}
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode={Platform.OS === "ios" ? "interactive" : "on-drag"}
          className="flex-1"
          contentContainerStyle={{
            gap: Platform.OS === "android" ? 8 : 12,
            paddingBottom: Math.max(insets.bottom, 18) + 18,
            paddingHorizontal: Platform.OS === "android" ? 16 : 20,
            paddingTop: Platform.OS === "android" ? 16 : 8,
            ...(Platform.OS === "android" && visibleRows.length === 0
              ? { flexGrow: 1, justifyContent: "center" as const }
              : {}),
          }}
        >
          {Platform.OS !== "android" && projectRows.length > 0 ? (
            // A row, so the field's flex-1 fills the width and keeps its own height.
            <View style={{ flexDirection: "row" }}>
              <SearchField
                inputRef={searchInputRef}
                autoFocus={false}
                accessibilityLabel={gt("Search projects")}
                clearAccessibilityLabel={gt("Clear project search")}
                placeholder={gt("Search projects")}
                value={searchText}
                onChangeText={setSearchText}
              />
            </View>
          ) : null}
          {startTarget ? (
            <View
              collapsable={false}
              className={
                Platform.OS === "android"
                  ? "overflow-hidden rounded-[28px] bg-grouped-card"
                  : "overflow-hidden rounded-[24px] bg-grouped-card"
              }
            >
              <StartLocationRow title={gt("No project")} subtitle={gt("Start in the default folder on {machine}", { machine: startTarget.environmentLabel })} icon="text.bubble" onPress={() => {
                if (choosingOn === null && scratchEnvironment?.environmentId === startTarget.environmentId) void startScratch();
                else selectStartLocation(noProjectStartLocation(startTarget.environmentId));
              }} />
              <View className="border-t border-border-subtle">
                <StartLocationRow title={gt("Folder path")} subtitle={gt("Start in any folder on {machine}", { machine: startTarget.environmentLabel })} icon="folder" onPress={() => startInFolder()} />
              </View>
            </View>
          ) : null}
          {projectRows.length === 0 ? (
            <View
              collapsable={false}
              className={cn(
                "items-center gap-3 px-6 py-8",
                Platform.OS !== "android" && "rounded-[24px] bg-grouped-card",
              )}
            >
              {projectEmptyState.loading ? (
                <AppActivityIndicator colorClassName="accent-icon-muted" />
              ) : null}
              <Text className="text-center text-lg font-goat-bold text-foreground">
                {startTarget && !projectEmptyState.loading
                  ? gt("No projects on {machine}", { machine: startTarget.environmentLabel })
                  : projectEmptyState.title}
              </Text>
              <Text className="text-center text-sm leading-normal text-foreground-muted">
                {startTarget && !projectEmptyState.loading
                  ? gt("Start with No project or a folder path, or add a project.")
                  : projectEmptyState.detail}
              </Text>
              {Platform.OS === "android" ? (
                <>
                  <Button
                    label={catalogState.hasReadyEnvironment ? gt("Add new project") : connectHubLabel}
                    tone="primary"
                    onPress={() =>
                      catalogState.hasReadyEnvironment
                        ? addProject()
                        : navigation.navigate("ConnectionsNew")
                    }
                  />
                </>
              ) : !catalogState.hasReadyEnvironment ? (
                <View className="mt-1">
                  <Button
                    label={connectHubLabel}
                    tone="primary"
                    onPress={() => navigation.navigate("ConnectionsNew")}
                  />
                </View>
              ) : (
                <>
                  <View className="mt-1">
                    <Button
                      label={gt("Add new project")}
                      tone="primary"
                      onPress={addProject}
                    />
                  </View>
                </>
              )}
            </View>
          ) : visibleRows.length === 0 ? (
            <View className="items-center gap-2 px-6 py-8">
              <Text className="text-center text-lg font-goat-bold text-foreground">
                {gt("No matching projects")}
              </Text>
              <Text className="text-center text-sm leading-normal text-foreground-muted">
                {gt("Try a project name, folder or machine.")}
              </Text>
            </View>
          ) : (
            <View
              collapsable={false}
              className={
                Platform.OS === "android"
                  ? "overflow-hidden rounded-[28px] bg-grouped-card"
                  : "overflow-hidden rounded-[24px] bg-grouped-card"
              }
            >
              {visibleRows.map((row, scopeIndex) => {
                const scope = row.scope;
                const selectionTarget = getProjectScopeSelectionTarget(
                  scope,
                  preferredEnvironmentId,
                  connectedEnvironmentIds,
                );
                if (Platform.OS === "android") {
                  return (
                    <NavigationRow
                      className="bg-grouped-card"
                      key={scope.key}
                      title={scope.title}
                      subtitle={row.subtitle}
                      subtitleNumberOfLines={1}
                      subtitleEllipsizeMode="middle"
                      disabled={reservedDestinationProject !== null}
                      onPress={() => void selectProject(selectionTarget)}
                      leading={
                        <ProjectFavicon
                          environmentId={scope.representative.environmentId}
                          faviconPath={scope.representative.faviconPath}
                          projectIcon={scope.representative.projectIcon}
                          size={24}
                          projectTitle={scope.representative.title}
                          workspaceRoot={scope.representative.workspaceRoot}
                        />
                      }
                    />
                  );
                }
                return (
                  <View
                    key={scope.key}
                    className={cn(scopeIndex > 0 && "border-t border-border-subtle")}
                  >
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={scope.title}
                      disabled={reservedDestinationProject !== null}
                      onPress={() => void selectProject(selectionTarget)}
                      className="flex-row items-center gap-3 bg-grouped-card px-4 py-3.5"
                    >
                      <View className="h-7 w-7 items-center justify-center">
                        <ProjectFavicon
                          environmentId={scope.representative.environmentId}
                          faviconPath={scope.representative.faviconPath}
                          projectIcon={scope.representative.projectIcon}
                          size={20}
                          projectTitle={scope.representative.title}
                          workspaceRoot={scope.representative.workspaceRoot}
                        />
                      </View>
                      <View className="min-w-0 flex-1">
                        <Text className={cn("text-base leading-snug", "font-goat-bold")}>
                          {scope.title}
                        </Text>
                        <Text
                          className="text-xs leading-snug text-foreground-muted"
                          ellipsizeMode="middle"
                          numberOfLines={1}
                        >
                          {row.subtitle}
                        </Text>
                      </View>
                      <SymbolView
                        name="chevron.right"
                        size={14}
                        tintColorClassName="accent-chevron"
                        type="monochrome"
                      />
                    </Pressable>
                  </View>
                );
              })}
            </View>
          )}
        </ScrollView>
      </ScreenContent>
    </View>
  );
}
