import { mobileBotFollowedItems, sectionLabel } from "./MobileBotFollowedThread";
import {
  accessDenied,
  botHomeWork,
  withoutSnoozedBotTasks,
  goatBotTurnsOutsideList,
  goatBotTaskOwnThread,
  groupBotWork,
  type GoatBotAccent,
  type GoatBotTaskCard,
  type GoatBotWaitingTurn,
} from "@goat2/client-runtime/goatBot";
import { botRoutineRows } from "@goat2/client-runtime/scheduledTasks";
import type { BotProfile, EnvironmentId, ThreadId } from "@goat2/contracts";
import { BotId, CHANNEL_LIST_CHILD_WORK_MAX_TASKS, ChannelTaskId } from "@goat2/contracts";
import { lazy, Suspense, useEffect, useRef, useState, type ReactNode } from "react";
import { useReduceMotionEnabled } from "../../lib/appState";
import { Platform, Pressable, Text, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import type { LegendListRef } from "@legendapp/list/react-native";
import { channelEnvironment } from "../../state/channels";
import { useEnvironments } from "../../state/environments";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { mobileBotHomeListShown, pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { MobileBotStatusCard } from "./MobileBotStatusCard";
import { useMobilePoolBrain } from "./pool/mobilePoolState";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";
import { SafeAreaProvider, SafeAreaView } from "react-native-safe-area-context";
import { mobileBotChannelItems } from "./mobileBotChannelItems";
import { mobileBotComputerItems } from "./mobileBotComputerItems";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import { mobileBotLibraryItems } from "./mobileBotLibraryItems";
import { MobileBotSuggested } from "./MobileBotSuggested";
import type { MobileBotSettingsPage } from "./mobileBotSuggestions";
import type { MobileNoteWording, MobileNoteWordings } from "./mobileNoteWordings";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";
import { useMobileHomeTaskReads } from "./useMobileAcknowledgeTaskRead";
import {
  type MobileBotHomeItem,
  isMobileWorkRowCollapsed,
  carded,
} from "./MobileBotTaskList";
import { message, MobileBotWorkIdentity } from "./mobileBotHomeItems";
import { MobileBotSectionAction, MobileBotSheetHeader } from "./mobileBotHomeControls";
import { choreWorker, MobileGeneralWorkTimeline } from "./MobileGeneralWorkTimeline";
import { MobileBotPeek } from "./MobileBotPeek";
import { mobileBotTaskSectionItems } from "./mobileBotTaskSection";
import { MobileBoardHandoff } from "../board";
import { useMobileHomeCurrentWork } from "./useMobileHomeCurrentWork";
import { type GoatBotKeptWork, useWorkScope, useKeptChildren, useKeptWork, useWorkRefused } from "./useKeptWhileOffline";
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
import type { MobileBotHomeFocus } from "./useGoatBotEventTargets";
import { NO_TASK_CHIPS, type MobileTaskChips } from "./mobileBotTaskStatus";
import { MobileBotHomeList } from "./MobileBotHomeList";
import { createMobileBotHomeScroll, type MobileBotHomeScrollTarget } from "./mobileBotHomeScroll";

// Room left above an entry the list scrolls to; the header sits outside the list, so nothing sticks.
const SCROLL_TARGET_CLEARANCE = 8;
const NO_WORDINGS: MobileNoteWordings = new Map();
import {
  MOBILE_CHECK_IN_DRAFT,
  type MobileCheckInDraft,
  type MobileCheckInDraftUpdate,
} from "./mobileCheckInDraft";

// The Pool card loads only on a host that sends host_status.poolBrain (the Pool on); with the Pool off Home never pulls it in.
const HostPoolPrimaryCard = lazy(() => import("./pool/PoolPrimaryCard").then((m) => ({ default: m.HostPoolPrimaryCard })));

export function MobileBotWork(props: {
  readonly taskId?: ChannelTaskId;
  readonly taskCard?: ReactNode;
  /** The bot's face for the header chip Android draws above the chat. */
  readonly chipFace?: ReactNode;
  /** Android: trailing actions after the chat's header chip (Reopen closed chat, Find in chat). */
  readonly chipTrailing?: ReactNode;
  /** Back action for Android's custom top bar when the screen can pop. */
  readonly onBack?: (() => void) | undefined;
  /** Android: starts a new chat tab beside the bot name chip in the single top header line. */
  readonly onNewChat?: (() => void) | undefined;
  readonly newChatDisabled?: boolean | undefined;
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
  const gt = useSafeGT();
  const selected = pickMobileGoatBotHomeEnvironment(home.environments, home.botRef, home.pickedEnvironmentId);
  const environmentId = selected?.environmentId ?? null;
  const { presentationById } = useEnvironments();
  const capabilities = environmentId
    ? presentationById.get(environmentId)?.serverConfig?.environment.capabilities
    : undefined;
  const member = props.member ?? null;
  const poolBrain = useMobilePoolBrain(member === null ? environmentId : null);
  const supported = mobileBotHomeListShown({
    connected: selected?.connected === true,
    capabilities,
    member: member !== null,
  });
  const botName = props.botName ?? member?.name ?? gt("GOAT Bot");
  const threads = useEnvironmentQuery(
    environmentId && supported && !selected?.refused
      ? channelEnvironment.listBotThreads({
          environmentId,
          input: member === null ? {} : { botId: member.botId },
        })
      : null,
  );
  const threadScope = JSON.stringify([environmentId, member?.threadId ?? home.botRef?.threadId]);
  const workScope = useWorkScope(environmentId, member?.botId ?? null);
  const refused = useWorkRefused(workScope, threads, selected?.refused === true);
  const enabled = supported && !refused;
  const offline = selected?.connected !== true;
  const awaitingConfig = !offline && capabilities === undefined;
  const keep = !refused && (offline || awaitingConfig);
  const chatTasks = refused ? undefined : props.chatTasks;
  const listData = useKeptWork(
    refused ? null : threads.data, workScope, keep, refused ? null : props.chatWork,
    enabled && threads.isPending,
  );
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
    scope: JSON.stringify([workScope, workOwner, sheet.generation]),
    refused,
    owner: workOwner,
    fallbackTasks: chatTasks,
  });
  useMobileHistoryAnnouncements(open && !props.taskId ? history : null);
  // Home lists older work with the current list; a task's own screen reads the current list only.
  const { snoozed } = history.snoozeList;
  const homeRows = props.taskId ? rows : withoutSnoozedBotTasks(history.rows, snoozed);
  const [showSnoozed, setShowSnoozed] = useState(false);
  const homeRemote = props.taskId ? (listData?.remoteWork ?? []) : history.remoteWork;
  const [olderHome, setOlderHome] = useState<"open" | "closing" | null>(null);
  const afterOlderHome = useAfterSheetGone(props.visible, Platform.OS !== "android", workOwner);
  const afterHome = useAfterSheetGone(props.visible, Platform.OS !== "android", JSON.stringify([workOwner, sheet.generation]));
  // The task this sheet peeks at; its child work loads like a task screen's.
  const [peekTaskId, setPeekTaskId] = useState<ChannelTaskId | null>(null);
  const [board, setBoard] = useState<{ owner: string; generation: number; worker: { environmentId: EnvironmentId; threadId: ThreadId } } | null>(null);
  const boardPane = open && board?.owner === workOwner && board.generation === sheet.generation ? board : null;
  if (board && !boardPane) setBoard(null);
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
  const childData = useKeptChildren(children, JSON.stringify([workScope, childTaskId]), keep, refused);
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
  const resetSheet = () => {
    setReturnKey(null);
    setPeekTaskId(null);
    setBoard(null);
    setTaskFocus(null);
  };
  // Push stack routes only after the iOS Modal has finished dismissing (onDismiss), matching
  // Edit/Settings and olderHome so UIKit never collides modal dismissal with a stack push.
  const openAfterHome = (go: () => void) => {
    if (!open) return go();
    afterHome.hold(go);
    resetSheet();
    setOpen(false);
  };
  const openTaskFromHome = (id: ChannelTaskId, title?: string) => openAfterHome(() => openTaskOrThread(id, title));
  const openThreadFromHome = (thread: { readonly environmentId: EnvironmentId; readonly id: ThreadId }) => openAfterHome(() => props.onOpenThread(thread));
  // What the work list says about each task and thread; the machines follow its changes.
  const workKey = rows
    .map((row) =>
      row.kind === "task"
        ? `${row.task.taskId}:${row.task.status}:${row.lastActivityAt}`
        : `${row.threadId}:${row.state}`,
    )
    .join("|");
  const homeTab = gt("Home", { $context: "botHome.tab" });
  const libraryTab = gt("Library");
  const [tab, setTab] = useState<"Home" | "Library">("Home");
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
  const listRef = useRef<LegendListRef>(null);
  // A scroll to an entry the list has not measured lands near it and is aimed again as it measures.
  const [homeScroll] = useState(createMobileBotHomeScroll);
  const [returnKey, setReturnKey] = useState<string | null>(null);
  if (!open && (returnKey !== null || taskFocus !== null)) {
    if (returnKey !== null) setReturnKey(null);
    if (taskFocus !== null) setTaskFocus(null);
  }
  const scrollHome = (scroll: MobileBotHomeScrollTarget) =>
    homeScroll.scrollTo(() => listRef.current, scroll);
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
  const expandedData = useKeptChildren(expandedChildren, JSON.stringify([workScope, expanded]), keep, refused);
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
    afterHome.cancel();
    resetSheet();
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
  // oxlint-disable-next-line goat/react-effect-budget -- Navigate to a task screen once the list a focused task waited on arrives without it.
  useEffect(() => {
    if (leaveFor === null || leftFor.current === leaveFor.seq) return;
    leftFor.current = leaveFor.seq;
    openTaskFromHome(leaveFor.id);
  }, [leaveFor, openTaskFromHome]);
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
    if (boardPane) setBoard(null);
    else if (peekTaskId !== null) leavePeek();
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
          onOpenChat={props.chatBelow === false ? undefined : closeSheet}
          onOpenTask={(id) => openTaskFromHome(id)}
          quietWhenReady
        />
      ),
    });
    // The Pool's primary computer (host_status.poolBrain), on the main bot's Home only, as on the desktop Bot home.
    if (poolBrain !== null) {
      homeItems.push({ key: "pool-primary", render: () => (
          <Suspense fallback={null}>
            <HostPoolPrimaryCard environmentId={environmentId} />
          </Suspense>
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
    homeItems.push(sectionLabel("work-label", gt("Work", { $context: "botHome.workHeading" })));
    const workStart = homeItems.length;
    homeItems.push(
      ...mobileBotFollowedItems(
        environmentId,
        botId,
        capabilities?.goatBotThreadFollows === true ? threads.data?.followedThreads : undefined,
        openThreadFromHome,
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
              scrollHome({ key: "task-search", viewPosition: 0, viewOffset: SCROLL_TARGET_CLEARANCE })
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
              {props.chatBelow === false
                ? gt("{botName} is waiting for your answer in the chat.", { botName })
                : gt("{botName} is waiting for your answer in the chat. Open the chat", { botName })}
            </Text>
          </Pressable>,
        ),
      );
    }
    if (supported && threads.error) {
      homeItems.push(
        message(
          "tasks-error",
          accessDenied(threads.cause) ? (
            <Text className="text-foreground-muted">
              {gt("This device can't read {botName}'s work.", { botName })}
            </Text>
          ) : (
            <View>
              <Text className="text-danger-foreground">
                {gt("Couldn't load {botName}'s tasks.", { botName })}
              </Text>
              <Pressable
                accessibilityRole="button"
                onPress={threads.refresh}
                className="min-h-[44px] justify-center"
              >
                <Text className="text-foreground">{gt("Try again")}</Text>
              </Pressable>
            </View>
          ),
        ),
      );
    }
    // Known tasks stay listed through a refresh and a failed one; only a read that succeeded with
    // nothing in it says there are no tasks. Tasks the chat shows are listed from the conversation
    // even before the list loads or when it fails.
    if (!enabled && !awaitingConfig && !refused) {
      homeItems.push(
        message(
          "tasks-unavailable",
          <Text className="text-foreground-muted">
            {selected?.connected !== true
              ? gt("{botName}'s tasks are unavailable while the computer is offline.", { botName })
              : gt("Tasks can't be listed from this server right now.")}
          </Text>,
        ),
      );
    }
    if (enabled || keep && (listData !== null || awaitingConfig)) {
        homeItems.push(
          ...mobileBotTaskSectionItems({
            loading: listData === null && !threads.error, showList: listData !== null || (chatTasks ?? []).length > 0,
            gt,
            botName,
            chips,
            ticking: open && (props.seen ?? props.visible) && peekEntry === null,
            work: environmentId
              ? botHomeWork(homeRows, childData?.groups ?? [], environmentId, homeRemote, chips)
              : { running: [], waiting: [], finished: [] },
            showAllFinished,
            ...history.snoozeList,
            showSnoozed,
            onToggleSnoozed: () => setShowSnoozed((value) => !value),
            onToggleFinished: () => setShowAllFinished((value) => !value),
            expanded: new Set(expanded),
            onToggleExpanded: toggleExpanded,
            detailWork, detailRows: homeRows, detailOpenable: enabled,
            detailSupported: enabled && capabilities?.goatBotChildWork === true,
            detailError: expandedChildren.error, detailPending: expandedChildren.isPending,
            detailGroups: expandedData?.groups ?? [], detailLinks: current.linksFor,
            detailOpenThread: openThreadFromHome,
            // Offline rows stay listed, but nothing can be opened or changed until it reconnects.
            canUpdate: actions.canUpdate,
            openable: enabled,
            rows: homeRows,
            chatTasks: chatTasks ?? [],
            history: props.taskId ? undefined : { supported: history.supported,
              currentTaskIds: history.currentTaskIds, launchesTruncated: history.launchesTruncated,
              currentEligible: current.eligible, hasMore: history.hasMore, loading: history.loading,
              incomplete: history.incomplete, failed: history.failed, onLoadMore: () => void history.loadMore() },
            onPeekTask: (id) => { setReturnKey(null); setPeekTaskId(id); },
            onOpenBoard: routineThreadId ? ({ worker }) => setBoard({ owner: workOwner, generation: sheet.generation, worker }) : undefined,
            onOpenTask: openTaskFromHome,
            onOpenThread: openThreadFromHome,
            onUpdate: (input) => void actions.update(input),
            failed: threads.error !== null && threads.error !== undefined,
          }),
        );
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
              viewOffset: SCROLL_TARGET_CLEARANCE - y,
            });
          }}
          onNewRoutine={newRoutine}
          checkInDraft={checkInDraft}
          onCheckInDraftChange={updateCheckIn}
          onOpenSettings={
            props.onOpenSettings
              ? (page) => {
                  props.onOpenSettings?.(page);
                  closeSheet();
                }
              : undefined
          }
        />
      ),
    };
    homeItems.push(
      sectionLabel(
        "routines-label",
        gt("Routines"),
        // Drafting a routine request in the chat works on every host, so the action follows the chat alone.
        newRoutine ? <MobileBotSectionAction icon="repeat" label={gt("New routine")} onPress={newRoutine} /> : null,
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
      }, gt),
    );
    homeItems.push(...mobileBotChannelItems({ environmentId, onOpenChannels: openSettings("SettingsChannels") }, gt));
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
      }, gt),
    );
  }
  const routinesIndex = homeItems.findIndex((item) => item.key === "routines");
  // oxlint-disable-next-line goat/react-effect-budget -- Discard a scroll in flight when a parent closes the sheet or it unmounts.
  useEffect(() => {
    if (!open) return;
    return homeScroll.cancel;
  }, [open, homeScroll]);
  // oxlint-disable-next-line goat/react-effect-budget -- Return to a newly revealed task after the list has mounted it.
  useEffect(() => {
    if (returnKey === null || !open) return;
    scrollHome({ key: returnKey, viewPosition: 0, viewOffset: SCROLL_TARGET_CLEARANCE });
    // oxlint-disable-next-line react/set-state-in-effect -- Consume this one-shot scroll after the list has mounted the revealed row.
    setReturnKey(null);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- The request, not list rebuilds, initiates this scroll.
  }, [returnKey, open]);
  // oxlint-disable-next-line goat/react-effect-budget -- Bring the routines entry into the virtualized list so a focused routine's row mounts and can refine the scroll.
  useEffect(() => {
    if (routineFocus === null || routinesIndex < 0) return;
    if (routineLanded.current === routineFocus.seq) return;
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- The focus and target index drive the landing, not list rebuilds.
    scrollHome({ key: "routines", viewPosition: 0, viewOffset: SCROLL_TARGET_CLEARANCE });
  }, [routineFocus, routinesIndex, listRef, routineLanded, homeScroll]);
  const peekWorker = choreWorker(peekEntry, homeRows);
  const listed = task ?? (actions.lookup.state === "known" ? actions.lookup.task : null);
  const worker = choreWorker(listed, task ? rows : actions.lookup.state === "known" ? actions.lookup.result.codingRows : []);
  const [dismissed, setDismissed] = useState<ChannelTaskId | null>(null);
  const [directPhase, setDirectPhase] = useState<{ taskId: ChannelTaskId; state: "closing" | "closed" } | null>(null);
  const direct = Boolean(props.taskId && props.taskId !== dismissed && listed && worker && !threads.error && !children.error && !actions.approvalTask);
  if (directPhase !== null && (!props.visible || !direct || directPhase.taskId !== props.taskId)) setDirectPhase(null);
  const activeDirectPhase = directPhase !== null && directPhase.taskId === props.taskId ? directPhase.state : "open";
  const afterDirect = useAfterSheetGone(props.visible, Platform.OS !== "android", JSON.stringify([workOwner, props.taskId ?? null, direct]));
  const deferDirect = (go: () => void) => {
    if (Platform.OS !== "android" && direct && props.visible && props.taskId) {
      afterDirect.hold(go);
      setDirectPhase({ taskId: props.taskId, state: "closing" });
    } else go();
  };
  const leaveTask = () => {
    if (activeDirectPhase !== "open") return;
    if (props.onBack) deferDirect(props.onBack);
    else setDismissed(props.taskId ?? null);
  };
  const openDirectDetails = () => {
    if (activeDirectPhase !== "open" || !worker) return;
    deferDirect(() => props.onOpenThread({ environmentId: worker.environmentId, id: worker.threadId }));
  };
  const generalProps = {
    chips, visible: props.visible, connected: selected?.connected === true,
    canUpdate: actions.canUpdate, update: actions.update,
  };
  return (
    <>
      {direct && activeDirectPhase !== "closed" && listed && worker ? (
        <AdaptiveSheetContainer
          kind="document"
          className="flex-1 bg-screen"
          visible={props.visible && activeDirectPhase === "open"}
          statusBarTranslucent
          navigationBarTranslucent
          animationType="none"
          onDismiss={() => {
            if (props.taskId) setDirectPhase({ taskId: props.taskId, state: "closed" });
            afterDirect.gone();
          }}
          onRequestClose={leaveTask}
        >
          <MobileBotWorkSafeArea>
            <View className="flex-1 px-4">
              <MobileGeneralWorkTimeline
                key={listed.row.task.taskId}
                {...generalProps}
                visible={props.visible && activeDirectPhase === "open"}
                entry={listed}
                worker={worker}
                onBack={leaveTask}
                onDetails={openDirectDetails}
              />
            </View>
          </MobileBotWorkSafeArea>
        </AdaptiveSheetContainer>
      ) : props.taskId ? (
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
          onNewChat={props.onNewChat}
          newChatDisabled={props.newChatDisabled}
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
      <AdaptiveSheetContainer
        kind="document"
        className="flex-1 bg-screen"
        visible={open}
        statusBarTranslucent
        navigationBarTranslucent
        animationType={reduceMotion ? "none" : "slide"}
        presentationStyle="pageSheet"
        allowSwipeDismissal
        onDismiss={props.taskId && !props.sheetOnly ? props.onDismissed : () => { afterHome.gone(); props.onDismissed?.(); }}
        // iOS calls this when the sheet is swiped away; Android when back leaves a peek first.
        onRequestClose={Platform.OS === "android" ? goBack : closeSheet}
      >
        <MobileBotWorkSafeArea>
          <View className="flex-1 bg-screen px-4 pt-2">
          {/* One compact header row above the list: Close, the Home / Library control, Edit. */}
          <MobileBotSheetHeader
            tabs={[
              { value: "Home", label: homeTab },
              { value: "Library", label: libraryTab },
            ]}
            active={tab}
            onSelect={setTab}
            onClose={closeSheet}
            onEdit={props.onEditBot}
            covered={peekEntry !== null || boardPane !== null}
          />
          <MobileBotHomeList
            ref={listRef}
            items={homeItems}
            bottomInset={24}
            covered={peekEntry !== null || boardPane !== null}
            // A drag takes over from a scroll still being aimed.
            onScrollBeginDrag={homeScroll.cancel}
          />
          {boardPane && environmentId && routineThreadId ? (
            <View className="absolute inset-0 bg-screen px-4 pt-4">
              <MobileBoardHandoff environmentId={environmentId} boardThreadId={routineThreadId} boardTitle={botName} threadId={boardPane.worker.threadId} canOperate={actions.canUpdate} onBack={() => setBoard(null)} onOpenThread={openThreadFromHome} />
            </View>
          ) : null}
          {peekEntry ? (
            <View className="absolute inset-0 bg-screen px-4 pt-4">
              {peekWorker ? (
                <MobileGeneralWorkTimeline
                  key={peekEntry.row.task.taskId}
                  {...generalProps}
                  visible={open && props.visible}
                  entry={peekEntry}
                  worker={peekWorker}
                  onBack={leavePeek}
                  onDetails={() => openThreadFromHome({ environmentId: peekWorker.environmentId, id: peekWorker.threadId })}
                />
              ) : <MobileBotPeek
                key={peekEntry.row.task.taskId}
                entry={peekEntry}
                chips={chips}
                rows={homeRows}
                connected={selected?.connected === true}
                machineLabel={selected?.label ?? botName}
                onBack={leavePeek}
                onOpenThread={openThreadFromHome}
                onOpenTask={(id) => openTaskFromHome(id, peekEntry.row.task.title)}
              />}
            </View>
          ) : null}
          </View>
        </MobileBotWorkSafeArea>
      </AdaptiveSheetContainer>
    </>
  );
}

// The launching screen may have consumed either inset. Measure the modal itself
// whether it fills the window or appears as a page sheet.
function MobileBotWorkSafeArea(props: { readonly children: ReactNode }) {
  if (Platform.OS === "android") return <MobileSheetSafeArea>{props.children}</MobileSheetSafeArea>;
  return (
    <SafeAreaProvider style={{ flex: 1 }}>
      <View className="flex-1 bg-screen">
        <SafeAreaView style={{ flex: 1 }}>{props.children}</SafeAreaView>
      </View>
    </SafeAreaProvider>
  );
}
