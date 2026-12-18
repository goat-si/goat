import { TransitionRows } from "../../components/ui/TransitionRows";
import { useNavigation } from "@react-navigation/native";
import type { EnvironmentId } from "@goat2/contracts";
import { use, useDeferredValue, useEffect, useState } from "react";
import { Keyboard, Platform, Pressable, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { Chip } from "../../components/ui/Chip";
import { useSafeGT } from "../../i18n/safeGT";
import { useHardwareBack } from "../../lib/backHandler";
import { useEnvironments } from "../../state/environments";
import {
  GOAT2_PHONE_CAPABILITY_HOST_MEMORY,
  hasGoat2PhoneCapability,
  useGoat2PhoneCapabilities,
} from "../../state/goat2PhoneCapabilities";
import { useWorkspaceState } from "../../state/workspace";
import { environmentProjects as projectAtoms } from "../../state/projects";
import { environmentThreadShells, hotShellSnapshotAtom } from "../../state/threads";
import { useAtomValueWhileVisible, useHomeRouteVisibility } from "../home/home-route-visibility";
import {
  NativePrimaryColumnContext,
  NativeWorkspaceTabActivityContext,
} from "../../native/v5-workspace-context";
import { defaultHotShellKvStore } from "../../persistence/hot-shell-store";
import { FleetSwitcherSheet } from "../fleet/FleetSwitcherSheet";
import {
  fleetMachineIsOnline,
  fleetMachineSortRank,
  recordRecentFleetMachine,
  togglePinFleetMachine,
  useFleetUiState,
} from "../fleet/fleetModel";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { parseRemoteMachineKey } from "../fleet/threadMachine";
import { MobileBotLibrary } from "../goat-bot/MobileBotLibrary";
import { MobileBotMemory } from "../goat-bot/MobileBotMemory";
import type { MobileNoteWording, MobileNoteWordings } from "../goat-bot/mobileNoteWordings";
import { HostMemoryBrowser } from "../library/HostMemoryBrowser";
import { ArtifactsBrowser } from "../artifacts/ArtifactsBrowser";
import { submittedThreadParams } from "../threads/thread-route-state";
import { openSettings } from "../settings/settings-navigation";
import {
  isMobilePreviewDemoAllowed,
  useMobilePreviewDemoState,
} from "../showcase/mobilePreviewDemo";
import {
  WorkspaceTabHeader,
  WorkspaceTabHeaderButton,
  WorkspaceTabHeaderTitle,
} from "./WorkspaceTabHeader";
import { useWorkspaceFloatingDockClearance } from "./workspace-bottom-clearance-context";
import { useWorkspaceTabs } from "./workspace-tabs-context";
import {
  androidInlineSearchBackAction,
  resolveWorkspaceTabBottomClearance,
} from "./workspace-tabs-state";

type LibrarySegment = "files" | "memory" | "artifacts";
const LIBRARY_MACHINE_KEY = "goat.library.machine.v1";

interface LibraryRowSpec {
  readonly id: string;
  readonly icon: AppSymbolName;
  readonly title: string;
  readonly subtitle?: string;
}

const MEMORY_TAXONOMY_ROWS: ReadonlyArray<LibraryRowSpec> = [
  ...["me", "people", "work", "playbooks", "tasks", "journal", "external", "concepts", "sites", "machines", "bots", "threads", "conflicts"].map((id) => ({ id, icon: "folder.fill" as const, title: id })),
];

const DEMO_FILES_ROWS: ReadonlyArray<LibraryRowSpec> = [
  {
    id: "apps",
    icon: "folder.fill",
    title: "apps",
    subtitle: "desktop, engine-helper, mobile, web",
  },
  { id: "crates", icon: "folder.fill", title: "crates", subtitle: "14 folders" },
  { id: "design", icon: "folder.fill", title: "design" },
  { id: "docs", icon: "folder.fill", title: "docs" },
  { id: "pen", icon: "folder.fill", title: "pen" },
  {
    id: "scripts",
    icon: "folder.fill",
    title: "scripts",
    subtitle: "lane-merge.sh, build-dev-app.sh",
  },
  {
    id: "AGENTS.md",
    icon: "doc.text",
    title: "AGENTS.md",
    subtitle: "Edited 12 minutes ago · 18 KB",
  },
  { id: "Cargo.toml", icon: "doc.text", title: "Cargo.toml" },
];

/**
 * GOAT 2 Library Tab:
 * Top Files | Memory segmented switch, thumb-accessible Machine Pill opening Fleet Switcher Sheet,
 * and live workspace files / bot memory views.
 */
export function LibraryTabScreen(props: { readonly onOpenAccountMenu: () => void }) {
  const gt = useSafeGT();
  const memoryLabels: Readonly<Record<string, string>> = {
    me: gt("Me"), people: gt("People & Orgs"), work: gt("Work & Projects"), playbooks: gt("Playbooks"), tasks: gt("Tasks"), journal: gt("Journal"), external: gt("External Sources"), concepts: gt("Concepts"), sites: gt("Sites"), machines: gt("Machines"), bots: gt("Bots"), threads: gt("Threads"), conflicts: gt("Conflicts"),
  };
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  // Library stays mounted under an open thread, whose streaming rewrites thread shells many times a
  // second. While covered it holds the last values; it reads current ones as it starts to reappear.
  // An iPad primary column stays on screen while the detail route has the focus, so there the
  // column's presentation decides, as for Home.
  const { visible: routeVisible } = useHomeRouteVisibility();
  const primaryColumn = use(NativePrimaryColumnContext);
  const tabActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const onScreen = primaryColumn !== null ? tabActive && primaryColumn.presented : routeVisible && tabActive;
  const workspace = useWorkspaceState(onScreen);
  const fleetUi = useFleetUiState();
  const { presentationById } = useEnvironments();
  const projects = useAtomValueWhileVisible(projectAtoms.projectsAtom, onScreen);
  const threads = useAtomValueWhileVisible(environmentThreadShells.threadShellsAtom, onScreen);
  const hotShell = useAtomValueWhileVisible(hotShellSnapshotAtom, onScreen);
  const demo = useMobilePreviewDemoState();
  const demoEnabled = demo.enabled && isMobilePreviewDemoAllowed();

  const [localSegment, setLocalSegment] = useState<LibrarySegment>("memory");
  const [fleetSheetOpen, setFleetSheetOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [artifactRefreshKey, setArtifactRefreshKey] = useState(0);
  useEffect(() => navigation.addListener("focus", () => setArtifactRefreshKey((key) => key + 1)), [navigation]);
  const [wordings, setWordings] = useState<MobileNoteWordings>(() => new Map());
  const [lastMachine, setLastMachine] = useState<string | null>(() => {
    try {
      return defaultHotShellKvStore.getStringSync(LIBRARY_MACHINE_KEY);
    } catch {
      return null;
    }
  });
  const [override, setOverride] = useState<{
    revision: number;
    id: EnvironmentId;
  } | null>(null);

  const segment: LibrarySegment = demoEnabled ? demo.librarySegment : localSegment;
  const environments = workspace.environments;
  const fleetMachines = useFleetMachines();
  const sharedId = fleetUi.selectedEnvironmentId;
  // A new shared selection takes precedence over an earlier Library-only choice.
  const localChoice = override?.revision === fleetUi.selectionRevision ? override : null;
  const latestActivity = new Map<string, number>();
  for (const machine of hotShell?.machines ?? []) {
    latestActivity.set(machine.id, machine.lastActivityMs);
  }
  for (const thread of threads) {
    const timestamp = Date.parse(thread.updatedAt);
    if (Number.isFinite(timestamp)) {
      latestActivity.set(
        thread.environmentId,
        Math.max(latestActivity.get(thread.environmentId) ?? 0, timestamp),
      );
    }
  }
  const orderedMachines = [...fleetMachines].sort(
    (a, b) =>
      Number(fleetMachineIsOnline(b)) - Number(fleetMachineIsOnline(a)) ||
      fleetMachineSortRank(a) - fleetMachineSortRank(b) ||
      (latestActivity.get(b.environmentId) ?? 0) - (latestActivity.get(a.environmentId) ?? 0) ||
      a.label.localeCompare(b.label) ||
      String(a.environmentId).localeCompare(String(b.environmentId)),
  );
  const candidate = localChoice?.id ?? sharedId;
  // A remote machine is reached through the paired host; the phone cannot browse its files or memory,
  // so Library names it and says so instead of showing another machine's data.
  const remoteMachine =
    candidate !== null && parseRemoteMachineKey(candidate) !== null
      ? (fleetMachines.find((machine) => machine.environmentId === candidate) ?? null)
      : null;
  const activeEnvironment = remoteMachine
    ? null
    : (environments.find((env) => env.environmentId === candidate) ??
      environments.find((env) => env.environmentId === lastMachine) ??
      orderedMachines
        .map((machine) => environments.find((env) => env.environmentId === machine.environmentId))
        .find((env) => env !== undefined) ??
      null);
  const effectiveEnvId = remoteMachine?.environmentId ?? activeEnvironment?.environmentId ?? null;
  const settledSegment = useDeferredValue(segment);
  const settledMachine = useDeferredValue(effectiveEnvId);
  const switching = settledSegment !== segment || settledMachine !== effectiveEnvId;
  const chosenMachineLabel = remoteMachine?.label ?? activeEnvironment?.environmentLabel ?? null;

  const chooseMachine = (id: EnvironmentId) => {
    setOverride({ revision: fleetUi.selectionRevision, id });
    recordRecentFleetMachine(id);
    // Only a browsable machine counts as Library's last-used one; a remote pick must not erase it.
    if (parseRemoteMachineKey(id) !== null) return;
    setLastMachine(id);
    try {
      defaultHotShellKvStore.setStringSync(LIBRARY_MACHINE_KEY, id);
    } catch {
      // Keep the current selection even if device storage is unavailable.
    }
  };

  const activeCapabilities = activeEnvironment
    ? presentationById.get(activeEnvironment.environmentId)?.serverConfig?.environment.capabilities
    : undefined;
  const activeConnected = activeEnvironment?.connectionState === "connected";
  const phoneCapabilities = useGoat2PhoneCapabilities(
    activeEnvironment?.environmentId ?? null,
    activeConnected,
  );
  const supportsHostMemory = hasGoat2PhoneCapability(
    phoneCapabilities.capabilities,
    GOAT2_PHONE_CAPABILITY_HOST_MEMORY,
  );
  const supportsBotLibrary = activeCapabilities?.goatBotLibrary === true;
  const supportsBotNotes = activeCapabilities?.goatBotNotes === true;

  const environmentProjects = activeEnvironment && segment === "files" && !switching
    ? projects.filter((project) => project.environmentId === activeEnvironment.environmentId)
    : [];
  const normalizedQuery = searchQuery.trim().toLowerCase();
  const filteredProjects =
    normalizedQuery.length === 0
      ? environmentProjects
      : environmentProjects.filter(
          (project) =>
            project.title.toLowerCase().includes(normalizedQuery) ||
            project.workspaceRoot.toLowerCase().includes(normalizedQuery),
        );

  useHardwareBack(Platform.OS === "android" && searchOpen, () => {
    const action = androidInlineSearchBackAction({
      platform: Platform.OS,
      searchOpen,
      keyboardVisible: Keyboard.isVisible(),
    });
    if (action === "ignore") return false;
    if (action === "dismiss-keyboard") Keyboard.dismiss();
    else {
      setSearchOpen(false);
      setSearchQuery("");
    }
    return true;
  });

  const floatingDockClearance = useWorkspaceFloatingDockClearance();
  const workspaceTabs = useWorkspaceTabs();
  const bottomClearance = resolveWorkspaceTabBottomClearance({
    platform: Platform.OS,
    bottomInset: insets.bottom,
    showsComposer: false,
    usesFloatingDock: Platform.OS === "android" ? undefined : workspaceTabs?.usesFloatingDock,
    workspaceBottomClearance:
      Platform.OS === "android" ? floatingDockClearance : workspaceTabs?.bottomClearance,
  });

  const machineLabel = demoEnabled
    ? segment === "files"
      ? "Mac Studio"
      : "juns"
    : (chosenMachineLabel ?? gt("No machine"));
  const pathLabel =
    segment === "memory"
      ? `~/.goat2/memory · ${machineLabel}`
      : segment === "artifacts"
        ? `${gt("Artifacts")} · ${machineLabel}`
        : demoEnabled
        ? `~/Developer/goat2 · ${machineLabel}`
        : environmentProjects[0]
          ? `${environmentProjects[0].workspaceRoot} · ${machineLabel}`
          : `${gt("No workspace")} · ${machineLabel}`;

  const handleOpenFleetSwitcher = () => {
    if (environments.length === 0) {
      openSettings(navigation, "SettingsEnvironmentNew");
      return;
    }
    setFleetSheetOpen(true);
  };

  const handleToggleSearch = () => {
    setSearchOpen((open) => {
      if (open) setSearchQuery("");
      return !open;
    });
  };

  const handleWordingChange = (key: string, wording: MobileNoteWording | null) => {
    setWordings((current) => {
      const next = new Map(current);
      if (wording === null) next.delete(key);
      else next.set(key, wording);
      return next;
    });
  };

  const renderPairMachineCard = (title: string, body: string) => (
    <View className="rounded-[20px] border border-border bg-card p-5">
      <Text className="font-goat-semibold text-[15px] text-foreground">{title}</Text>
      <Text className="mt-1 mb-4 text-sm text-foreground-muted">{body}</Text>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Scan pairing QR code")}
        onPress={() => openSettings(navigation, "SettingsEnvironmentNew")}
        className="min-h-[44px] flex-row items-center justify-center gap-2 rounded-full bg-primary px-4 py-2.5 active:opacity-80"
      >
        <SymbolView
          name="qrcode.viewfinder"
          size={16}
          tintColorClassName="accent-primary-foreground"
        />
        <Text className="font-goat-semibold text-[15px] text-primary-foreground">
          {gt("Scan QR code")}
        </Text>
      </Pressable>
    </View>
  );

  return (
    <View className="flex-1 bg-screen">
      <WorkspaceTabHeader
        onOpenAccountMenu={props.onOpenAccountMenu}
        title={<WorkspaceTabHeaderTitle>{gt("Library")}</WorkspaceTabHeaderTitle>}
        trailing={
          <WorkspaceTabHeaderButton
            accessibilityLabel={gt("Filter library")}
            icon={searchOpen ? "xmark" : "magnifyingglass"}
            onPress={handleToggleSearch}
          />
        }
      />

      {/* Inline Search Input */}
      {!demoEnabled && searchOpen ? (
        <View className="mx-4 mb-3 flex-row items-center gap-2 rounded-xl border border-input-border bg-input px-3 py-2">
          <SymbolView name="magnifyingglass" size={15} tintColorClassName="accent-icon-muted" />
          <TextInput
            accessibilityLabel={
              segment === "memory"
                ? gt("Search memory")
                : segment === "artifacts"
                  ? gt("Search artifacts")
                  : gt("Search projects")
            }
            placeholder={
              segment === "memory"
                ? gt("Filter memory files")
                : segment === "artifacts"
                  ? gt("Filter artifacts by title")
                  : gt("Filter projects by name or path")
            }
            value={searchQuery}
            onChangeText={setSearchQuery}
            autoCapitalize="none"
            autoCorrect={false}
            className="min-w-0 flex-1 text-[15px] text-foreground"
          />
          {searchQuery.length > 0 ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Clear search")}
              onPress={() => setSearchQuery("")}
              hitSlop={Platform.OS === "android" ? 16 : 8}
            >
              <SymbolView
                name="xmark.circle.fill"
                size={16}
                tintColorClassName="accent-icon-muted"
              />
            </Pressable>
          ) : null}
        </View>
      ) : null}

      {/* Files | Memory Segmented Control */}
      <View
        accessibilityRole={Platform.OS === "ios" ? "tabbar" : "tablist"}
        className="mx-4 mb-3 flex-row rounded-xl bg-grouped-card p-1"
      >
        {(
          [
            ["files", gt("Files")],
            ["memory", gt("Memory")],
            ["artifacts", gt("Artifacts")],
          ] as const
        ).map(([key, label]) => {
          const active = segment === key;
          return (
            <Pressable
              key={key}
              testID={`library-segment-${key}`}
              accessibilityRole={Platform.OS === "ios" ? "button" : "tab"}
              accessibilityLabel={label}
              accessibilityState={{ selected: active }}
              onPress={() => setLocalSegment(key)}
              hitSlop={Platform.OS === "android" ? { top: 6, bottom: 6 } : undefined}
              className={
                active
                  ? "min-h-[36px] flex-1 items-center justify-center rounded-lg bg-card py-1.5"
                  : "min-h-[36px] flex-1 items-center justify-center rounded-lg py-1.5"
              }
            >
              <Text
                className={
                  active
                    ? "font-goat-semibold text-[14px] text-foreground"
                    : "font-goat-medium text-[14px] text-foreground-muted"
                }
              >
                {label}
              </Text>
            </Pressable>
          );
        })}
      </View>

      {/* Path & Machine Pill Selector Row */}
      <View className="flex-row items-center gap-2 px-4 pb-2.5">
        <SymbolView name="folder" size={15} tintColorClassName="accent-icon-muted" />
        <Text numberOfLines={1} className="min-w-0 flex-1 text-[13px] text-foreground-muted">
          {pathLabel}
        </Text>
        {orderedMachines.length <= 1 && chosenMachineLabel !== null ? (
          <View testID="library-machine-pill">
            <Chip label={chosenMachineLabel} glass />
          </View>
        ) : (
          <Pressable
            testID="library-machine-pill"
            accessibilityRole="button"
            accessibilityLabel={
              chosenMachineLabel !== null
                ? gt("Library machine, {machine}. Double tap to change.", {
                    machine: chosenMachineLabel,
                  })
                : gt("Pair machine")
            }
            onPress={handleOpenFleetSwitcher}
            className="min-h-[44px] justify-center"
          >
            <Chip
              label={chosenMachineLabel ?? gt("Pair machine")}
              trailingIcon="chevron.down"
              glass
            />
          </Pressable>
        )}
      </View>

      {!switching &&
      !demoEnabled &&
      segment === "memory" &&
      activeEnvironment !== null &&
      (!activeConnected || !phoneCapabilities.loaded || supportsHostMemory) ? (
        <View className="flex-1">
          <HostMemoryBrowser
            environmentId={activeEnvironment.environmentId}
            machineLabel={activeEnvironment.environmentLabel}
            connected={activeConnected && phoneCapabilities.loaded}
            supported={supportsHostMemory}
            searchQuery={searchQuery}
            onBrowseFiles={() => setLocalSegment("files")}
            active={onScreen && !searchOpen}
            bottomClearance={bottomClearance}
            footer={
              supportsBotNotes ? (
                <MobileBotMemory
                  environmentId={activeEnvironment.environmentId}
                  connected={activeConnected}
                  supported={true}
                  member={false}
                  wordings={wordings}
                  onWordingChange={handleWordingChange}
                />
              ) : undefined
            }
          />
        </View>
      ) : (
      <ScrollView
        className="flex-1"
        contentContainerStyle={{ paddingBottom: bottomClearance }}
        showsVerticalScrollIndicator={false}
      >
        {switching ? <TransitionRows /> : demoEnabled ? (
          <View className="px-4">
            {(segment === "memory" ? MEMORY_TAXONOMY_ROWS : DEMO_FILES_ROWS).map((row) => (
              <Pressable
                key={row.id}
                accessibilityRole="button"
                accessibilityLabel={segment === "memory" ? memoryLabels[row.id] ?? row.title : row.title}
                onPress={() => openSettings(navigation, "SettingsEnvironments")}
                className="min-h-[54px] flex-row items-center gap-3.5 border-b border-border py-2.5 active:bg-row-hover"
              >
                <SymbolView name={row.icon} size={18} tintColorClassName="accent-icon" />
                <View className="min-w-0 flex-1">
                  <Text numberOfLines={1} className="font-goat-medium text-[16px] text-foreground">
                    {segment === "memory" ? memoryLabels[row.id] ?? row.title : row.title}
                  </Text>
                  {row.subtitle ? (
                    <Text numberOfLines={1} className="text-[12px] text-foreground-muted">
                      {row.subtitle}
                    </Text>
                  ) : null}
                </View>
                <SymbolView name="chevron.right" size={12} tintColorClassName="accent-icon-muted" />
              </Pressable>
            ))}
          </View>
        ) : segment === "artifacts" ? (
          <View className="gap-4 px-4 pt-1">
            {activeEnvironment !== null ? (
              <ArtifactsBrowser
                environmentId={activeEnvironment.environmentId}
                machineLabel={activeEnvironment.environmentLabel}
                connected={activeConnected}
                connecting={activeEnvironment.connectionState === "connecting" || activeEnvironment.connectionState === "reconnecting"}
                searchQuery={searchQuery}
                refreshKey={artifactRefreshKey}
                onOpenArtifact={(artifact) => navigation.navigate("ArtifactViewer", {
                  environmentId: String(activeEnvironment.environmentId),
                  machineLabel: activeEnvironment.environmentLabel,
                  artifactId: artifact.artifactId,
                })}
                onOpenActions={(artifact) => navigation.navigate("ArtifactViewer", {
                  environmentId: String(activeEnvironment.environmentId),
                  machineLabel: activeEnvironment.environmentLabel,
                  artifactId: artifact.artifactId,
                  showActions: true,
                })}
                onSelectThread={(thread) =>
                  navigation.navigate("Thread", submittedThreadParams(thread.environmentId, thread.id))
                }
              />
            ) : remoteMachine ? (
              <Text className="text-sm text-foreground-muted">
                {gt("Artifacts are not available for this machine.")}
              </Text>
            ) : (
              renderPairMachineCard(
                gt("Artifacts live on your machine"),
                gt("Pair a machine to read the pages, diagrams and reports your agents saved there."),
              )
            )}
          </View>
        ) : segment === "files" ? (
          <View className="gap-4 px-4 pt-1">
            {filteredProjects.length > 0 ? (
              <View>
                {filteredProjects.map((project) => {
                  const projectThreads = threads.filter(
                    (thread) =>
                      thread.environmentId === project.environmentId &&
                      thread.projectId === project.id &&
                      thread.deletedAt === null,
                  );
                  const activeProjectThreads = projectThreads.filter(
                    (thread) => thread.archivedAt === null,
                  );
                  const threadCount = activeProjectThreads.length;
                  const threadCountLabel = `${threadCount} ${threadCount === 1 ? "thread" : "threads"}`;
                  return (
                    <Pressable
                      key={`${project.environmentId}:${project.id}`}
                      accessibilityRole="button"
                      accessibilityLabel={`Browse ${project.title}`}
                      onPress={() => {
                        navigation.navigate("ProjectFiles", {
                          environmentId: String(project.environmentId),
                          projectId: String(project.id),
                          cwd: project.workspaceRoot,
                          projectName: project.title,
                        });
                      }}
                      className="min-h-[54px] flex-row items-center gap-3.5 border-b border-border py-2.5 active:bg-row-hover"
                    >
                      <SymbolView name="folder.fill" size={18} tintColorClassName="accent-icon" />
                      <View className="min-w-0 flex-1">
                        <Text
                          numberOfLines={1}
                          className="font-goat-medium text-[16px] text-foreground"
                        >
                          {project.title}
                        </Text>
                        <Text
                          tabular
                          numberOfLines={1}
                          className="text-[12px] text-foreground-muted"
                        >
                          {project.workspaceRoot} · {threadCountLabel}
                        </Text>
                      </View>
                      <SymbolView
                        name="chevron.right"
                        size={12}
                        tintColorClassName="accent-icon-muted"
                      />
                    </Pressable>
                  );
                })}
              </View>
            ) : environmentProjects.length > 0 && normalizedQuery.length > 0 ? (
              <View className="rounded-[20px] border border-border bg-card p-5">
                <Text className="font-goat-semibold text-[15px] text-foreground">
                  {gt("No matching folders")}
                </Text>
                <Text className="mt-1 text-sm text-foreground-muted">
                  {gt("No workspace folders match “{query}”.", { query: searchQuery.trim() })}
                </Text>
              </View>
            ) : activeEnvironment ? (
              <View className="rounded-[20px] border border-border bg-card p-5">
                <Text className="font-goat-semibold text-[15px] text-foreground">
                  {gt("No workspace folders yet")}
                </Text>
                <Text className="mt-1 text-sm text-foreground-muted">
                  {gt("Projects opened on {machine} will appear here.", {
                    machine: activeEnvironment.environmentLabel,
                  })}
                </Text>
              </View>
            ) : remoteMachine ? (
              <Text className="text-sm text-foreground-muted">
                {gt("Files are not available for this machine.")}
              </Text>
            ) : (
              renderPairMachineCard(
                gt("Pair a machine to browse files"),
                gt(
                  "Scan your desktop QR code to inspect workspace folders and files from your phone.",
                ),
              )
            )}

            {activeEnvironment !== null && supportsBotLibrary ? (
              <MobileBotLibrary
                environmentId={activeEnvironment.environmentId}
                connected={activeConnected}
                supported={true}
              />
            ) : null}
          </View>
        ) : (
          <View className="gap-4 px-4 pt-1">
            {activeEnvironment !== null ? (
              <>
                {!activeConnected || !phoneCapabilities.loaded || supportsHostMemory ? (
                  <HostMemoryBrowser
                    environmentId={activeEnvironment.environmentId}
                    machineLabel={activeEnvironment.environmentLabel}
                    connected={activeConnected && phoneCapabilities.loaded}
                    supported={supportsHostMemory}
                    searchQuery={searchQuery}
                    onBrowseFiles={() => setLocalSegment("files")}
                  />
                ) : phoneCapabilities.loaded ? (
                  <View
                    testID="host-memory-unavailable"
                    className="gap-3 rounded-[20px] border border-border bg-card p-5"
                  >
                    <Text className="font-goat-semibold text-[15px] text-foreground">
                      {gt("Memory is managed on {machine}", {
                        machine: activeEnvironment.environmentLabel,
                      })}
                    </Text>
                    <Text className="text-sm text-foreground-muted">
                      {gt(
                        "Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.",
                      )}
                    </Text>
                    <View className="flex-row gap-2">
                      <Pressable
                        accessibilityRole="button"
                        accessibilityLabel={gt("Browse files")}
                        onPress={() => setLocalSegment("files")}
                        className="min-h-[40px] items-center justify-center rounded-full border border-border bg-grouped-card px-4 py-2 active:opacity-80"
                      >
                        <Text className="font-goat-medium text-sm text-foreground">
                          {gt("Browse files")}
                        </Text>
                      </Pressable>
                    </View>
                  </View>
                ) : null}
                {supportsBotNotes ? (
                  <MobileBotMemory
                    environmentId={activeEnvironment.environmentId}
                    connected={activeConnected}
                    supported={true}
                    member={false}
                    wordings={wordings}
                    onWordingChange={handleWordingChange}
                  />
                ) : null}
              </>
            ) : remoteMachine ? (
              <Text className="text-sm text-foreground-muted">
                {gt("Memory is not available for this machine.")}
              </Text>
            ) : (
              renderPairMachineCard(
                gt("Memory lives on your machine"),
                gt("Pair a machine to view workspace folders and machine memory."),
              )
            )}
          </View>
        )}
      </ScrollView>
      )}

      {/* Library shows one machine at a time, so the shared sheet offers no All machines row; a pick here is
          Library's own and leaves the other tabs' machine filter alone. */}
      <FleetSwitcherSheet
        open={fleetSheetOpen}
        machines={orderedMachines}
        selectedEnvironmentId={effectiveEnvId}
        pinnedIds={fleetUi.pinnedIds}
        recentIds={fleetUi.recentIds}
        allowAllOption={false}
        preserveOrder
        onClose={() => setFleetSheetOpen(false)}
        onSelectMachine={(id) => {
          if (id !== null) chooseMachine(id);
        }}
        onTogglePin={togglePinFleetMachine}
        onPairMachine={() => openSettings(navigation, "SettingsEnvironmentNew")}
      />
    </View>
  );
}
