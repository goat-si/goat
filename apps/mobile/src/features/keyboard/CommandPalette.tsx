import { hiddenGoatBotThreadKeysAtom } from "../threads/goatBotThreadVisibility";
import { paletteListedThreads } from "@goat2/client-runtime/state/launch-fold";
import { useAtomValue } from "@effect/atom-react";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { commandPaletteSideInsets, deriveOverlaySpan } from "../../lib/adaptive-viewport";
import { useAdaptiveViewport } from "../../native/adaptive-layout-context";
import { useSafeGT } from "../../i18n/safeGT";
import { environmentServerConfigsAtom } from "../../state/server";
import type { EnvironmentId } from "@goat2/contracts";
import { uuidv4 } from "../../lib/uuid";
import { useNavigation } from "@react-navigation/native";
import {
  claimThreadOpen,
  nextShownOrder,
  threadSearchSubject,
  type EnvironmentThreadSearchMatch,
  type ShownOrder,
} from "@goat2/client-runtime/state/thread-search";
import { THREAD_JUMP_KEYBINDING_COMMANDS } from "@goat2/contracts";
import {
  foldSearchQuery,
  PALETTE_MESSAGE_LIMIT,
  rankMessageMatches,
  splitSearchText,
  pickedQuery,
  threadRecentUse,
} from "@goat2/shared/paletteSearch";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  KeyboardAvoidingView,
  Platform,
  Pressable,
  Text as NativeText,
  TextInput,
  useWindowDimensions,
  View,
  type TextInputInstance,
} from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";

import { GestureHandlerRootView } from "react-native-gesture-handler";

import { ProjectFavicon } from "../../components/ProjectFavicon";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { RowPressable } from "../../components/ui/RowPressable";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { cn } from "../../lib/cn";
import { deriveBottomControlInsets } from "../../lib/reserved-regions";
import { scopedProjectKey, scopedThreadKey } from "../../lib/scopedEntities";
import { useNativeLayoutMetrics } from "../../native/native-layout-metrics";
import { GoatKeyboardCommands } from "../../native/GoatKeyboardCommands";
import { useProjects, useThreadShell, useThreadShells } from "../../state/entities";
import { useThreadSearch } from "../../state/queries";
import { requestThreadMessageJump } from "../threads/threadMessageJump";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { ThreadSearchMatchExcerpt } from "../threads/thread-search-match";
import {
  filterCommandPaletteItems,
  memoryPaletteItem,
  nextPaletteIndex,
  type CommandPaletteItem,
  type CommandPaletteResult,
} from "./commandPaletteItems";
import { parseActiveThreadPath, type HardwareKeyboardCommand } from "./hardwareKeyboardCommands";
import { threadJumpIndex } from "./threadKeyboardShortcuts";
import { PullRequestGlyph } from "../pull-requests/pullRequestGlyphs";
import { openSettings } from "../settings/settings-navigation";
import { Goat2HostMemoryProbe } from "../settings/memoryReachability";
import { memoryPaletteAvailable } from "../settings/memoryReachability.logic";
import { useSelectWorkspaceTab } from "../workspace/useSelectWorkspaceTab";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";

const PALETTE_COMMANDS: ReadonlyArray<HardwareKeyboardCommand> = [
  "commandPalette",
  "paletteDismiss",
  "paletteNext",
  "palettePrevious",
  ...THREAD_JUMP_KEYBINDING_COMMANDS,
];
const ROW_HEIGHT = 50;
// The "In messages" label above the first message match; server results always come last.
const SECTION_LABEL_HEIGHT = 26;

const ACTION_ICONS: Record<string, AppSymbolName> = {
  newTask: "square.and.pencil",
  newThread: "square.and.pencil",
  addProject: "folder.badge.plus",
  memory: "book",
  settings: "gearshape",
  appearance: "paintbrush",
  environments: "desktopcomputer",
  usage: "chart.bar.xaxis",
  archive: "archivebox",
  files: "doc.text",
  terminal: "terminal",
  review: PullRequestGlyph.pullRequest,
  copyThreadReference: "link",
};

function itemIcon(item: CommandPaletteItem): AppSymbolName {
  if (item.kind === "thread") return "text.bubble";
  return ACTION_ICONS[item.key] ?? "ellipsis";
}

// Recycled rows get the item and one shared callback, so moving the selection re-renders
// only the rows it leaves and reaches.
const PaletteRow = memo(function PaletteRow(props: {
  readonly item: CommandPaletteResult;
  readonly index: number;
  readonly selected: boolean;
  readonly searchMatch?: EnvironmentThreadSearchMatch;
  readonly searchQuery: string;
  readonly onSelect: (item: CommandPaletteResult) => void;
}) {
  const { item, onSelect } = props;
  const gt = useSafeGT();
  const hint = item.matchHint?.label;
  const hintLabel = hint === "Project" ? gt("Project")
    : hint === "Environment" ? gt("Environment")
    : hint === "Branch" ? gt("Branch")
    : hint;
  const threadProject = item.kind === "thread" ? item.project : undefined;
  const hasMatch = Boolean(props.searchMatch || item.matchHint);
  // A project match already spells out the name. Keep it beside the mark for all other matches.
  const detail = item.matchHint?.label === "Project"
    ? null
    : item.matchHint?.label === "Environment"
      ? threadProject?.title
      : item.detail;
  const foregroundClassName = props.selected
    ? "text-thread-selected-foreground"
    : "text-foreground";
  const mutedForegroundClassName = props.selected
    ? "text-thread-selected-foreground-muted"
    : "text-foreground-muted";
  return (
    <RowPressable
      accessibilityRole="button"
      interactionOpacity={props.selected ? 0 : 1}
      accessibilityState={{ selected: props.selected }}
      onPress={() => onSelect(item)}
      className={
        props.selected
          ? "mx-2 flex-row items-center gap-3 rounded-xl bg-thread-selected px-3"
          : "mx-2 flex-row items-center gap-3 rounded-xl px-3"
      }
      style={{ height: ROW_HEIGHT }}
    >
      <View className="w-7 items-center">
        {props.item.kind === "project" && props.item.project ? (
          <ProjectFavicon
            environmentId={props.item.project.environmentId}
            faviconPath={props.item.project.faviconPath}
            projectIcon={props.item.project.projectIcon}
            projectTitle={props.item.project.title}
            size={20}
            workspaceRoot={props.item.project.workspaceRoot}
          />
        ) : (
          <SymbolView
            name={itemIcon(props.item)}
            size={20}
            tintColorClassName={
              props.selected ? "accent-thread-selected-foreground" : "accent-icon"
            }
          />
        )}
      </View>
      <View className="flex-1">
        <View className="flex-row items-baseline gap-2">
          <Text numberOfLines={1} className={cn("shrink text-base", foregroundClassName)}>
            {props.item.titleRanges?.length
              ? splitSearchText(props.item.title, props.item.titleRanges).map((part) => (
                  <Text
                    key={part.start}
                    className={cn("text-base", part.highlighted && "font-goat-bold")}
                  >
                    {part.text}
                  </Text>
                ))
              : props.item.title}
          </Text>
        </View>
        <View className="flex-row items-center gap-1">
          {threadProject ? (
            <ProjectFavicon
              environmentId={threadProject.environmentId}
              faviconPath={threadProject.faviconPath}
              projectIcon={threadProject.projectIcon}
              projectTitle={threadProject.title}
              size={15}
              workspaceRoot={threadProject.workspaceRoot}
            />
          ) : null}
          {detail ? (
            <Text
              numberOfLines={1}
              className={cn(
                hasMatch ? "max-w-[40%] shrink" : "flex-1",
                "text-sm",
                mutedForegroundClassName,
              )}
            >
              {detail}
            </Text>
          ) : null}
          {props.searchMatch ? (
            <View className="min-w-0 flex-1">
              <ThreadSearchMatchExcerpt
                match={props.searchMatch}
                query={props.searchQuery}
                selected={props.selected}
                compact
              />
            </View>
          ) : props.item.matchHint ? (
            <Text numberOfLines={1} className={cn("min-w-0 flex-1 text-sm", mutedForegroundClassName)}>
              {threadProject && props.item.matchHint.label === "Project"
                ? null
                : `${hintLabel}: `}
              {splitSearchText(props.item.matchHint.text, props.item.matchHint.ranges).map((part) => (
                <Text
                  key={part.start}
                  className={cn("text-sm", part.highlighted && "font-goat-bold")}
                >
                  {part.text}
                </Text>
              ))}
            </Text>
          ) : null}
        </View>
      </View>
      {Platform.OS !== "android" && props.index < 9 ? (
        <NativeText
          className={cn("w-8 shrink-0 text-right text-sm tabular-nums", mutedForegroundClassName)}
        >
          ⌘{props.index + 1}
        </NativeText>
      ) : null}
    </RowPressable>
  );
});

/** Mounted only while open, so the app root does not subscribe to the full thread catalog. */
export function CommandPalette(props: {
  readonly pathname: string;
  readonly onClose: () => void;
  readonly onCommand: (command: HardwareKeyboardCommand) => void;
}) {
  const navigation = useNavigation();
  const selectTab = useSelectWorkspaceTab();
  const { themeVariables } = useAppearancePreferences();
  const selectDetail = useSelectWorkspaceDetail();
  const runCommand = props.onCommand;
  const projects = useProjects();
  const threads = useThreadShells();
  const hiddenParents = useAtomValue(hiddenGoatBotThreadKeysAtom);
  const activeThreadRef = useMemo(() => parseActiveThreadPath(props.pathname), [props.pathname]);
  const activeThread = useThreadShell(activeThreadRef);
  const visitThread = useAtomCommand(threadEnvironment.visit, { reportFailure: false });
  const environments = useWorkspaceEnvironments();
  const memoryConfigs = useAtomValue(environmentServerConfigsAtom);
  // GOAT 2 hosts serve memory without capabilities.memory; one probe per environment reports them.
  const [goat2HostMemoryIds, setGoat2HostMemoryIds] = useState<ReadonlySet<EnvironmentId>>(
    () => new Set(),
  );
  const reportGoat2HostMemory = useCallback((environmentId: EnvironmentId, available: boolean) => {
    setGoat2HostMemoryIds((current) => {
      if (current.has(environmentId) === available) return current;
      const next = new Set(current);
      if (available) next.add(environmentId);
      else next.delete(environmentId);
      return next;
    });
  }, []);
  const gt = useSafeGT();
  const { savedConnectionsById } = useSavedRemoteConnections();
  const [query, setQuery] = useState("");
  // Ranking is relative to when the palette opened, so rows do not reorder as time passes.
  const [now] = useState(() => Date.now());
  const [selection, setSelection] = useState<string | null>(null);
  const [visible, setVisible] = useState(true);
  const pendingAction = useRef<(() => void) | null>(null);
  const closing = useRef(false);
  const inputRef = useRef<TextInputInstance>(null);
  const listRef = useRef<LegendListRef>(null);
  const { width, height } = useWindowDimensions();
  // The palette floats above every column, so it keeps itself inside the window's side insets
  // and to one side of a book fold (UIKit's division, or Android's separating fold).
  const bounds = commandPaletteSideInsets({
    platform: Platform.OS,
    native: deriveBottomControlInsets(useNativeLayoutMetrics()),
    span: deriveOverlaySpan(useAdaptiveViewport(), width),
    width,
  });
  const searchEnvironmentIds = useMemo(
    () =>
      environments
        .filter((environment) => environment.connectionState === "connected")
        .map((environment) => environment.environmentId),
    [environments],
  );
  const memoryProbeEnvironmentIds = useMemo(
    () => [
      ...new Set([
        ...environments.map((environment) => environment.environmentId),
        ...(activeThreadRef ? [activeThreadRef.environmentId] : []),
      ]),
    ],
    [environments, activeThreadRef],
  );
  // The palette matches environment names when there are several; older rows must match the same.
  const environmentLabels =
    environments.length > 1
      ? Object.fromEntries(
          searchEnvironmentIds.flatMap((environmentId) => {
            const label = savedConnectionsById[environmentId]?.environmentLabel;
            return label === undefined ? [] : [[environmentId, label]];
          }),
        )
      : undefined;
  const search = useThreadSearch(
    searchEnvironmentIds,
    query.startsWith(">") ? "" : query,
    environmentLabels === undefined ? {} : { environmentLabels },
  );
  const contentMatchByKey = useMemo(
    () =>
      new Map(
        search.matches
          .filter((match) => match.source === "user" || match.source === "assistant")
          .map((match) => [scopedThreadKey(match.environmentId, match.threadId), match]),
      ),
    [search.matches],
  );
  const items = useMemo(() => {
    const actions: CommandPaletteItem[] = [
      {
        key: "notes",
        kind: "action",
        title: gt("Open notes"),
        searchTerms: ["Open notes", "note", "markdown", "hub", "노트", "메모"],
        run: () => navigation.navigate("Notes"),
      },
      {
        key: "newTask",
        kind: "action",
        title: gt("New thread in…"),
        searchTerms: ["New thread in…", "new task", "chat", "create", "project"],
        run: () => runCommand("newTask"),
      },
      {
        key: "addProject",
        kind: "action",
        title: gt("Add project"),
        searchTerms: ["Add project", "folder", "clone", "repository", "git"],
        run: () => navigation.navigate("AddProject"),
      },
      {
        key: "settings",
        kind: "action",
        title: gt("Open settings"),
        searchTerms: ["Open settings", "preferences", "configuration"],
        run: () => selectTab("settings"),
      },
      {
        key: "appearance",
        kind: "action",
        title: gt("Appearance"),
        searchTerms: ["Appearance", "theme", "colors", "dark", "light"],
        run: () => openSettings(navigation, "SettingsAppearance"),
      },
      {
        key: "environments",
        kind: "action",
        title: gt("Manage environments"),
        searchTerms: ["Manage environments", "connections", "server", "remote"],
        run: () => openSettings(navigation, "SettingsEnvironments"),
      },
      {
        key: "scheduledTasks",
        kind: "action",
        title: gt("Scheduled tasks"),
        searchTerms: ["Scheduled tasks", "schedule", "automations", "recurring"],
        run: () => openSettings(navigation, "SettingsScheduledTasks"),
      },
      {
        key: "usage",
        kind: "action",
        title: gt("Usage"),
        searchTerms: ["Usage", "limits", "accounts", "quota"],
        run: () => openSettings(navigation, "SettingsUsage"),
      },
      {
        key: "archive",
        kind: "action",
        title: gt("Archived threads"),
        searchTerms: ["Archived threads", "restore", "history"],
        run: () => openSettings(navigation, "SettingsArchive"),
      },
    ];
    if (
      memoryPaletteAvailable({
        activeEnvironmentId: activeThreadRef?.environmentId ?? null,
        configs: memoryConfigs,
        goat2HostMemoryIds,
      })
    ) {
      actions.push(
        memoryPaletteItem(gt("Open memory"), () =>
          openSettings(
            navigation,
            "SettingsMemory",
            activeThreadRef
              ? {
                  environmentId: activeThreadRef.environmentId,
                  thread: activeThreadRef,
                  ...(activeThread
                    ? {
                        project: {
                          environmentId: activeThread.environmentId,
                          projectId: activeThread.projectId,
                        },
                      }
                    : {}),
                }
              : undefined,
          ),
        ),
      );
    }
    const projectByKey = new Map(
      projects.map((project) => [scopedProjectKey(project.environmentId, project.id), project]),
    );
    const activeProject = activeThread
      ? projectByKey.get(scopedProjectKey(activeThread.environmentId, activeThread.projectId))
      : null;
    if (activeProject) {
      actions.unshift({
        key: "newThread",
        kind: "action",
        title: gt("New thread in {project}", { project: activeProject.title }),
        searchTerms: [`New thread in ${activeProject.title}`, "new task", "chat", "create"],
        run: () =>
          selectDetail({
            name: "Thread",
            params: {
              draft: {
                requestId: uuidv4(),
                environmentId: activeProject.environmentId,
                projectId: activeProject.id,
                title: activeProject.title,
              },
            },
          }),
      });
    }
    if (activeThreadRef) {
      actions.push({
        key: "copy-thread-id",
        kind: "action",
        title: gt("Copy thread ID"),
        searchTerms: ["Copy thread ID", "thread", "id", "clipboard"],
        run: () => copyTextWithHaptic(activeThreadRef.threadId, { target: "thread-id" }),
      });
      const threadActions = [
        ["files", gt("Go to file"), ["Go to file", "open", "files", "browse", "search"]],
        ["terminal", gt("Open terminal"), ["Open terminal", "shell", "console"]],
        ["review", gt("Review changes"), ["Review changes", "diff", "git", "pull request"]],
        ["copyThreadReference", gt("Copy PR link or thread"), ["Copy PR link or thread", "reference", "clipboard"]],
      ] as const;
      actions.push(
        ...threadActions.map(([command, title, searchTerms]) => ({
          key: command,
          kind: "action" as const,
          title,
          searchTerms,
          run: () => runCommand(command),
        })),
      );
    }
    const openProjects = projects.filter((project) => project.archivedAt == null);
    const projectItems: CommandPaletteItem[] = [
      ...openProjects.filter((project) => project.pinnedAt != null),
      ...openProjects.filter((project) => project.pinnedAt == null),
    ].map((project) => ({
      key: `project:${scopedProjectKey(project.environmentId, project.id)}`,
      kind: "project",
      project,
      title: project.title,
      detail: `${gt("New thread")} · ${savedConnectionsById[project.environmentId]?.environmentLabel ?? project.environmentId}`,
      searchTerms: [project.workspaceRoot, "new thread", "project"],
      run: () =>
        selectDetail({
          name: "Thread",
          params: {
            draft: {
              requestId: uuidv4(),
              environmentId: project.environmentId,
              projectId: project.id,
              title: project.title,
            },
          },
        }),
    }));
    const threadItems: CommandPaletteItem[] = paletteListedThreads(
      threads,
      new Date(now).toISOString(),
      hiddenParents,
    ).map((thread) => {
      const project = projectByKey.get(scopedProjectKey(thread.environmentId, thread.projectId));
      const environment =
        savedConnectionsById[thread.environmentId]?.environmentLabel ?? thread.environmentId;
      return {
        key: scopedThreadKey(thread.environmentId, thread.id),
        kind: "thread",
        ...(project ? { project } : {}),
        title: thread.title || gt("Untitled thread"),
        detail: [project?.title, environment].filter(Boolean).join(" · "),
        searchTerms: [],
        threadSearch: threadSearchSubject(
          thread,
          project?.title,
          environments.length > 1 ? environment : null,
        ),
        // Last among threads: picking the thread already open does nothing.
        ...(thread.environmentId === activeThread?.environmentId && thread.id === activeThread.id
          ? { secondary: true }
          : {}),
        run: () =>
          selectDetail({
            name: "Thread",
            params: { environmentId: String(thread.environmentId), threadId: String(thread.id) },
          }),
      };
    });
    // Recent means used recently: written in or opened, whichever is later.
    threadItems.sort(
      (left, right) =>
        (right.threadSearch ? threadRecentUse(right.threadSearch) : 0) -
        (left.threadSearch ? threadRecentUse(left.threadSearch) : 0),
    );
    return [...actions, ...projectItems, ...threadItems];
  }, [
    gt,
    selectTab,
    activeThread,
    memoryConfigs,
    goat2HostMemoryIds,
    activeThreadRef,
    environments.length,
    hiddenParents,
    navigation,
    now,
    projects,
    runCommand,
    savedConnectionsById,
    selectDetail,
    threads,
  ]);
  const rankedMessageKeys = useMemo(() => {
    const subjectByKey = new Map(
      items.flatMap((item) => (item.threadSearch ? [[item.key, item.threadSearch] as const] : [])),
    );
    const keyOf = (match: EnvironmentThreadSearchMatch) =>
      scopedThreadKey(match.environmentId, match.threadId);
    return rankMessageMatches(
      search.matches,
      (match) => subjectByKey.get(keyOf(match)),
      foldSearchQuery(query),
      now,
      { withoutTitleMatches: true },
    ).map(keyOf);
  }, [items, now, query, search.matches]);
  // Rows already shown keep their places when a slower environment answers.
  const [shownOrder, setShownOrder] = useState<ShownOrder | null>(null);
  const messageOrder = nextShownOrder(
    shownOrder,
    search.query,
    rankedMessageKeys,
    PALETTE_MESSAGE_LIMIT,
  );
  if (messageOrder !== shownOrder) setShownOrder(messageOrder);
  const messageMatchKeys = useMemo(
    () => messageOrder.keys.slice(0, messageOrder.shown),
    [messageOrder.keys, messageOrder.shown],
  );
  const results = useMemo(() => {
    const ranked = filterCommandPaletteItems(items, query, messageMatchKeys, now);
    // Recent threads leave out the open one, which would always lead them.
    const activeKey = activeThread
      ? scopedThreadKey(activeThread.environmentId, activeThread.id)
      : null;
    return query.trim() ? ranked : ranked.filter((item) => item.key !== activeKey);
  }, [activeThread, items, messageMatchKeys, now, query]);
  const runResult = (item: CommandPaletteResult) => {
    const thread =
      item.kind === "thread" && query.trim() && !query.startsWith(">")
        ? threads.find(
            (candidate) => scopedThreadKey(candidate.environmentId, candidate.id) === item.key,
          )
        : undefined;
    // A message result opens the thread at that message.
    const messageId = item.fromMessages ? contentMatchByKey.get(item.key)?.messageId : undefined;
    if (messageId) requestThreadMessageJump(item.key, messageId);
    // A pick sends its open with the query, always, so the server records it;
    // the thread screen then skips its own open. The open thread is no pick.
    if (thread && !item.secondary) claimThreadOpen(thread.environmentId, thread.id, Date.now());
    if (thread && thread.lastVisitedAt !== undefined && !item.secondary) {
      void visitThread({
        environmentId: thread.environmentId,
        input: {
          threadId: thread.id,
          visitedAt: thread.updatedAt,
          opened: true,
          searchQuery: pickedQuery(query),
        },
      });
    }
    item.run();
  };
  const firstMessageIndex = results.findIndex((item) => item.fromMessages);
  const selectedIndex = Math.max(
    0,
    results.findIndex((item) => item.key === selection),
  );
  const selectedKey = results[selectedIndex]?.key;
  // The native list follows the highlighted row. Key presses move it, but so do
  // live thread updates and late message matches that reorder or drop the
  // selected row under a kept selection, so no single handler owns the scroll.
  useEffect(() => {
    if (selectedIndex === 0) {
      // Centering before the list measures its height scrolls half the first row out of view.
      void listRef.current?.scrollToOffset({ offset: 0, animated: false });
    } else if (selectedKey !== undefined) {
      void listRef.current?.scrollToIndex({
        index: selectedIndex,
        animated: false,
        viewPosition: 0.5,
      });
    }
  }, [selectedIndex, selectedKey]);

  const dismissed = useRef(false);
  const dismissFallback = useRef<ReturnType<typeof setTimeout> | null>(null);
  const handleDismissed = useCallback(() => {
    if (dismissFallback.current !== null) clearTimeout(dismissFallback.current);
    dismissFallback.current = null;
    if (dismissed.current) return;
    dismissed.current = true;
    // Present navigation sheets only after UIKit has dismissed this modal.
    props.onClose();
    pendingAction.current?.();
  }, [props]);
  useEffect(
    () => () => {
      if (dismissFallback.current !== null) clearTimeout(dismissFallback.current);
    },
    [],
  );

  function close(run?: () => void) {
    if (closing.current) return;
    closing.current = true;
    pendingAction.current = run ?? null;
    setVisible(false);
    // iOS may drop onDismiss during presentation or competing sheets; a fallback clears stale palette state.
    dismissFallback.current = setTimeout(handleDismissed, 400);
  }

  function onCommand(command: HardwareKeyboardCommand) {
    if (command === "commandPalette" || command === "paletteDismiss") {
      close();
    } else if (command === "paletteNext" || command === "palettePrevious") {
      setSelection(
        results[nextPaletteIndex(selectedIndex, command === "paletteNext" ? 1 : -1, results.length)]
          ?.key ?? null,
      );
    } else {
      const item = results[threadJumpIndex(command)];
      if (item) close(() => runResult(item));
    }
  }

  const selectResult = (item: CommandPaletteResult) => close(() => runResult(item));
  // Recycled containers re-render a row only when its data or extraData changes.
  const listExtraData = {
    contentMatchByKey,
    firstMessageIndex,
    searchQuery: search.query,
    selectedKey,
    selectResult,
  };

  return (
    <AdaptiveSheetContainer
      layout="window"
      visible={visible}
      transparent
      animationType="fade"
      onShow={() => inputRef.current?.focus()}
      onRequestClose={() => close()}
      onDismiss={handleDismissed}
    >
      {memoryProbeEnvironmentIds.map((environmentId) => (
        <Goat2HostMemoryProbe
          key={environmentId}
          environmentId={environmentId}
          onChange={reportGoat2HostMemory}
        />
      ))}
      <GestureHandlerRootView className="flex-1">
        <GoatKeyboardCommands enabledCommands={PALETTE_COMMANDS} onCommand={onCommand}>
          <KeyboardAvoidingView
            behavior="padding"
            className="flex-1 items-center justify-center py-4"
            style={{ paddingLeft: 16 + bounds.left, paddingRight: 16 + bounds.right }}
          >
            <Pressable
              className="absolute inset-0 bg-backdrop"
              accessibilityLabel={gt("Close command palette")}
              onPress={() => close()}
            />
            <GlassSurface
              accessibilityViewIsModal
              className="bg-sheet"
              tintColorClassName="accent-sheet/20"
              fallbackColor={themeVariables["--color-sheet"]}
              style={{
                width: Math.max(0, Math.min(600, width - 32 - bounds.left - bounds.right)),
                height: Math.min(520, height - 80),
                borderRadius: 20,
              }}
            >
              <View className="px-3 pb-2.5 pt-3.5">
                <View className="h-[38px] flex-row items-center gap-1.5 pr-2.5 pl-[11px]">
                  <SymbolView
                    name="magnifyingglass"
                    size={15}
                    tintColorClassName="accent-foreground-muted"
                    type="monochrome"
                  />
                  <TextInput
                    ref={inputRef}
                    accessibilityLabel={gt("Search commands, projects, and threads")}
                    placeholder={gt("Search commands, projects, and threads…")}
                    placeholderTextColorClassName="accent-placeholder"
                    autoCorrect={false}
                    autoCapitalize="none"
                    clearButtonMode="while-editing"
                    className="h-[34px] flex-1 px-0 py-0 font-sans text-base text-foreground"
                    value={query}
                    onChangeText={(value) => {
                      setQuery(value);
                      setSelection(null);
                      // The follow effect stays idle when the top row and its key are unchanged,
                      // so a touch-scrolled list would otherwise keep its old offset.
                      void listRef.current?.scrollToOffset({ offset: 0, animated: false });
                    }}
                    returnKeyType="go"
                    submitBehavior="submit"
                    onSubmitEditing={() => {
                      const item = results[selectedIndex];
                      if (item) close(() => runResult(item));
                    }}
                  />
                </View>
              </View>
              <LegendList
                ref={listRef}
                data={results}
                extraData={listExtraData}
                keyboardShouldPersistTaps="handled"
                keyExtractor={(item) => item.key}
                recycleItems
                estimatedItemSize={ROW_HEIGHT}
                // The labelled row is ROW_HEIGHT + SECTION_LABEL_HEIGHT tall. Sizes are measured,
                // not fixed: LegendList keeps a fixed size per key, and the label moves between keys.
                getItemType={(_item, index) => (index === firstMessageIndex ? "labelled" : "row")}
                contentContainerStyle={{ paddingBottom: 8 }}
                ListEmptyComponent={
                  <Text className="p-5 text-center text-foreground-muted">
                    {search.isPending
                      ? gt("Searching…")
                      : search.failed
                        ? gt("Couldn't search messages")
                        : gt("No results")}
                  </Text>
                }
                // Message results from slower environments may still arrive below.
                ListFooterComponent={
                  results.length > 0 &&
                  !query.startsWith(">") &&
                  (search.isPending || search.failed) ? (
                    <Text
                      accessibilityRole="alert"
                      className="px-5 pt-2 text-xs text-foreground-muted"
                    >
                      {search.isPending
                        ? gt("Searching messages…")
                        : gt("Couldn't search messages")}
                    </Text>
                  ) : undefined
                }
                renderItem={({ item, index }) => (
                  <>
                    {index === firstMessageIndex ? (
                      <Text
                        className="px-5 pt-2 text-xs text-foreground-muted"
                        style={{ height: SECTION_LABEL_HEIGHT }}
                      >
                        {gt("In messages")}
                      </Text>
                    ) : null}
                    <PaletteRow
                      item={item}
                      index={index}
                      selected={item.key === selectedKey}
                      searchMatch={item.fromMessages ? contentMatchByKey.get(item.key) : undefined}
                      searchQuery={search.query}
                      onSelect={selectResult}
                    />
                  </>
                )}
              />
            </GlassSurface>
          </KeyboardAvoidingView>
        </GoatKeyboardCommands>
      </GestureHandlerRootView>
    </AdaptiveSheetContainer>
  );
}
