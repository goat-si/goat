// The bot inspector, the right panel of a bot chat: centered hero face + name, a centered 3-way segmented pill
// ([ Activity | Library | ⚙ ]), and clean grouped rounded cards. Activity stacks Tasks, Routines, Computers, and a
// quiet bottom collapsible Suggested section (collapsed by default), with a footer for the primary computer and App Connections entry. Library lists the chat's files and mounts only
// while its tab is open (D6). Settings renders inline Identity and Configuration cards wired to each bot flow.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../../i18n/groups/botFace.ts";
import "../../i18n/groups/bot.ts";
import "../../i18n/groups/botChatTools.ts";
import { lazy, Suspense, useEffect, useId, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from "react";
import type { InspectorTab, TaskRowMenu } from "../../feature-sdk/slots.ts";
import { useClient, useHostContext, useHostSelector, useThread } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { cardsSettled, workerThreads, type BotRowData } from "../../host/store.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import { useLocalMachineName, useLocalNodeId } from "../../fleet/fleetSnapshot.ts";
import { localDuration } from "../../lib/format.ts";
import * as P from "../../paper/parts.tsx";
import {
  ChannelChromeIcon,
  ChevronRightIcon,
  ComputerChromeIcon,
  EditChromeIcon,
  MemoryBookIcon,
  RoutineSparkIcon,
  SlackBadgeIcon,
  SlackLogo,
} from "../../bot-home/BotChromeChips.tsx";
import { DownloadIcon } from "../../components/solar";
import { BotActivityBuckets } from "./BotActivityBuckets.tsx";
import { CacheKeepWarmRow } from "./CacheKeepWarmRow.tsx";
import { botActivityCounts, filterBotActivity, liveBotWorkRows, type BotActivityBucket } from "../../bot-home/botActivity.ts";
import { useWebT } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { BotLibrary } from "./BotLibrary.tsx";
import { BotOverviewBody } from "./BotOverviewBody.tsx";
import { HostBotOverviewComputers } from "./BotOverviewComputers.tsx";
const LazyHostPoolPrimaryCard = lazy(() => import("./PoolPrimaryCard.tsx"));
const LazyProactiveInspectorSection = lazy(() => import("./ProactiveInspectorSection.tsx"));
const LazyHostActiveWaitsPanel = lazy(() => import("./ActiveWaitsPanel.tsx"));
import { HostBotOverviewRoutines } from "./BotOverviewRoutines.tsx";
import { BotOverviewTasks } from "./BotOverviewTasks.tsx";
import { useBoardHandoffs } from "./boardHandoffs.ts";
import { suggestions, type SuggestionId } from "./botSuggestions.ts";
import { useChannelsHubState, useSlackHubState } from "./connectStatus.ts";
import { displayBotPurpose, fillCopy } from "../../bot-home/copy.ts";
import { Face } from "../../bot-home/Face.tsx";
import { BotFacePicker } from "../../bot-home/BotFacePicker.tsx";
import { useFaceEditorDismiss } from "./faceEditorDismiss.ts";
import { openMediaStudio } from "../../media-gen/studio.ts";
import { faceFromId } from "@goat2/bot-face";
import type { BotFace } from "@goat2/contracts-rs";
import { confirmClearSession } from "../../threads/clearSessionConfirm.ts";
import { ResetBotMemoryDialog } from "../../settings/bot/ResetBotMemoryDialog.tsx";
import { useBotSidebarCopy, type BotSidebarCopy } from "../../bot-home/sidebarCopy.ts";
import { taskListState } from "../../bot-home/taskListState.ts";
import "../../bot-home/botHome.css";
import { HintTooltip } from "../../HintTooltip.tsx";
import { useStableCallback } from "../../hooks/useStableCallback.ts";

const TAB_ORDER: readonly InspectorTab[] = ["activity", "library", "settings"];

export interface BotInspectorProps {
  readonly bot: BotRowData;
  readonly scene: string | null;
  readonly hiddenSuggestions: readonly string[];
  readonly onHideSuggestion: (id: SuggestionId) => void;
  /** Peeks a task in this panel (the peek has Open in Threads). */
  readonly onOpenTask: (threadId: string) => void;
  /** A task row's context menu (#5893: Open, Archive, Delete), from the shell. */
  readonly onTaskMenu?: TaskRowMenu | undefined;
  readonly onEdit: () => void;
  /** Edits the name of the chat on screen, in its tab; none for a bot whose host keeps no chat tabs. */
  readonly onRenameChat?: (() => void) | null | undefined;
  /** Exports the chat on screen as Markdown; same bots as onRenameChat. */
  readonly onExportChat?: (() => void) | null | undefined;
  readonly onOpenMemory: () => void;
  readonly onOpenMachines: () => void;
  readonly onOpenRoutines: () => void;
  readonly onOpenChannels: () => void;
  readonly onOpenMediaStudio?: (() => void) | undefined;
  readonly appConnections?: ReactNode | undefined;
  readonly activeTab?: InspectorTab | undefined;
  readonly onTabChange?: ((tab: InspectorTab) => void) | undefined;
  readonly activeBucket?: BotActivityBucket | null | undefined;
  readonly onBucketChange?: ((bucket: BotActivityBucket | null) => void) | undefined;
  readonly focusWorkNonce?: number | undefined;
  /** "Open Work" for this bot, still waiting for its Tasks section to scroll into view (null when none is pending). The
   * panel can mount frames after the click (Workspace renders it in a deferred render), so the request waits here. */
  readonly focusWorkRequest?: number | null | undefined;
  readonly onFocusWorkHandled?: (() => void) | undefined;
}

function SettingsGearIcon({ size = 14 }: { readonly size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      style={{ display: "block", flexShrink: 0 }}
    >
      <circle cx="12" cy="12" r="3.2" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
    </svg>
  );
}

function DismissCrossIcon({ size = 12 }: { readonly size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      style={{ display: "block", flexShrink: 0 }}
    >
      <path d="M18 6 6 18M6 6l12 12" />
    </svg>
  );
}

function suggestionCopy(id: SuggestionId, copy: BotSidebarCopy): { readonly title: string; readonly action: string } {
  switch (id) {
    case "connect-slack":
      return { title: copy.suggestSlackTitle, action: copy.suggestSlackAction };
    case "create-routine":
      return { title: copy.suggestRoutineTitle, action: copy.suggestRoutineAction };
  }
}

function SuggestionIcon({ id }: { readonly id: SuggestionId }) {
  return (
    <span className="bh-icon-badge" data-suggestion-icon={id}>
      {id === "connect-slack" ? <SlackBadgeIcon size={16} /> : <RoutineSparkIcon size={16} />}
    </span>
  );
}

export function BotInspector({
  bot,
  scene,
  hiddenSuggestions,
  onHideSuggestion,
  onOpenTask,
  onTaskMenu,
  onEdit,
  onRenameChat,
  onExportChat,
  onOpenMemory,
  onOpenMachines,
  onOpenRoutines,
  onOpenChannels,
  onOpenMediaStudio,
  appConnections,
  activeTab,
  onTabChange,
  activeBucket = null,
  onBucketChange,
  focusWorkNonce = 0,
  focusWorkRequest = null,
  onFocusWorkHandled,
}: BotInspectorProps) {
  const copy = useBotSidebarCopy();
  const webT = useWebT();
  const client = useClient();
  const ids = useId();
  const [uncontrolledTab, setUncontrolledTab] = useState<InspectorTab>("activity");
  const tab = activeTab ?? uncontrolledTab;
  const setTab = (next: InspectorTab) => {
    setUncontrolledTab(next);
    onTabChange?.(next);
  };
  const [uncontrolledBucket, setUncontrolledBucket] = useState<BotActivityBucket | null>(null);
  const [suggestedOpen, setSuggestedOpen] = useState(false);
  // Once opened, the editor is hidden rather than unmounted: unmounting drops a typed prompt and aborts its requests.
  const [faceEditor, setFaceEditor] = useState<"unmounted" | "hidden" | "open">("unmounted");
  const faceEditorOpen = faceEditor === "open";
  const [faceSaving, setFaceSaving] = useState(false);
  const [faceSaveError, setFaceSaveError] = useState<string | null>(null);
  // Every machine's main bot is `goat`, so the machine is part of whose face this is.
  const faceOwner = `${bot.card?.machine?.nodeId ?? ""}:${bot.botId}`;
  const [faceEditorOwner, setFaceEditorOwner] = useState(faceOwner);
  if (faceEditorOwner !== faceOwner) {
    setFaceEditorOwner(faceOwner);
    setFaceEditor("unmounted");
    setFaceSaveError(null);
  }
  const heroBtnRef = useRef<HTMLButtonElement | null>(null);
  const closeFaceEditor = () => {
    setFaceEditor("hidden");
    setFaceSaveError(null);
  };
  const insideFaceEditor = useFaceEditorDismiss({ open: faceEditorOpen, triggerRef: heroBtnRef, onDismiss: closeFaceEditor });
  const [resetSessionBusy, setResetSessionBusy] = useState(false);
  const [confirmResetMemory, setConfirmResetMemory] = useState(false);
  const [resetFeedback, setResetFeedback] = useState<{ readonly kind: "ok" | "error"; readonly text: string } | null>(null);
  const resetSession = async () => {
    const threadId = bot.threadId;
    if (!threadId || resetSessionBusy) return;
    setResetFeedback(null);
    const card = () => client.getSnapshot().state.cards[threadKey(threadId, remoteMachine)] ?? bot.card;
    if (!(await confirmClearSession({ title: bot.name, action: webT("settings.bot.session.reset"), card }))) return;
    setResetSessionBusy(true);
    try {
      const res = await client.command({ type: "clear_session", threadId, reason: "bot_session_reset", ...(remoteMachine ? { machine: remoteMachine } : {}) });
      setResetFeedback(res.ok
        ? { kind: "ok", text: webT("settings.bot.session.resetDone") }
        : { kind: "error", text: res.error?.message ?? webT("settings.bot.session.resetFailed") });
    } catch {
      setResetFeedback({ kind: "error", text: webT("settings.bot.session.resetFailed") });
    }
    setResetSessionBusy(false);
  };
  const [lastFocusWorkNonce, setLastFocusWorkNonce] = useState(focusWorkNonce);
  if (focusWorkNonce !== lastFocusWorkNonce) {
    setLastFocusWorkNonce(focusWorkNonce);
    if (tab !== "activity") setTab("activity");
  }
  const tasksRef = useRef<HTMLDivElement | null>(null);
  if (focusWorkRequest !== null && tab !== "activity") setTab("activity");
  const tabRefs = useRef<Record<InspectorTab, HTMLButtonElement | null>>({
    activity: null,
    library: null,
    settings: null,
  });
  const hostState = useHostSelector((s) => s.state, (a, b) => a.cards === b.cards);
  // A thread another machine launched is never listed under this bot's same-id thread (resolveLauncherOwnerKey).
  const localNodeId = useLocalNodeId();
  const localMachineName = useLocalMachineName();
  const listState = useHostSelector(
    (s) => taskListState({ connection: s.connection, everConnected: s.everConnected === true, fromCache: s.fromCache, settled: cardsSettled(s.state) }),
    Object.is,
  );
  const { now } = useHostContext();
  // goat2_p7_host_events S5: the work ledger's rows name queued, stalled and usage-limited work and deliverables; only
  // from a host that keeps the ledger (host_status.botWorkLedger, GOAT2_BOT_WATCHDOG).
  const ledgerSupport = useHostCapability(client, "botWorkLedger");
  const recoveryEnabled = useSyncExternalStore(
    (notify) => client.watchHostStatus(notify),
    () => client.softDeleteReceipts() === true,
    () => false,
  );
  // A bot on another machine: this host's work rows and views of the same bot id are not its (every main is `goat`).
  const remoteMachine = bot.card?.machine;
  const remoteRoutines = useHostCapability(client, "remoteRoutines") === true;
  const handoffs = useBoardHandoffs(client, remoteMachine ? null : bot.threadId);
  const ledgerWork = useHostSelector((s) => (remoteMachine ? undefined : s.state.botWork?.[bot.botId]), Object.is);
  // A worker archived here leaves the Tasks list even while the host still holds its row (#5893).
  const ledgerOn = ledgerSupport === true || (ledgerSupport === null && ledgerWork !== undefined);
  const work = liveBotWorkRows(ledgerWork, hostState.cards, localMachineName);
  const parent = useThread(bot.threadId && remoteMachine ? threadKey(bot.threadId, remoteMachine) : bot.threadId);
  const slack = useSlackHubState();
  const channels = useChannelsHubState();
  const [routineCount, setRoutineCount] = useState<number | null>(null);
  // Suggested reads this bot's routine count only; another bot starts unknown until its own list answers.
  const [countedBot, setCountedBot] = useState(bot.threadId);
  if (countedBot !== bot.threadId) {
    setCountedBot(bot.threadId);
    setRoutineCount(null);
    setSuggestedOpen(false);
  }
  const workers = bot.card
    ? workerThreads(hostState, threadKey(bot.card.id, bot.card.machine), localNodeId)
    : bot.threadId
      ? workerThreads(hostState, bot.threadId, localNodeId)
      : [];
  const childTimes = new Map<string, string>();
  const visibleWork = ledgerOn ? work : undefined;
  const counts = botActivityCounts(workers, visibleWork);
  // A count that reached zero (its last task was answered) has nothing left to filter to: the full list is back at once,
  // and the choice is dropped below, so a later task never brings the filter back on its own.
  const chosenBucket = onBucketChange ? activeBucket : uncontrolledBucket;
  const chosenCount = chosenBucket === null ? 0 : { needs_you: counts.needsYou, running: counts.running, slack: counts.slack, done: counts.done }[chosenBucket];
  const bucket = chosenCount > 0 ? chosenBucket : null;
  const spentBucket = chosenBucket !== null && bucket === null && listState === "ready";
  const selectBucket = (next: BotActivityBucket | null) => {
    setUncontrolledBucket(next);
    onBucketChange?.(next);
  };
  const dropSpentBucket = useStableCallback(() => selectBucket(null));
  const activity = filterBotActivity(workers, visibleWork, bucket);
  // oxlint-disable-next-line goat/react-effect-budget -- Drops a spent filter, and scrolls the Tasks section into view once the panel that Open Work asked for has committed (it can mount frames after the click, in a deferred render).
  useEffect(() => {
    if (spentBucket) {
      dropSpentBucket();
      // The pressed count left with its focus: the keyboard goes on from the list it had filtered.
      if (tab === "activity" && document.activeElement === document.body) tasksRef.current?.focus({ preventScroll: true });
    }
    if (focusWorkRequest === null || tab !== "activity") return;
    tasksRef.current?.scrollIntoView({ block: "nearest" });
    onFocusWorkHandled?.();
  }, [spentBucket, dropSpentBucket, focusWorkRequest, tab, onFocusWorkHandled]);
  for (const e of parent.entries) if (e.kind === "child" && e.reported) childTimes.set(e.childThreadId, localDuration(e.at, e.reported.at, webT));
  const suggested = suggestions({ slack, channels, routineCount, hidden: hiddenSuggestions });
  const runSuggestion: Readonly<Record<SuggestionId, () => void>> = {
    "connect-slack": onOpenChannels,
    "create-routine": onOpenRoutines,
  };
  const role = displayBotPurpose(bot, webT) || (bot.role === "main" ? copy.roleMain : copy.roleMember);

  const selectTab = (next: InspectorTab) => {
    setTab(next);
  };
  const onTabKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight" && e.key !== "Home" && e.key !== "End") return;
    e.preventDefault();
    const index = TAB_ORDER.indexOf(tab);
    const next: InspectorTab =
      e.key === "Home"
        ? "activity"
        : e.key === "End"
          ? "settings"
          : e.key === "ArrowRight"
            ? (TAB_ORDER[(index + 1) % TAB_ORDER.length] ?? "activity")
            : (TAB_ORDER[(index - 1 + TAB_ORDER.length) % TAB_ORDER.length] ?? "activity");
    selectTab(next);
    tabRefs.current[next]?.focus();
  };

  const activeWorkBadgeCount = counts.needsYou + counts.running;
  const currentFace: BotFace = bot.face ?? faceFromId(bot.botId);
  const saveQuickFace = (nextFace: BotFace) => {
    if (faceSaving) return;
    setFaceSaving(true);
    setFaceSaveError(null);
    void client
      .command({
        type: "update_bot",
        botId: bot.botId,
        face: { ...nextFace, goat: false },
        ...(remoteMachine ? { machine: remoteMachine } : {}),
      })
      .then(
        (res) => {
          if (!res.ok) setFaceSaveError(res.error?.message ?? webT("botFace.saveFailed"));
          setFaceSaving(false);
        },
        () => {
          setFaceSaveError(webT("botFace.saveFailed"));
          setFaceSaving(false);
        },
      );
  };

  return (
    <P.Panel>
      <div data-bot-inspector={bot.botId} className="bh-font" style={{ display: "contents" }}>
        <header className="bh-inspector-hero" data-inspector-hero="">
          <button
            ref={heroBtnRef}
            type="button"
            className="bh-inspector-hero-btn"
            data-inspector-face-btn=""
            aria-expanded={faceEditorOpen}
            aria-label={webT("botFace.changeFaceAria", { name: bot.name })}
            {...insideFaceEditor}
            onClick={() => (faceEditorOpen ? closeFaceEditor() : setFaceEditor("open"))}
          >
            <span className="bh-inspector-hero-face">
              <Face bot={bot} size={56} live />
            </span>
            <span className="bh-inspector-hero-edit-pill" aria-hidden="true">
              {webT("botFace.changeFace")}
            </span>
          </button>
          <h2 className="bh-inspector-hero-name">{bot.name}</h2>
          {faceEditor !== "unmounted" ? (
            <div
              role="dialog"
              aria-label={webT("botFace.changeFaceAria", { name: bot.name })}
              data-inspector-face-editor=""
              className="bh-inspector-face-popover"
              hidden={!faceEditorOpen}
              {...insideFaceEditor}
            >
              <BotFacePicker
                face={currentFace}
                isMain={bot.role === "main"}
                botName={bot.name}
                disabled={faceSaving}
                compact
                visible={faceEditorOpen}
                machineId={remoteMachine?.nodeId}
                onChange={saveQuickFace}
                onOpenMediaSettings={() => {
                  setFaceEditor("unmounted");
                  (onOpenMediaStudio ?? openMediaStudio)();
                }}
              />
              {faceSaveError ? (
                <div role="alert" className="bh-face-picker-error">
                  <HostErrorText message={faceSaveError} />
                </div>
              ) : null}
            </div>
          ) : null}
        </header>
        <div className="bh-tabs-wrap">
          <div role="tablist" aria-label={fillCopy(copy.tabsLabel, { name: bot.name })} className="goat2-segmented" data-size="lg">
            <button
              ref={(el) => { tabRefs.current.activity = el; }}
              type="button"
              role="tab"
              id={ids + "tab-activity"}
              className="bh-tab goat2-segment"
              aria-selected={tab === "activity"}
              aria-controls={ids + "panel-activity"}
              tabIndex={tab === "activity" ? 0 : -1}
              data-inspector-tab="activity"
              onClick={() => selectTab("activity")}
              onKeyDown={onTabKey}
            >
              <span>{copy.tabActivity}</span>
              {activeWorkBadgeCount > 0 ? (
                <span
                  className="bh-tab-badge bh-tabular"
                  data-inspector-activity-badge=""
                  data-attention={counts.needsYou > 0 ? "true" : undefined}
                >
                  {activeWorkBadgeCount}
                </span>
              ) : null}
            </button>
            <button
              ref={(el) => { tabRefs.current.library = el; }}
              type="button"
              role="tab"
              id={ids + "tab-library"}
              className="bh-tab goat2-segment"
              aria-selected={tab === "library"}
              aria-controls={ids + "panel-library"}
              tabIndex={tab === "library" ? 0 : -1}
              data-inspector-tab="library"
              onClick={() => selectTab("library")}
              onKeyDown={onTabKey}
            >
              {copy.tabLibrary}
            </button>
            <HintTooltip label={copy.tabSettings}>
              <button
                ref={(el) => { tabRefs.current.settings = el; }}
                type="button"
                role="tab"
                id={ids + "tab-settings"}
                className="bh-tab goat2-segment"
                data-icon-only="true"
                aria-label={copy.tabSettings}
                aria-selected={tab === "settings"}
                aria-controls={ids + "panel-settings"}
                tabIndex={tab === "settings" ? 0 : -1}
                data-inspector-tab="settings"
                onClick={() => selectTab("settings")}
                onKeyDown={onTabKey}
              >
                <SettingsGearIcon size={14} />
              </button>
            </HintTooltip>
          </div>
        </div>
        {scene === "U8-1" && (
          <P.AsleepCard
            wake={{ role: "button", tabIndex: 0, onClick: onOpenMachines }}
            other={{ role: "button", tabIndex: 0, onClick: onOpenMachines }}
          />
        )}
        {tab === "activity" ? (
          <div role="tabpanel" id={ids + "panel-activity"} aria-labelledby={ids + "tab-activity"} data-inspector-panel="activity" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0 }}>
            <BotOverviewBody>
              <CacheKeepWarmRow status={bot.card?.cacheKeepWarm} />
              <BotActivityBuckets counts={counts} selected={bucket} onSelect={selectBucket} />
              <div ref={tasksRef} tabIndex={-1} data-inspector-section="tasks" style={{ display: "flex", flexDirection: "column", outline: "none" }}>
                {bucket === null || activity.tasks.length > 0 || (activity.work?.length ?? 0) > 0 ? (
                  <BotOverviewTasks client={client} recoveryEnabled={recoveryEnabled} botThreadId={bot.threadId} handoffs={handoffs} key={bot.botId} tasks={activity.tasks} work={activity.work} allDone={bucket === "done"} childTimes={childTimes} now={now()} onOpenTask={onOpenTask} listState={listState} onTaskMenu={onTaskMenu} />
                ) : null}
              </div>
              {activity.channels.length > 0 ? (
                <div data-inspector-section="channels" style={{ display: "flex", flexDirection: "column" }}>
                  <BotOverviewTasks key={bot.botId + ":slack"} allDone={bucket === "done"} tasks={activity.channels} childTimes={childTimes} now={now()} onOpenTask={onOpenTask} listState={listState} heading={webT("botHome.activity.channelsTitle")} headingIcon={<SlackLogo size={12} />} />
                </div>
              ) : null}
              {!remoteMachine || remoteRoutines ? (
                <HostBotOverviewRoutines machine={remoteMachine ?? null} botThreadId={bot.threadId} onOpenRoutines={onOpenRoutines} onRoutineCount={setRoutineCount} />
              ) : null}
              {!remoteMachine ? (
                <Suspense fallback={null}>
                  <LazyHostActiveWaitsPanel botId={bot.botId} onOpenThread={onOpenTask} />
                </Suspense>
              ) : null}
              {bot.role === "main" && !remoteMachine ? (
                <Suspense fallback={null}>
                  <LazyProactiveInspectorSection />
                </Suspense>
              ) : null}
              <div data-inspector-section="computers" style={{ display: "flex", flexDirection: "column" }}>
                <HostBotOverviewComputers onManageMachines={onOpenMachines} />
              </div>
              <div className="bh-inspector-connections-footer" data-inspector-connections-footer="">
                {bot.role === "main" ? (
                  <Suspense fallback={<div className="bh-inspector-pool-loading" data-pool-primary-loading="" aria-hidden="true" />}>
                    <LazyHostPoolPrimaryCard onOpenMachines={onOpenMachines} />
                  </Suspense>
                ) : null}
                {appConnections ?? null}
              </div>
              {suggested.length > 0 ? (
                <section aria-labelledby={ids + "suggested-title"} data-inspector-section="suggested" className="bh-inspector-section">
                  <div className="bh-section-header">
                    <h3 id={ids + "suggested-title"} className="bh-section-label">{copy.suggestedTitle}</h3>
                    <button
                      type="button"
                      className="bh-section-action"
                      data-suggestions-toggle=""
                      aria-expanded={suggestedOpen}
                      aria-controls={ids + "suggested-list"}
                      onClick={() => setSuggestedOpen((open) => !open)}
                    >
                      {suggestedOpen ? copy.hide : copy.suggestedShow}
                    </button>
                  </div>
                  <div
                    id={ids + "suggested-list"}
                    className="bh-group-card"
                    data-suggestions-list=""
                    hidden={!suggestedOpen}
                  >
                    {suggested.map((id) => {
                      const text = suggestionCopy(id, copy);
                      return (
                        <div key={id} className="bh-suggestion-row" data-suggestion={id}>
                          <SuggestionIcon id={id} />
                          <span className="bh-suggestion-text">{text.title}</span>
                          <span className="bh-suggestion-actions">
                            <button
                              type="button"
                              className="bh-button"
                              data-variant="outline"
                              data-suggestion-action={id}
                              onClick={runSuggestion[id]}
                            >
                              {text.action}
                            </button>
                            <button
                              type="button"
                              className="bh-icon-dismiss"
                              data-suggestion-hide={id}
                              aria-label={fillCopy(copy.hideLabel, { title: text.title })}
                              onClick={() => onHideSuggestion(id)}
                            >
                              <DismissCrossIcon size={12} />
                            </button>
                          </span>
                        </div>
                      );
                    })}
                  </div>
                </section>
              ) : null}
            </BotOverviewBody>
          </div>
        ) : tab === "library" ? (
          <div role="tabpanel" id={ids + "panel-library"} aria-labelledby={ids + "tab-library"} data-inspector-panel="library" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0 }}>
            <BotLibrary
              threadId={bot.threadId && remoteMachine ? threadKey(bot.threadId, remoteMachine) : bot.threadId}
              machine={remoteMachine ?? null}
              botName={bot.name}
              onOpenMemory={onOpenMemory}
            />
          </div>
        ) : (
          <div role="tabpanel" id={ids + "panel-settings"} aria-labelledby={ids + "tab-settings"} data-inspector-panel="settings" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0 }}>
            <BotOverviewBody>
              <section aria-labelledby={ids + "settings-identity"} data-inspector-section="identity" className="bh-inspector-section">
                <div className="bh-section-header">
                  <h3 id={ids + "settings-identity"} className="bh-section-label">{copy.settingsIdentityTitle}</h3>
                </div>
                <div className="bh-group-card">
                  <div className="bh-settings-identity" data-inspector-identity="">
                    <span className="bh-settings-name">{bot.name}</span>
                    <span className="bh-settings-role" data-inspector-role="">{role}</span>
                  </div>
                  <button
                    type="button"
                    className="bh-group-row"
                    data-divider="true"
                    data-inspector-edit=""
                    aria-label={fillCopy(copy.editLabel, { name: bot.name })}
                    onClick={onEdit}
                  >
                    <span className="bh-settings-icon"><EditChromeIcon size={14} /></span>
                    <span className="bh-settings-row-label">{copy.settingsEditProfile}</span>
                    <span className="bh-row-chevron" aria-hidden="true"><ChevronRightIcon size={13} /></span>
                  </button>
                  {/* A lone chat draws no tab to double-click, so its name is edited from here too. */}
                  {onRenameChat ? (
                    <button type="button" className="bh-group-row" data-divider="true" data-settings-row="rename-chat" onClick={onRenameChat}>
                      <span className="bh-settings-icon"><EditChromeIcon size={14} /></span>
                      <span className="bh-settings-row-label">{webT("app.botChatTabs.rename")}</span>
                    </button>
                  ) : null}
                  {onExportChat ? (
                    <button type="button" className="bh-group-row" data-divider="true" data-settings-row="export-chat" aria-haspopup="dialog" onClick={onExportChat}>
                      <span className="bh-settings-icon"><DownloadIcon size={14} /></span>
                      <span className="bh-settings-row-label">{webT("botChatTools.exportChat")}</span>
                    </button>
                  ) : null}
                </div>
              </section>
              <section aria-labelledby={ids + "settings-config"} data-inspector-section="configuration" className="bh-inspector-section">
                <div className="bh-section-header">
                  <h3 id={ids + "settings-config"} className="bh-section-label">{copy.settingsConfigTitle}</h3>
                </div>
                <div className="bh-group-card">
                  <button type="button" className="bh-group-row" data-settings-row="memory" onClick={onOpenMemory}>
                    <span className="bh-settings-icon"><MemoryBookIcon size={14} /></span>
                    <span className="bh-settings-row-label">{copy.settingsMemory}</span>
                    <span className="bh-row-chevron" aria-hidden="true"><ChevronRightIcon size={13} /></span>
                  </button>
                  <button type="button" className="bh-group-row" data-settings-row="routines" onClick={onOpenRoutines}>
                    <span className="bh-settings-icon"><RoutineSparkIcon size={14} /></span>
                    <span className="bh-settings-row-label">{copy.settingsRoutines}</span>
                    <span className="bh-row-chevron" aria-hidden="true"><ChevronRightIcon size={13} /></span>
                  </button>
                  <button type="button" className="bh-group-row" data-settings-row="machines" onClick={onOpenMachines}>
                    <span className="bh-settings-icon"><ComputerChromeIcon size={14} /></span>
                    <span className="bh-settings-row-label">{copy.settingsMachines}</span>
                    <span className="bh-row-chevron" aria-hidden="true"><ChevronRightIcon size={13} /></span>
                  </button>
                  <button type="button" className="bh-group-row" data-settings-row="channels" onClick={onOpenChannels}>
                    <span className="bh-settings-icon"><ChannelChromeIcon size={14} /></span>
                    <span className="bh-settings-row-label">{copy.settingsChannels}</span>
                    <span className="bh-row-chevron" aria-hidden="true"><ChevronRightIcon size={13} /></span>
                  </button>
                </div>
              </section>
              <section aria-labelledby={ids + "settings-reset"} data-inspector-section="reset" className="bh-inspector-section">
                <div className="bh-section-header">
                  <h3 id={ids + "settings-reset"} className="bh-section-label">{webT("settings.bot.reset.sectionTitle")}</h3>
                </div>
                <div className="bh-group-card">
                  <button
                    type="button"
                    className="bh-group-row"
                    data-settings-row="reset-session"
                    disabled={!bot.threadId || resetSessionBusy}
                    onClick={() => void resetSession()}
                  >
                    <span className="bh-settings-row-label">
                      {resetSessionBusy ? webT("settings.bot.session.resetting") : webT("settings.bot.session.reset")}
                    </span>
                    <span className="bh-row-chevron" aria-hidden="true"><ChevronRightIcon size={13} /></span>
                  </button>
                  <button
                    type="button"
                    className="bh-group-row"
                    data-divider="true"
                    data-settings-row="reset-memory"
                    onClick={() => {
                      setResetFeedback(null);
                      setConfirmResetMemory(true);
                    }}
                  >
                    <span className="bh-settings-row-label" style={{ color: "var(--signal-danger-text)" }}>
                      {webT("settings.bot.memory.reset")}
                    </span>
                    <span className="bh-row-chevron" aria-hidden="true"><ChevronRightIcon size={13} /></span>
                  </button>
                </div>
                {resetFeedback ? (
                  <div
                    role={resetFeedback.kind === "error" ? "alert" : "status"}
                    data-bot-inspector-reset-feedback={resetFeedback.kind}
                    style={{
                      color: resetFeedback.kind === "error" ? "var(--signal-danger-text)" : "var(--fg-muted)",
                      fontSize: 12,
                      paddingInline: 4,
                      paddingTop: 6,
                    }}
                  >
                    {resetFeedback.text}
                  </div>
                ) : null}
              </section>
            </BotOverviewBody>
            {confirmResetMemory ? (
              <ResetBotMemoryDialog
                botId={bot.botId}
                botName={bot.name}
                machine={remoteMachine ?? null}
                onClose={() => setConfirmResetMemory(false)}
                onReset={() => setResetFeedback({ kind: "ok", text: webT("settings.bot.memory.resetDone") })}
              />
            ) : null}
          </div>
        )}
      </div>
    </P.Panel>
  );
}
