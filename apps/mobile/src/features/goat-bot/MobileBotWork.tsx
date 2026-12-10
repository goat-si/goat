import { mobileBotFollowedItems, sectionLabel } from "./MobileBotFollowedThread";
import {
  accessDenied,
  botHomeWork,
  withoutSnoozedBotTasks,
  goatBotTurnsOutsideList,
  goatBotWaitingInChatText,
  goatBotTaskOwnThread,
  groupBotWork,
  type GoatBotAccent,
  type GoatBotTaskCard,
  type GoatBotWaitingTurn,
} from "@goat/client-runtime/goatBot";
import { botRoutineRows } from "@goat/client-runtime/scheduledTasks";
import type { BotProfile, EnvironmentId, ThreadId } from "@goat/contracts";
import { BotId, CHANNEL_LIST_CHILD_WORK_MAX_TASKS, ChannelTaskId } from "@goat/contracts";
import { lazy, Suspense, useEffect, useRef, useState, type ReactNode } from "react";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useReduceMotionEnabled } from "../../lib/appState";
import {
  FlatList,
  Modal,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { channelEnvironment } from "../../state/channels";
import { useEnvironments } from "../../state/environments";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { mobileBotHomeListShown, pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { MobileBotStatusCard } from "./MobileBotStatusCard";
import { useMobilePoolBrain } from "./pool/mobilePoolState";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";
import { mobileBotChannelItems } from "./mobileBotChannelItems";
import { mobileBotComputerItems } from "./mobileBotComputerItems";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import { mobileBotLibraryItems } from "./mobileBotLibraryItems";
import { MobileBotSuggested } from "./MobileBotSuggested";
import type { MobileBotSettingsPage } from "./mobileBotSuggestions";
import type { MobileNoteWording, MobileNoteWordings } from "./mobileNoteWordings";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";
import { useMobileHomeTaskReads } from "./useMobileAcknowledgeTaskRead";
import { SymbolView } from "../../components/ui/AppSymbol";
import {
  type MobileBotHomeItem,
  isMobileWorkRowCollapsed,
  mobileBotTaskListItems,
  carded,
} from "./MobileBotTaskList";
import { message, MobileBotWorkIdentity, MobileBotWorkTabs } from "./mobileBotHomeItems";
import { MobileBotPeek } from "./MobileBotPeek";
import { mobileBotWorkDetails } from "./mobileBotWorkDetails";
import { useMobileHomeCurrentWork } from "./useMobileHomeCurrentWork";
import { type GoatBotKeptWork, goatBotWorkListScope, useKeptWork } from "./useKeptWhileOffline";
import { useMobileBotWorkHistory } from "./useMobileBotWorkHistory";
import { useMobileHistoryAnnouncements } from "./useMobileHistoryAnnouncements";
import { useAfterSheetGone } from "./useAfterSheetGone";
import { MobileBotTaskSearch } from "./MobileBotTaskSearch";
import { MobileBotHomeChip } from "./MobileBotHomeChip";
import { useMobileTaskScreen } from "./useMobileTaskScreen";
import type { MobileTaskApprovalObservation } from "./useMobileBotTaskLookup";
import { MobileTaskHeader } from "./MobileTaskHeader";
import { GOAT_BOT_NEW_ROUTINE_DRAFT } from "./goatBotDraftRequests";
import { useSafeGT } from "../../i18n/safeGT";
import { MobileBotRoutines } from "./MobileBotRoutines";
import { MobileBotActionChip } from "./MobileBotSvgChips";
import type { MobileBotHomeFocus } from "./useGoatBotEventTargets";
import { NO_TASK_CHIPS, type MobileTaskChips } from "./mobileBotTaskStatus";

const STICKY_TABS_CLEARANCE = 56;
/** How many times a scroll to an unmeasured entry is tried again as the list lays out more. */
const SCROLL_RETRIES = 3;
const NO_WORDINGS: MobileNoteWordings = new Map();
type HomeScroll = Readonly<{ key: string; viewPosition: number; viewOffset: number }>;
import {
  MOBILE_CHECK_IN_DRAFT,
  type MobileCheckInDraft,
  type MobileCheckInDraftUpdate,
} from "./mobileCheckInDraft";

// The Pool card loads only on a host that sends host_status.poolBrain (the Pool on); with the Pool off Home never pulls it in.
const HostPoolPrimaryCard = lazy(() => import("./pool/PoolPrimaryCard").then((m) => ({ default: m.HostPoolPrimaryCard })));

const tabs = ["Home", "Library"] as const;

export function MobileBotWork(props: {
  readonly taskId?: ChannelTaskId;
  readonly taskCard?: ReactNode;
  /** The bot's face for the header chip Android draws above the chat. */
  readonly chipFace?: ReactNode;
  /** Android: an action after the chat's header chip (Find in chat). */
  readonly chipTrailing?: ReactNode;
  /** Back action for Android's custom top bar when the screen can pop. */
  readonly onBack?: (() => void) | undefined;
  readonly heroFace?: ReactNode;
  /** The home sheet's open state when the chat's header chip controls it. */
  readonly open?: boolean;
  readonly onOpenChange?: (open: boolean) => void;
  readonly visible: boolean;
  /** The screen is focused and the app active, so what it shows has been seen. */
  readonly seen?: boolean;
  readonly onOpenTask: (id: ChannelTaskId, title?: string) => void;
  /** Only the Home sheet, opened over a task's own screen: no chat chip or header. */
  readonly sheetOnly?: boolean;
  /** The bot's chat is under this sheet; false over a task's own screen. */
  readonly chatBelow?: boolean;
  /** The title the opener carried, for a task the current list does not hold. */
  readonly taskTitle?: string | undefined;
  /** Opens a coding thread the task started. */
  readonly onOpenThread: (thread: {
    readonly environmentId: EnvironmentId;
    readonly id: ThreadId;
  }) => void;
  /** A member bot's work; the main bot's when absent. */
  readonly member?: {
    readonly botId: BotId;
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
    readonly name: string;
    readonly defaultModelSelection: BotProfile["defaultModelSelection"];
  } | null;
  /** The bot's own turns asking a question in the chat behind this sheet. */
  readonly turnsWaiting?: ReadonlyArray<GoatBotWaitingTurn>;
  /** What the chat calls this bot. */
  readonly botName?: string;
  /** The bot's profile picture, shown at the top of the sheet. */
  readonly botAvatar?: string | null | undefined;
  /** A member's color for its face. */
  readonly botAccent?: GoatBotAccent | null | undefined;
  /** The main bot, named on a member's inherited model. */
  readonly main?: Pick<BotProfile, "name"> | null;
  /** Fills the chat's message box, false when it already holds one; absent while it cannot send. */
  readonly onDraft?: ((text: string) => boolean) | undefined;
  /** Opens Edit bot for this member; absent for the main bot or when it cannot be edited. */
  readonly onEditBot?: (() => void) | undefined;
  /** The sheet has finished going away (iOS). */
  readonly onDismissed?: (() => void) | undefined;
  /** Task cards in the conversation; the Tasks tab lists the ones the server no longer does. */
  readonly chatTasks?: ReadonlyArray<GoatBotTaskCard>;
  /** The chat's kept work list for this computer and bot; offline, Home lists it if it has none. */
  readonly chatWork?: GoatBotKeptWork | null;
  /** The transcript's card for the task this screen shows, for a task the server no longer lists. */
  readonly taskCardInfo?: GoatBotTaskCard | null;
  /** Changes when the bot answers or a task moves on, which may have changed the notes. */
  readonly notesRefreshKey?: string | undefined;
  /** Changes with every task record in the bot's conversation, including tasks past the list. */
  readonly workRevision?: string | null | undefined;
  /** The newest chip of each task in the conversation: what its worker asks of the person. */
  readonly taskChips?: MobileTaskChips | undefined;
  readonly renderTaskApprovals?:
    | ((observation: MobileTaskApprovalObservation) => ReactNode)
    | undefined;
  /** What the home opens on, from an event line; seq changes on every request. */
  readonly focus?: (MobileBotHomeFocus & { readonly seq: number }) | null | undefined;
  /** Closes the sheet and opens a Settings page over this bot's chat, so Back returns to it. */
  readonly onOpenSettings?: ((page: MobileBotSettingsPage) => void) | undefined;
}) {
  const home = useMobileGoatBotHomeMode();
  const chips = props.taskChips ?? NO_TASK_CHIPS;
  // The sheet reaches the bottom of the screen; its last entry clears the home indicator.
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  // Android MobileSheetSafeArea already wraps in SafeAreaView (top + bottom insets).
  const bottomInset = Platform.OS === "android" ? 24 : insets.bottom + 24;
  const selected = pickMobileGoatBotHomeEnvironment(home.environments, home.botRef, home.pickedEnvironmentId);
  const environmentId = selected?.environmentId ?? null;
  const { presentationById } = useEnvironments();
  const capabilities = environmentId
    ? presentationById.get(environmentId)?.serverConfig?.environment.capabilities
    : undefined;
  const member = props.member ?? null;
  const poolBrain = useMobilePoolBrain(member === null ? environmentId : null);
  const enabled = mobileBotHomeListShown({
    connected: selected?.connected === true,
    capabilities,
    member: member !== null,
  });
  const botName = props.botName ?? member?.name ?? "GOAT Bot";
  const threads = useEnvironmentQuery(
    environmentId && enabled && (member === null || capabilities?.goatBotMembers === true)
      ? channelEnvironment.listBotThreads({
          environmentId,
          input: member === null ? {} : { botId: member.botId },
        })
      : null,
  );
  const threadScope = JSON.stringify([environmentId, member?.threadId ?? home.botRef?.threadId]);
  const workScope = goatBotWorkListScope(environmentId, member?.botId ?? null);
  const offline = selected?.connected !== true;
  const listData = useKeptWork(threads.data, workScope, offline, props.chatWork, threads.isPending);
  const rows = listData?.rows ?? [];
  const [ownOpen, setOwnOpen] = useState(false);
  const open = props.open ?? ownOpen;
  const setOpen = props.onOpenChange ?? setOwnOpen;
  // Each opening of the Home sheet starts a new walk through older work, as web's Home does.
  const [sheet, setSheet] = useState({ open, generation: 0 });
  if (sheet.open !== open)
    setSheet({ open, generation: open ? sheet.generation + 1 : sheet.generation });
  // Pages belong to one opening of Home; an accepted read mark to the computer and bot alone.
  const workOwner = JSON.stringify([threadScope, member?.botId ?? null]);
  const history = useMobileBotWorkHistory({
    environmentId,
    botId: member?.botId ?? null,
    capabilities,
    current: props.taskId ? null : listData,
    loaded: threads.successResult !== null,
    home: threads,
    enabled: enabled && open && !props.taskId,
    scope: JSON.stringify([workOwner, sheet.generation]),
    owner: workOwner,
    fallbackTasks: props.chatTasks,
  });
  useMobileHistoryAnnouncements(open && !props.taskId ? history : null);
  // Home lists older work with the current list; a task's own screen reads the current list only.
  const { snoozed } = history.snoozeList;
  const homeRows = props.taskId ? rows : withoutSnoozedBotTasks(history.rows, snoozed);
  const [showSnoozed, setShowSnoozed] = useState(false);
  const homeRemote = props.taskId ? (listData?.remoteWork ?? []) : history.remoteWork;
  const [olderHome, setOlderHome] = useState<"open" | "closing" | null>(null);
  const afterOlderHome = useAfterSheetGone(props.visible, Platform.OS !== "android", workOwner);
  // The task this sheet peeks at; its child work loads like a task screen's.
  const [peekTaskId, setPeekTaskId] = useState<ChannelTaskId | null>(null);
  const childTaskId = props.taskId ?? peekTaskId;
  const children = useEnvironmentQuery(
    environmentId && enabled && capabilities?.goatBotChildWork === true && childTaskId
      ? channelEnvironment.listChildWork({ environmentId, input: { taskIds: [childTaskId] } })
      : null,
  );
  const routines = useEnvironmentQuery(
    environmentId && selected?.connected && open && !props.taskId
      ? serverEnvironment.scheduledTasksLive({ environmentId, input: {} })
      : null,
  );
  const childData = useKeptWork(children.data, workScope, offline, undefined, children.isPending);
  const work = environmentId
    ? groupBotWork(homeRows, childData?.groups ?? [], environmentId, homeRemote)
    : { inProgress: [], done: [] };
  const task = [...work.inProgress, ...work.done].find(
    (entry) => entry.row.task.taskId === props.taskId,
  );
  const botId = member?.botId ?? BotId.make("main");
  const older = !task && listData !== null && (offline || threads.successResult !== null);
  const renderTaskApprovals =
    props.visible && props.taskId !== undefined && !chips.has(props.taskId)
      ? props.renderTaskApprovals
      : undefined;
  const actions = useMobileTaskScreen({
    environmentId,
    owner: workOwner,
    botId,
    taskId: props.taskId ?? null,
    enabled,
    capabilities,
    supportsSnooze: capabilities?.goatBotTaskSnooze === true,
    list: threads,
    holdsTask: task !== undefined,
    needsApprovalObservation: renderTaskApprovals !== undefined,
    workRevision: props.workRevision,
    childGroups: childData?.groups ?? [],
  });
  const current = useMobileHomeCurrentWork(environmentId, botId);
  // A task that is its own thread (GOAT 2 lists a bot's threads as tasks) has no task screen, where
  // a follow-up would lose which work it meant: it opens its thread instead.
  const openTaskOrThread = (id: ChannelTaskId, title?: string) => {
    const thread = goatBotTaskOwnThread(rows, id);
    if (thread === null) props.onOpenTask(id, title);
    else props.onOpenThread({ environmentId: thread.environmentId, id: thread.threadId });
  };
  const openTaskFromHome = (id: ChannelTaskId, title?: string) => {
    closeSheet();
    openTaskOrThread(id, title);
  };
  // What the work list says about each task and thread; the machines follow its changes.
  const workKey = rows
    .map((row) =>
      row.kind === "task"
        ? `${row.task.taskId}:${row.task.status}:${row.lastActivityAt}`
        : `${row.threadId}:${row.state}`,
    )
    .join("|");
  const [tab, setTab] = useState<(typeof tabs)[number]>("Home");
  // An event line opens the home on Home with its task peeked or its routine scrolled to.
  const [focusSeq, setFocusSeq] = useState(0);
  const [routineFocus, setRoutineFocus] = useState<{ id: string; seq: number } | null>(null);
  const [showAllRoutines, setShowAllRoutines] = useState(false);
  // A task the list had not loaded yet when the home opened on it, and one it turned out to lack.
  const [taskFocus, setTaskFocus] = useState<ChannelTaskId | null>(null);
  const [leaveFor, setLeaveFor] = useState<{ id: ChannelTaskId; seq: number } | null>(null);
  const leftFor = useRef(0);
  // The focus whose routine row has reported its place and refined the scroll.
  const routineLanded = useRef(0);
  const listRef = useRef<FlatList<MobileBotHomeItem>>(null);
  // A scroll to an entry the list has not measured lands near it and tries the entry again once
  // the list has laid out more, a few times at most.
  const lastScroll = useRef<HomeScroll | null>(null);
  const scrollRetry = useRef<HomeScroll | null>(null);
  const scrollAttempts = useRef(0);
  const [returnKey, setReturnKey] = useState<string | null>(null);
  if (!open && returnKey !== null) setReturnKey(null);
  const attemptScroll = (scroll: HomeScroll) => {
    const index = homeItems.findIndex((item) => item.key === scroll.key);
    if (index < 0) {
      lastScroll.current = null;
      scrollRetry.current = null;
      return;
    }
    listRef.current?.scrollToIndex({
      index,
      viewPosition: scroll.viewPosition,
      viewOffset: scroll.viewOffset,
    });
  };
  const scrollHome = (scroll: HomeScroll) => {
    lastScroll.current = scroll;
    scrollRetry.current = null;
    scrollAttempts.current = 0;
    attemptScroll(scroll);
  };
  if (open && props.focus && props.focus.seq !== focusSeq) {
    setFocusSeq(props.focus.seq);
    setTab("Home");
    const focusedTask = props.focus.kind === "task" ? ChannelTaskId.make(props.focus.id) : null;
    setPeekTaskId(focusedTask);
    setTaskFocus(focusedTask);
    setReturnKey(null);
    setLeaveFor(null);
    setRoutineFocus(
      props.focus.kind === "routine" ? { id: props.focus.id, seq: props.focus.seq } : null,
    );
  }
  // Once a settled, successful read answers, a focused task is either listed (the peek shows it)
  // or has left the list and opens on its own screen. Until then, a failed or still-refreshing read
  // keeps the person on Home with the focus held, so a later answer still decides it.
  const listedTasks =
    threads.data !== null && threads.error === null && !threads.isPending ? rows : null;
  const missingTask =
    taskFocus !== null &&
    listedTasks !== null &&
    !listedTasks.some((row) => row.kind === "task" && row.task.taskId === taskFocus)
      ? taskFocus
      : null;
  if (taskFocus !== null && missingTask === null && listedTasks !== null) {
    setPeekTaskId(taskFocus);
    setTaskFocus(null);
  }
  if (missingTask !== null) {
    setTaskFocus(null);
    setPeekTaskId(null);
    setLeaveFor({ id: missingTask, seq: focusSeq });
  }
  // A note's new wording outlives the sheet, which closes while the person deals with a message
  // already in the box; it goes on a successful fill or Cancel. Notes belong to the machine.
  const [noteWordings, setNoteWordings] = useState<{
    readonly environmentId: EnvironmentId | null;
    readonly byNote: MobileNoteWordings;
  }>({ environmentId, byNote: new Map() });
  const wordings = noteWordings.environmentId === environmentId ? noteWordings.byNote : NO_WORDINGS;
  const setWording = (note: string, wording: MobileNoteWording | null) =>
    setNoteWordings((current) => {
      const byNote = new Map(current.environmentId === environmentId ? current.byNote : []);
      if (wording === null) byNote.delete(note);
      else byNote.set(note, wording);
      return { environmentId, byNote };
    });
  // The check-in being set up, and its save, live here for this bot on this machine: its
  // virtualized cell can unmount while the person scrolls or a save is still running.
  // A save that finishes after the sheet moved to another bot settles that bot's draft only.
  const checkInScope = threadScope;
  const [checkIns, setCheckIns] = useState<Readonly<Record<string, MobileCheckInDraft>>>({});
  const [expandedByScope, setExpandedByScope] = useState<
    Readonly<Record<string, ReadonlyArray<ChannelTaskId>>>
  >({});
  const expanded = expandedByScope[checkInScope] ?? [];
  const expandedChildren = useEnvironmentQuery(
    environmentId &&
      open &&
      enabled &&
      capabilities?.goatBotChildWork === true &&
      expanded.length > 0
      ? channelEnvironment.listChildWork({ environmentId, input: { taskIds: [...expanded] } })
      : null,
  );
  const expandedData = useKeptWork(
    expandedChildren.data,
    workScope,
    offline,
    undefined,
    expandedChildren.isPending,
  );
  const detailWork =
    environmentId && expanded.length > 0
      ? groupBotWork(homeRows, expandedData?.groups ?? [], environmentId, homeRemote)
      : null;
  const toggleExpanded = (id: ChannelTaskId) =>
    setExpandedByScope((current) => {
      const ids = current[checkInScope] ?? [];
      return {
        ...current,
        [checkInScope]: ids.includes(id)
          ? ids.filter((item) => item !== id)
          : [...ids, id].slice(-CHANNEL_LIST_CHILD_WORK_MAX_TASKS),
      };
    });
  const [showAllFinished, setShowAllFinished] = useState(false);
  const checkInDraft = checkIns[checkInScope] ?? MOBILE_CHECK_IN_DRAFT;
  const updateCheckIn: MobileCheckInDraftUpdate = (update) =>
    setCheckIns((current) => ({
      ...current,
      [checkInScope]: update(current[checkInScope] ?? MOBILE_CHECK_IN_DRAFT),
    }));
  const peekEntry =
    peekTaskId === null || !enabled
      ? null
      : ([...work.inProgress, ...work.done].find((entry) => entry.row.task.taskId === peekTaskId) ??
        null);
  // A peeked task that left the list is forgotten, so it does not reopen when it returns.
  if (peekTaskId !== null && peekEntry === null && (listedTasks !== null || !enabled))
    setPeekTaskId(null);
  const closeSheet = () => {
    setReturnKey(null);
    setPeekTaskId(null);
    setTaskFocus(null);
    setOpen(false);
  };
  const newRoutine = props.onDraft
    ? () => {
        if (props.onDraft?.(GOAT_BOT_NEW_ROUTINE_DRAFT)) closeSheet();
      }
    : undefined;
  const openSettings = (page: MobileBotSettingsPage) =>
    props.onOpenSettings &&
    (() => {
      props.onOpenSettings?.(page);
      closeSheet();
    });
  const reduceMotion = useReduceMotionEnabled();
  const openTask = openTaskOrThread;
  // oxlint-disable-next-line goat/react-effect-budget -- Navigate to a task screen once the list a focused task waited on arrives without it.
  useEffect(() => {
    if (leaveFor === null || leftFor.current === leaveFor.seq) return;
    leftFor.current = leaveFor.seq;
    setOpen(false);
    openTask(leaveFor.id);
  }, [leaveFor, openTask, setOpen]);
  // The system back (Android's button or gesture) leaves a peek before it leaves the sheet.
  const leavePeek = () => {
    if (
      peekTaskId !== null &&
      !showAllFinished &&
      environmentId &&
      isMobileWorkRowCollapsed(homeRows, environmentId, homeRemote, peekTaskId, chips)
    ) {
      setShowAllFinished(true);
      setReturnKey(JSON.stringify(["task", peekTaskId]));
    }
    setPeekTaskId(null);
    setTaskFocus(null);
  };
  const goBack = () => {
    if (peekTaskId !== null) leavePeek();
    else closeSheet();
  };
  useMobileHomeTaskReads({
    environmentId,
    seen: (props.seen ?? props.visible) && actions.canUpdate,
    task: task?.row ?? (actions.lookup.state === "known" ? actions.lookup.task.row : null),
    peek: open ? (peekEntry?.row ?? null) : null,
    scope: workOwner,
    // A mark reaches the walk showing its computer and bot; only a sent one rereads.
    onAcknowledged: (taskId, through, scope, sent) =>
      actions.marked(taskId, scope, sent, history.markRead(scope, taskId, through)),
  });
  const routineThreadId = member?.threadId ?? home.botRef?.threadId ?? null;
  // Only the order matters here, and it does not depend on the time; the card reads its own clock.
  const boundRoutines =
    routineThreadId === null ? [] : botRoutineRows(routines.data?.tasks ?? [], routineThreadId, 0);
  if (
    routineFocus &&
    !showAllRoutines &&
    boundRoutines.findIndex((row) => row.id === routineFocus.id) >= 5
  ) {
    setShowAllRoutines(true);
  }
  const homeItems: MobileBotHomeItem[] = [
    {
      key: "identity",
      render: () => (
        <MobileBotWorkIdentity
          botName={botName}
          heroFace={
            props.heroFace ?? (
              <GoatBotFaceAvatar
                state="idle"
                size={96}
                emoji={props.botAvatar}
                accent={props.botAccent}
              />
            )
          }
        />
      ),
    },
    {
      key: "tabs",
      // One row that scrolls sideways, so large text does not stack the tabs; it sticks to the top.
      render: () => <MobileBotWorkTabs tabs={tabs} active={tab} onSelect={setTab} />,
    },
  ];
  if (tab === "Home") {
    homeItems.push({
      key: "status",
      render: () => (
        <MobileBotStatusCard
          environmentId={environmentId}
          member={member}
          botName={botName}
          main={props.main ?? null}
          rows={
            !enabled ? "unavailable" : threads.error ? "failed" : threads.isSuccess ? rows : null
          }
          refreshRows={threads.refresh}
          turnsWaiting={props.turnsWaiting ?? []}
          onOpenChat={props.chatBelow === false ? undefined : () => setOpen(false)}
          onOpenTask={(id) => {
            setOpen(false);
            openTaskOrThread(id);
          }}
          quietWhenReady
        />
      ),
    });
    // The Pool's primary computer (host_status.poolBrain), on the main bot's Home only, as on the desktop Bot home.
    if (poolBrain !== null) {
      homeItems.push({ key: "pool-primary", render: () => (
          <View className="mt-5">
            <Suspense fallback={null}>
              <HostPoolPrimaryCard environmentId={environmentId} />
            </Suspense>
          </View>
        ),
      });
    }
    homeItems.push({
      key: "suggested",
      render: () => (
        <MobileBotSuggested
          environmentId={environmentId}
          botId={botId}
          botName={botName}
          member={member !== null}
          routines={routines.data && !routines.error ? boundRoutines.length : null}
          onAct={{
            "pair-computer": openSettings("SettingsEnvironmentNew"),
            "new-routine": newRoutine,
            customize: member
              ? props.onEditBot
              : capabilities?.goatBotHome === true
                ? openSettings("SettingsGoatBot")
                : undefined,
          }}
        />
      ),
    });
    homeItems.push(sectionLabel("work-label", "Work", true));
    const workStart = homeItems.length;
    homeItems.push(
      ...mobileBotFollowedItems(
        environmentId,
        botId,
        capabilities?.goatBotThreadFollows === true ? threads.data?.followedThreads : undefined,
        props.onOpenThread,
      ),
    );
    if (environmentId && enabled && capabilities?.goatBotTaskLookupSearch === true)
      homeItems.push(
        message(
          "task-search",
          <MobileBotTaskSearch
            environmentId={environmentId}
            botId={botId}
            botName={botName}
            onOpenTask={openTaskFromHome}
            // Lift the field under the tabs so the results below it stay above the keyboard.
            onNeedsRoom={() =>
              scrollHome({ key: "task-search", viewPosition: 0, viewOffset: STICKY_TABS_CLEARANCE })
            }
          />,
        ),
      );
    if (goatBotTurnsOutsideList(props.turnsWaiting ?? [], rows).length > 0) {
      homeItems.push(
        message(
          "waiting",
          <Pressable
            accessibilityRole={props.chatBelow === false ? undefined : "button"}
            disabled={props.chatBelow === false}
            onPress={closeSheet}
            className="min-h-[44px] justify-center py-2"
          >
            <Text className="text-foreground">
              {goatBotWaitingInChatText(botName)}
              {props.chatBelow === false ? "." : ". Open the chat"}
            </Text>
          </Pressable>,
        ),
      );
    }
    if (enabled && threads.error) {
      homeItems.push(
        message(
          "tasks-error",
          accessDenied(threads.cause) ? (
            <Text className="text-foreground-muted">This device can't read {botName}'s work.</Text>
          ) : (
            <View>
              <Text className="text-danger-foreground">Couldn't load {botName}'s tasks.</Text>
              <Pressable
                accessibilityRole="button"
                onPress={threads.refresh}
                className="min-h-[44px] justify-center"
              >
                <Text className="text-foreground">Try again</Text>
              </Pressable>
            </View>
          ),
        ),
      );
    }
    // Known tasks stay listed through a refresh and a failed one; only a read that succeeded with
    // nothing in it says there are no tasks. Tasks the chat shows are listed from the conversation
    // even before the list loads or when it fails.
    if (!enabled) {
      homeItems.push(
        message(
          "tasks-unavailable",
          <Text className="text-foreground-muted">
            {selected?.connected !== true
              ? `${botName}'s tasks are unavailable while the computer is offline.`
              : "Tasks can't be listed from this server right now."}
          </Text>,
        ),
      );
    }
    if (enabled || (selected?.connected !== true && listData !== null)) {
      const loading = enabled && threads.data === null && !threads.error;
      if (loading)
        homeItems.push(
          message(
            "tasks-loading",
            <View accessible accessibilityLabel="Loading tasks…" className="gap-3 py-3">
              {[0, 1, 2].map((index) => (
                <View key={index} className="h-8 rounded bg-subtle-strong" />
              ))}
            </View>,
          ),
        );
      if (listData !== null || (props.chatTasks ?? []).length > 0) {
        homeItems.push(
          ...mobileBotTaskListItems({
            gt,
            botName,
            chips,
            ticking: open && (props.seen ?? props.visible) && peekEntry === null,
            work: environmentId
              ? botHomeWork(homeRows, children.data?.groups ?? [], environmentId, homeRemote, chips)
              : { running: [], waiting: [], finished: [] },
            showAllFinished,
            ...history.snoozeList,
            showSnoozed,
            onToggleSnoozed: () => setShowSnoozed((value) => !value),
            onToggleFinished: () => setShowAllFinished((value) => !value),
            expanded: new Set(expanded),
            onToggleExpanded: toggleExpanded,
            details: (id) => {
              if (!detailWork) return [];
              const entry = [...detailWork.inProgress, ...detailWork.done].find(
                (item) => item.row.task.taskId === id,
              );
              return entry
                ? mobileBotWorkDetails({
                    entry,
                    rows: homeRows,
                    openable: enabled,
                    supported: enabled && capabilities?.goatBotChildWork === true,
                    error: expandedChildren.error,
                    pending: expandedChildren.isPending,
                    groupChildren:
                      expandedData?.groups.find((group) => group.taskId === id)?.children.length ??
                      null,
                    currentLinks: current.linksFor(id),
                    openThread: (thread) => {
                      closeSheet();
                      props.onOpenThread(thread);
                    },
                  })
                : [];
            },
            // Offline rows stay listed, but nothing can be opened or changed until it reconnects.
            canUpdate: actions.canUpdate,
            openable: enabled,
            rows: homeRows,
            chatTasks: props.chatTasks ?? [],
            history: props.taskId
              ? undefined
              : {
                  supported: history.supported,
                  currentTaskIds: history.currentTaskIds,
                  launchesTruncated: history.launchesTruncated,
                  currentEligible: current.eligible,
                  hasMore: history.hasMore,
                  loading: history.loading,
                  incomplete: history.incomplete,
                  failed: history.failed,
                  onLoadMore: () => void history.loadMore(),
                },
            onPeekTask: (id) => {
              setReturnKey(null);
              setPeekTaskId(id);
            },
            onOpenTask: openTaskFromHome,
            onOpenThread: (thread) => {
              closeSheet();
              props.onOpenThread(thread);
            },
            onUpdate: (input) => void actions.update(input),
            failed: threads.error !== null && threads.error !== undefined,
          }),
        );
      }
    }
    homeItems.splice(
      workStart,
      homeItems.length - workStart,
      ...carded(homeItems.slice(workStart)),
    );
    // The routines entry follows its section label, at the next two places in the list.
    const routinesItem: MobileBotHomeItem = {
      key: "routines",
      render: () => (
        <MobileBotRoutines
          environmentId={environmentId}
          connected={selected?.connected === true}
          // The bot this home shows: a member's own conversation, not the main bot's.
          botThreadId={routineThreadId}
          botName={botName}
          tasks={routines.data?.tasks ?? null}
          error={Boolean(routines.error)}
          onRetry={routines.refresh}
          showAll={showAllRoutines}
          onShowAllChange={setShowAllRoutines}
          focusRoutineId={routineFocus?.id ?? null}
          onFocusedRowLayout={(y) => {
            if (routineFocus !== null) routineLanded.current = routineFocus.seq;
            setRoutineFocus(null);
            scrollHome({
              key: "routines",
              viewPosition: 0,
              viewOffset: STICKY_TABS_CLEARANCE - y,
            });
          }}
          onNewRoutine={newRoutine}
          checkInDraft={checkInDraft}
          onCheckInDraftChange={updateCheckIn}
        />
      ),
    };
    homeItems.push(
      sectionLabel(
        "routines-label",
        "Routines",
        false,
        newRoutine ? <MobileBotActionChip icon="repeat" label="New routine" onPress={newRoutine} /> : null,
      ),
      ...carded([routinesItem]),
    );
    homeItems.push(
      ...mobileBotComputerItems({
        environmentId,
        connected: selected?.connected === true,
        botId: member?.botId ?? null,
        botName,
        workKey: `${workKey}#${props.workRevision ?? ""}`,
        onManage: openSettings("SettingsEnvironments"),
        onPair: openSettings("SettingsEnvironmentNew"),
      }),
    );
    homeItems.push(...mobileBotChannelItems({ environmentId, onOpenChannels: openSettings("SettingsChannels") }));
  } else {
    homeItems.push(
      ...mobileBotLibraryItems({
        environmentId,
        connected: selected?.connected === true,
        active: open,
        botName,
        member,
        capabilities,
        onDraft: props.onDraft
          ? (text) => {
              const taken = props.onDraft?.(text) === true;
              if (taken) closeSheet();
              return taken;
            }
          : undefined,
        refreshKey: props.notesRefreshKey,
        wordings,
        onWordingChange: setWording,
      }),
    );
  }
  const routinesIndex = homeItems.findIndex((item) => item.key === "routines");
  // oxlint-disable-next-line goat/react-effect-budget -- Discard retries when a parent closes the sheet.
  useEffect(() => {
    if (open) return;
    lastScroll.current = null;
    scrollRetry.current = null;
  }, [open, lastScroll, scrollRetry]);
  // oxlint-disable-next-line goat/react-effect-budget -- Return to a newly revealed task after the list has mounted it.
  useEffect(() => {
    if (returnKey === null || !open) return;
    scrollHome({ key: returnKey, viewPosition: 0, viewOffset: STICKY_TABS_CLEARANCE });
    // oxlint-disable-next-line react/set-state-in-effect -- Consume this one-shot scroll after the list has mounted the revealed row.
    setReturnKey(null);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- The request, not list rebuilds, initiates this scroll.
  }, [returnKey, open]);
  // oxlint-disable-next-line goat/react-effect-budget -- Bring the routines entry into the virtualized list so a focused routine's row mounts and can refine the scroll.
  useEffect(() => {
    if (routineFocus === null || routinesIndex < 0) return;
    if (routineLanded.current === routineFocus.seq) return;
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- The focus and target index drive the landing, not list rebuilds.
    scrollHome({ key: "routines", viewPosition: 0, viewOffset: STICKY_TABS_CLEARANCE });
  }, [
    routineFocus,
    routinesIndex,
    listRef,
    routineLanded,
    lastScroll,
    scrollRetry,
    scrollAttempts,
  ]);
  return (
    <>
      {props.taskId ? (
        <MobileTaskHeader
          task={task}
          rows={rows}
          chips={chips}
          screen={actions}
          environments={home.environments}
          title={props.taskTitle ?? props.taskCardInfo?.title ?? null}
          botName={botName}
          environmentId={environmentId ?? null}
          enabled={enabled}
          canRetry={capabilities?.goatBotTaskRetry === true}
          older={older}
          loading={threads.data === null}
          failed={threads.error !== null}
          childError={children.error !== null}
          onRetryRead={threads.refresh}
          onOpenThread={props.onOpenThread}
          onOpenHome={() => setOlderHome("open")}
          taskCard={props.taskCard}
          card={props.taskCardInfo ?? null}
        />
      ) : props.sheetOnly ? null : Platform.OS === "android" ? (
        <MobileBotHomeChip
          botName={botName}
          face={props.chipFace}
          trailing={props.chipTrailing}
          onOpen={() => setOpen(true)}
          onBack={props.onBack}
        />
      ) : null}
      {actions.approvalTask && renderTaskApprovals?.(actions.approvalTask)}
      {olderHome ? (
        <MobileBotWork
          {...props}
          taskId={undefined}
          taskCard={undefined}
          sheetOnly
          chatBelow={false}
          onDraft={undefined}
          onEditBot={undefined}
          focus={null}
          open={olderHome === "open"}
          // iOS reports the sheet's dismissal before it goes; Android reports none.
          onOpenChange={(next) => {
            if (!next) setOlderHome(Platform.OS === "android" ? null : "closing");
          }}
          onDismissed={() => {
            setOlderHome(null);
            afterOlderHome.gone();
          }}
          onOpenTask={(id, title) => {
            if (id !== props.taskId) afterOlderHome.hold(() => openTaskOrThread(id, title));
          }}
          onOpenThread={(thread) => afterOlderHome.hold(() => props.onOpenThread(thread))}
        />
      ) : null}
      <Modal
        visible={open}
        statusBarTranslucent
        navigationBarTranslucent
        animationType={reduceMotion ? "none" : "slide"}
        presentationStyle="pageSheet"
        allowSwipeDismissal
        onDismiss={props.onDismissed}
        // iOS calls this when the sheet is swiped away; Android when back leaves a peek first.
        onRequestClose={Platform.OS === "android" ? goBack : closeSheet}
      >
        <MobileSheetSafeArea>
          <View className="flex-1 bg-screen px-4 pt-4">
          <View className="flex-row items-center justify-between">
            <Pressable
              accessibilityRole="button"
              onPress={closeSheet}
              className="min-h-[44px] self-start justify-center px-2"
            >
              <Text className="text-foreground">Close</Text>
            </Pressable>
            {props.onEditBot ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Edit bot"
                onPress={props.onEditBot}
                className="min-h-[44px] min-w-[44px] items-center justify-center"
              >
                <SymbolView name="pencil" size={18} tintColorClassName="accent-icon-muted" />
              </Pressable>
            ) : null}
          </View>
          {/* The status card scrolls away and the tab row sticks, so large text still leaves
              room for the list. */}
          {/* The keyboard insets the list, so a note's wording field and its buttons can scroll
              above it, and a tap on a button lands while the keyboard is up. */}
          {/* A peek covers Home without unmounting it, so Back returns to the same place. */}
          <FlatList
            ref={listRef}
            testID="goat-bot-home-scroll"
            data={homeItems}
            keyExtractor={(item) => item.key}
            renderItem={({ item }) =>
              item.card ? (
                <View
                  className={`min-h-[44px] justify-center border-border bg-grouped-card px-3 ${item.card === "first" || item.card === "only" ? "rounded-t-2xl" : ""} ${item.card === "last" || item.card === "only" ? "rounded-b-2xl" : ""}`}
                  style={{
                    borderLeftWidth: StyleSheet.hairlineWidth,
                    borderRightWidth: StyleSheet.hairlineWidth,
                    borderTopWidth: StyleSheet.hairlineWidth,
                    borderBottomWidth:
                      item.card === "last" || item.card === "only" ? StyleSheet.hairlineWidth : 0,
                  }}
                >
                  {item.render()}
                </View>
              ) : (
                <>{item.render()}</>
              )
            }
            // A routine row far down Home may not be measured yet: land near it, then try again.
            onScrollToIndexFailed={(info) => {
              const scroll = lastScroll.current;
              const current =
                scroll !== null &&
                homeItems.findIndex((item) => item.key === scroll.key) === info.index;
              const retry = current && scrollAttempts.current < SCROLL_RETRIES;
              if (retry) scrollAttempts.current += 1;
              scrollRetry.current = retry ? scroll : null;
              if (current)
                listRef.current?.scrollToOffset({ offset: info.averageItemLength * info.index });
            }}
            onContentSizeChange={() => {
              const retry = scrollRetry.current;
              if (retry === null) return;
              scrollRetry.current = null;
              attemptScroll(retry);
            }}
            stickyHeaderIndices={[1]}
            contentContainerStyle={{ paddingBottom: bottomInset }}
            initialNumToRender={12}
            windowSize={7}
            automaticallyAdjustKeyboardInsets
            keyboardShouldPersistTaps="handled"
            pointerEvents={peekEntry ? "none" : "auto"}
            accessibilityElementsHidden={peekEntry !== null}
            importantForAccessibility={peekEntry ? "no-hide-descendants" : "auto"}
          />
          {peekEntry ? (
            <View
              className={
                Platform.OS === "android"
                  ? "absolute inset-0 bg-screen px-4 pt-4"
                  : "absolute inset-0 bg-screen px-4 pt-14"
              }
            >
              <MobileBotPeek
                key={peekEntry.row.task.taskId}
                entry={peekEntry}
                chips={chips}
                rows={homeRows}
                connected={selected?.connected === true}
                machineLabel={selected?.label ?? botName}
                onBack={leavePeek}
                onOpenThread={(thread) => {
                  closeSheet();
                  props.onOpenThread(thread);
                }}
                onOpenTask={(id) => {
                  closeSheet();
                  openTaskOrThread(id, peekEntry.row.task.title);
                }}
              />
            </View>
          ) : null}
          </View>
        </MobileSheetSafeArea>
      </Modal>
    </>
  );
}
