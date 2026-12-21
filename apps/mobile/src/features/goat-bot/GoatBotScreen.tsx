import { MobileGoatBotAlertRequest, useMobileAttentionScroll } from "./mobileGoatBotAlertRoute";
import { BotConversationFind, botConversationFindKey } from "../conversation-find/ConversationFind";
import { BotFindChipButton, BotFindHeaderButton } from "../conversation-find/BotFindHeaderButton";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import {
  goatBotAccent,
  goatBotName,
  goatBotNotesRefreshKey,
  goatBotRefusedText,
  type GoatBotRow,
} from "@goat2/client-runtime/goatBot";
import {
  ChannelQuestionId,
  ChannelTaskId,
  CommandId,
  MAIN_BOT_ID,
  ProviderInstanceId,
  ThreadId,
  type BotProfile,
  type GoatBotEventSubject,
  type RuntimeMode,
} from "@goat2/contracts";
import { HeaderHeightContext } from "@react-navigation/elements";
import { StackActions, useNavigation } from "@react-navigation/native";
import {
  lazy,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactElement,
} from "react";
import {
  AccessibilityInfo,
  Alert,
  type GestureResponderEvent,
  Keyboard,
  type LayoutChangeEvent,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
  Platform,
  Pressable,
  Text,
  useWindowDimensions,
  View,
} from "react-native";
import {
  KeyboardAvoidingView,
  useReanimatedKeyboardAnimation,
} from "react-native-keyboard-controller";
import { useAnimatedStyle } from "react-native-reanimated";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { deriveChatColumn } from "../../lib/adaptive-viewport";
import { returnToAndroidWorkspaceList } from "../../lib/android-workspace-navigation";
import { useReduceMotionEnabled } from "../../lib/appState";
import { useDelayedStatus } from "../../lib/useDelayedStatus";
import type { FilePreviewSource } from "../../components/FilePreviewModal.types";
import {
  MarkdownImageAvailableWidthContext,
  ThreadMediaVisibleContext,
} from "../../components/markdown/markdownMediaContext";
import type { GoatThreadFeedHandle } from "../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx";
import { goatThreadFeedHistoryAvailable } from "../../native/goatThreadFeedView";
import { goatBotNativeFeedViewAvailable } from "./goatBotNativeFeedView";

const LazyGoatBotMediaPreviewModal = lazy(() =>
  import("./GoatBotUserAttachments").then((module) => ({
    default: module.GoatBotMediaPreviewModal,
  })),
);
// Resolve only when native drawing is available, in the same commit as the chat.
import { NativeChatFeed } from "./nativeChatFeedLoader";
import { GoatBotConnectionSweep } from "./GoatBotConnectionSweep";
import { MobileProactiveBriefingCard } from "./MobileProactiveBriefingCard";
import { matchesProactiveBotId, useMobileProactiveState } from "./proactiveClient";
import { PoolFailoverBanner, useHasVisiblePoolFailover } from "./pool/PoolFailoverBanner";
import { MobileBotChatSwitcher, useMobileBotChatTabs, type MobileBotChatTabRun } from "./MobileBotChatSwitcher";
import { useBotDraftRecovery } from "./useBotDraftRecovery";
import { GoatBotComposerPane, type GoatBotComposerPaneHandle } from "./GoatBotComposerPane";
import { GoatBotEmptyChat } from "./GoatBotEmptyChat";
import {
  buildGoatBotFilesReplies,
  goatBotChatItemType,
} from "./goatBotAtTag";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";
import {
  startOpeningDetail,
  useSelectWorkspaceDetail,
} from "../workspace/useSelectWorkspaceDetail";
import { botThreadDetail, openBotThreadAction } from "./goatBotThreadNavigation";
import { useMobileGoatBotHomeSettings } from "./useMobileGoatBotHomeSettings";
import { useSafeGT } from "../../i18n/safeGT";
import { useMobileGoatBotSession, type DirectRosterAccess } from "./useMobileGoatBotSession";
import { useGoatBotRecipients } from "./useGoatBotRecipients";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { useThreadPullRefresh } from "../../state/use-environment-pull-refresh";
import { uuidv4 } from "../../lib/uuid";
import {
  clearMobileSession,
  confirmResetMobileBotMemory,
  resetMobileBotMemory,
} from "../../lib/goat2SessionActions";
import { GoatBotChipFace, GoatBotFaceAvatar, GoatBotHeaderFace } from "./GoatBotFace";
import { GoatBotHeroFace } from "./GoatBotHeroFace";
import { GoatBotActivityLine } from "./GoatBotMessageParts";
import type { GoatBotAnswerTarget } from "./GoatBotAnsweringChip";
import { GoatBotQueuedSendNow } from "./GoatBotQueuedSendNow";
import { GoatBotDeferredSwitch } from "./GoatBotDeferredSwitch";
import { useGoatBotTurnStop } from "./useGoatBotTurnStop";
import { goatBotModelPillMenu } from "./goatBotModelPillMenu";
import { MobileBotLiveStatusFooter } from "./MobileBotLiveStatusFooter";
import { mobileActiveWorkTarget, type MobileBotActiveWork } from "./mobileBotLiveStatus";
import { useMobileBotEditing } from "./MobileNewBotNameRow";
import { chatFilesScope, GoatBotFilesProvider } from "./GoatBotReplyFiles";
import { useBotFileOpener } from "./MobileBotFileViewer";
import { GoatBotTaskRow } from "./GoatBotTaskRow";
import { GoatBotTimelineRow } from "./GoatBotTimelineRow";
import { useMobileGoatBotModelMenu } from "./useMobileGoatBotModel";
import { useMobileGoatBotMemberModelMenu } from "./useMobileGoatBotMemberModel";
import {
  type GoatBotChatItem,
  GoatBotNewBelowPill,
  GoatBotUnreadDividerRow,
  GoatBotUnreadPill,
  useGoatBotUnread,
} from "./GoatBotUnreadMarker";
import { useGoatBotNewBelow } from "./useGoatBotNewBelow";
import { useGoatBotEarlierHistory } from "./useGoatBotEarlierHistory";
import { useGoatBotHistoryControls } from "./useGoatBotHistoryControls";
import {
  conversationStartLoaded,
  ThreadFeedLoadEarlierControl,
} from "../threads/ThreadFeedLoadEarlierControl";
import { type MobileBotHomeFocus, useGoatBotEventTargets } from "./useGoatBotEventTargets";
import { createBotMessageSelector, goatBotChatRows, goatBotRenderKey } from "./goatBotChatRows";
import { useDuoBottomBarInset } from "../../native/native-layout-metrics";
import { useSidebarWorkspaceTabs } from "../workspace/useSystemWorkspaceTabBar";
import { goatBotComposerBottomPadding } from "./goatBotComposerInsets";
import {
  GOAT_BOT_AT_END_FRACTION,
  GOAT_BOT_LIST_PADDING,
  goatBotFooterInView,
  goatBotListAtEnd,
} from "./goatBotListEnd";
import { MobileBotWork } from "./MobileBotWork";
import { mobileBotSettingsParams, type MobileBotSettingsPage } from "./mobileBotSuggestions";
import { botApprovalRenderer } from "./botApprovalRenderer";
import { MobileDeletedBotBanner } from "./MobileDeletedBotBanner";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";
import { availabilityCopy } from "./goatBotAvailabilityCopy";
import { useGoatBotScreenModelPolicy } from "./useGoatBotScreenModelPolicy";
import type { GoatBotScreenProps, ThreadSelection } from "./goatBotScreenProps";
import { useBotChatOnScreen } from "../agent-awareness/botChatOnScreen";

export { GoatBotTimelineRow };

const rowKey = (item: GoatBotChatItem) => goatBotRenderKey(item);
const EMPTY_ROSTER_BOTS: ReadonlyArray<BotProfile> = [];
const GOAT_BOT_LIST_CONTENT_STYLE = { padding: GOAT_BOT_LIST_PADDING } as const;
const GOAT_BOT_ESTIMATED_ITEM_SIZE = 140;
const GOAT_BOT_DRAW_DISTANCE = 500;
type TaskRow = Extract<GoatBotRow, { kind: "task" }>;
type ListMetrics = Parameters<typeof goatBotFooterInView>[0];
// How far a touch on the chat may move and still count as a tap, as in a coding thread's feed.
const GOAT_BOT_TAP_SLOP = 8;
// Short hysteresis delay so instant warm reconnects do not blink the horizontal sweep bar.
const GOAT_BOT_CONNECTING_SWEEP_DELAY_MS = 250;

export function GoatBotScreen(props: GoatBotScreenProps & { readonly directRoster?: DirectRosterAccess | undefined }) {
  const member = props.member ?? null;
  const shownBot = member ?? props.main;
  const conversation = shownBot
    ? { environmentId: shownBot.environmentId, threadId: shownBot.sessionThreadId }
    : undefined;
  const mainName = goatBotName(props.main ?? null);
  // Bot chat tabs (#4246): a task screen stays on its task; the bot's chat shows the chosen tab.
  const chatBot = props.taskId ? null : (member ?? props.main ?? null);
  // The session runs the tab actions; it is made just below, so the switcher reads it when tapped.
  const chatTabRun = useRef<MobileBotChatTabRun | null>(null);
  const readChatTabRun = useCallback(() => chatTabRun.current, []);
  const chatTabs = useMobileBotChatTabs(chatBot, readChatTabRun);
  const session = useMobileGoatBotSession(
    props.visible,
    props.taskId ?? null,
    member,
    chatTabs?.chatThreadId ?? null,
    props.main ?? null,
    props.directRoster,
    props.ownSheet ?? null,
  );
  const refreshingRoster = props.directRoster?.refreshing === true;
  const onChatTab = session.onChatTab;
  useEffect(() => {
    chatTabRun.current = onChatTab;
  }, [onChatTab]);
  // A pull on the chat checks its machine, then catches this conversation up; none while the
  // history itself is still arriving (the chat already says it is loading).
  const pullRefresh = useThreadPullRefresh(
    session.historyEnvironmentId,
    session.historyLoading ? null : session.threadId,
  );
  const title = goatBotName(member ?? props.main ?? null);
  const gt = useSafeGT();
  const editing = useMobileBotEditing(member, mainName);
  const copy = availabilityCopy(mainName, title, gt);
  const botEmoji = member ? (member.avatar ?? mobileGoatBotMemberPicture(member)) : props.main?.avatar;
  const activeBotProfile = member ?? props.main ?? null;
  const botAvatarEnvironmentId = activeBotProfile?.environmentId ?? session.historyEnvironmentId;
  const botAvatarSession = activeBotProfile?.sessionThreadId;
  const botAvatarImageUrl = activeBotProfile?.avatarImageUrl ?? null;
  const botAvatarCrop = activeBotProfile?.avatarCrop ?? null;
  // A member bot's color says who speaks: its faces and the avatar beside its updates. The person's
  // messages, Send and picked answers stay in the theme's neutrals in every chat.
  // Kept while the role and colour stay the same, so the list redraws its rows only when they change.
  const accentRole = member?.role ?? (props.main?.color ? "member" : undefined);
  const accentColor = (member?.color ?? props.main?.color)?.toUpperCase();
  const accent = useMemo(
    () =>
      accentRole === undefined ? null : goatBotAccent({ role: accentRole, color: accentColor }),
    [accentRole, accentColor],
  );
  const taskId = session.supportsTaskThreads ? props.taskId : undefined;
  const turnStop = useGoatBotTurnStop({
    enabled: taskId === undefined,
    environmentId: session.historyEnvironmentId,
    threadId: session.threadId,
    shell: session.chatShell ?? null,
    activityRun: session.chatActivityRun ?? null,
    mayStop: session.canSend,
    onStopTurn: props.onStopBotTurn ?? null,
  });
  const homeSettings = useMobileGoatBotHomeSettings();
  const moveTarget = homeSettings.moveTarget;
  const switchTarget = homeSettings.failoverTarget ?? null;
  const selectDetail = useSelectWorkspaceDetail();
  const navigation = useNavigation();
  const selectThread = useCallback(
    (thread: ThreadSelection) => {
      Keyboard.dismiss();
      const detail = botThreadDetail(thread);
      // Android shows one page at a time; iOS opens the thread over the bot, so Back returns to it.
      if (Platform.OS === "android") return selectDetail(detail);
      startOpeningDetail(detail);
      navigation.dispatch(openBotThreadAction(thread));
    },
    [selectDetail, navigation],
  );
  const onSelectThread = props.onSelectThread ?? selectThread;
  const modelPolicy = useGoatBotScreenModelPolicy({ visible: props.visible, session, member,
    onOpenProviderSettings: (environmentId, instanceId) => navigation.navigate("SettingsProviderAccounts", { environmentId, instanceId: ProviderInstanceId.make(instanceId) }),
    onOpenBotSettings: () => navigation.dispatch(StackActions.push("SettingsGoatBot")) });
  const onSelectTask = useCallback(
    (taskId: ChannelTaskId, taskTitle?: string) => {
      Keyboard.dismiss();
      navigation.dispatch(
        StackActions.push("GoatBot", {
          taskId,
          ...(member ? { botId: member.botId } : {}),
          ...(taskTitle ? { taskTitle } : {}),
        }),
      );
    },
    [navigation, member],
  );
  const insets = useSafeAreaInsets();
  const duoBottomBarInset = useDuoBottomBarInset();
  const hasSidebarTabBar = useSidebarWorkspaceTabs() === "picker";
  const composerPadding = goatBotComposerBottomPadding(
    props.floatingTabs
      ? { bottomSafeArea: props.floatingTabs.bottomSafeArea, floatingTabs: true }
      : {
          bottomSafeArea: insets.bottom,
          floatingTabs: false,
          duoBottomBarInset,
          hasSidebarTabBar,
        },
  );
  // The padding follows the keyboard frame by frame on the UI thread, in step with the
  // KeyboardAvoidingView lift, so the composer never jumps when the keyboard opens or closes.
  const keyboard = useReanimatedKeyboardAnimation();
  const composerPaddingStyle = useAnimatedStyle(() => ({
    paddingBottom:
      composerPadding.closed +
      (composerPadding.open - composerPadding.closed) * keyboard.progress.value,
  }));
  // On iOS V5, both translucent (iOS 26+) and opaque (pre-iOS 26) native headers are siblings of
  // the column body and overlap y = 0. The list reaches under the header and UIKit insets it;
  // anything pinned above the list starts below that header.
  const headerHeight = useContext(HeaderHeightContext) ?? insets.top + IOS_NAV_BAR_HEIGHT;
  // Transient connecting uses the zero-shift horizontal sweep below the cached chat instead of a flow banner.
  const isConnecting = session.availability === "connecting" && session.refusedBy === null;
  const hasBanner =
    session.availability !== "ready" && !isConnecting && !modelPolicy.replacesBanner;
  const homeError = homeSettings.error;
  const topInset = Platform.OS === "ios" ? headerHeight : 0;
  const [homeOpen, setHomeOpen] = useState(false);
  const { recovery, generation } = useBotDraftRecovery();
  const denied = session.refusedBy != null || session.availability === "permission";
  const composerPaneRef = useRef<GoatBotComposerPaneHandle>(null);
  // Each time the chat puts the caret in the message box; a tap on the chat that asked for it keeps
  // the keyboard (see the feed's touch handlers below).
  const focusRequests = useRef(0);
  const onFocusRequested = useCallback(() => {
    focusRequests.current += 1;
  }, []);
  const rosterBots = props.rosterBots ?? EMPTY_ROSTER_BOTS;
  const currentBotId = member ? String(member.botId) : String(props.main?.botId ?? MAIN_BOT_ID);
  const recipients = useGoatBotRecipients({
    rosterBots,
    currentBotId,
    environmentId: botAvatarEnvironmentId,
    send: session.onSend,
    selectDetail,
  });
  const triggerBots = recipients.triggerBots;
  const chatTabsEnabled = Boolean(
    !refreshingRoster && chatBot && chatTabs && (session.chatTabsSupported || chatTabs.supported),
  );
  const showChatSwitcher = Boolean(
    chatBot && chatTabs && (session.chatTabsSupported || chatTabs.supported) && chatTabs.chats.length > 1,
  );
  const onNewChat = !session.relayed && chatTabsEnabled && chatTabs ? chatTabs.open : undefined;
  const newChatDisabled = Boolean(chatTabs?.busy);
  const reopenChat =
    !session.relayed && chatTabsEnabled && chatTabs && chatTabs.canReopen
      ? { disabled: chatTabs.busy, onPress: chatTabs.reopen }
      : null;
  const proactiveEnvId = member === null && !taskId ? session.historyEnvironmentId : null;
  const hasPoolFailover = useHasVisiblePoolFailover(proactiveEnvId);
  const proactiveState = useMobileProactiveState(proactiveEnvId);
  const mainBotId = String(props.main?.botId ?? MAIN_BOT_ID);
  const hasUnreadProactiveBriefing =
    proactiveEnvId !== null &&
    ((proactiveState.status?.latestBriefing?.status === "unread" &&
      matchesProactiveBotId(proactiveState.status.latestBriefing.botId, mainBotId)) ||
      proactiveState.briefings.some(
        (b) => b.status === "unread" && matchesProactiveBotId(b.botId, mainBotId),
      ));
  // The home sheet never opens over a keyboard left up behind it.
  const openHome = useCallback(() => {
    composerPaneRef.current?.dismiss();
    setHomeOpen(true);
  }, []);
  const changeHomeOpen = useCallback((next: boolean) => {
    if (next) composerPaneRef.current?.dismiss();
    setHomeOpen(next);
  }, []);
  const canGoBack =
    Platform.OS === "android" &&
    ((typeof navigation.canGoBack === "function" && navigation.canGoBack()) ||
      (typeof navigation.getState === "function" && navigation.getState()?.routes.length === 1));
  const onAndroidBack = useCallback(() => {
    composerPaneRef.current?.dismiss();
    if (typeof navigation.getState === "function") {
      returnToAndroidWorkspaceList(navigation as never);
    } else {
      navigation.goBack();
    }
  }, [navigation]);
  const canGoBackIosTask =
    Platform.OS === "ios" &&
    taskId !== undefined &&
    typeof navigation.canGoBack === "function" &&
    navigation.canGoBack();
  const onIosTaskBack = useCallback(() => {
    composerPaneRef.current?.dismiss();
    navigation.goBack();
  }, [navigation]);
  // An event line opens the home on its routine or listed task, or a task that left the list on its
  // own screen; a routine that is gone leaves the line plain.
  const events = useGoatBotEventTargets(member);
  const landEvent = events.land;
  const [homeFocus, setHomeFocus] = useState<(MobileBotHomeFocus & { seq: number }) | null>(null);
  const onOpenEvent = useCallback(
    (subject: GoatBotEventSubject) => {
      if (taskId || (subject.kind === "task" && !session.supportsTaskThreads)) return undefined;
      const landing = landEvent(subject);
      if (landing === null) return undefined;
      if (landing === "task-screen") return () => onSelectTask(ChannelTaskId.make(subject.id));
      return () => {
        Keyboard.dismiss();
        setHomeFocus((current) => ({ ...landing, seq: (current?.seq ?? 0) + 1 }));
        setHomeOpen(true);
      };
    },
    [taskId, session.supportsTaskThreads, landEvent, onSelectTask],
  );
  // The header's model menu is the bot's default model (update_bot): a chat tab (#4246) keeps its own
  // model, so the menu stays on the bot's first chat.
  const memberModelMenu = useMobileGoatBotMemberModelMenu(
    chatTabs?.chatThreadId ? null : member,
    goatBotName(props.main ?? null),
  );
  const mainModelMenu = useMobileGoatBotModelMenu();
  // What the list last reported about its scroll, size and footer; the progress line moves only
  // while enough of it shows. Kept in a ref so scroll events re-render only when that answer flips.
  const listMetrics = useRef<ListMetrics>({
    offsetY: 0,
    viewportHeight: 0,
    contentHeight: 0,
    footerHeight: 0,
  });
  const [footerInView, setFooterInView] = useState(false);
  const [mediaPreview, setMediaPreview] = useState<FilePreviewSource | null>(null);
  const measureList = useCallback((next: Partial<ListMetrics>) => {
    Object.assign(listMetrics.current, next);
    setFooterInView(goatBotFooterInView(listMetrics.current));
  }, []);
  // The main chat holds messages and decisions, as the web's bot chat does (owner D3): work cards
  // leave it wherever Home lists the chat's work (chatTasks below). A server without task threads
  // has no such list, and an app opened offline before Home ever read one has nothing to list them
  // from, so there the cards stay as the only way to that work. A task's own view has its card above.
  const homeListsTasks = session.supportsTaskThreads && session.homeListsWork;
  const hidesTaskCards = taskId !== undefined || homeListsTasks;
  const displayEnvironment = session.historyEnvironmentId ?? session.previewTarget?.environmentId;
  const displayThread = session.threadId ?? session.previewTarget?.sessionThreadId;
  const sweepStatusKey = `${displayEnvironment ?? ""}:${displayThread ?? ""}:${taskId ?? ""}`;
  const selectMessages = useMemo(() => createBotMessageSelector(), [sweepStatusKey]);
  const visibleRows = useMemo(
    () => selectMessages(hidesTaskCards
      ? goatBotChatRows(session.rows, (row) => row.kind === "task")
      : session.rows),
    [hidesTaskCards, selectMessages, session.rows],
  );
  const wantsConnectingSweep =
    visibleRows.length > 0 &&
    !hasBanner &&
    !modelPolicy.replacesBanner &&
    (isConnecting || session.historySyncing);
  const delayedSweepLabel = useDelayedStatus(
    sweepStatusKey,
    wantsConnectingSweep ? copy.connecting : null,
    GOAT_BOT_CONNECTING_SWEEP_DELAY_MS,
  );
  const activeSweepLabel =
    visibleRows.length > 0 && !hasBanner && !modelPolicy.replacesBanner ? delayedSweepLabel : null;
  // The "New" line and its pill belong to a bot's chat, whose visits the route records.
  const unread = useGoatBotUnread(visibleRows, taskId !== undefined ? null : props.readSnapshot);
  // Bot messages that came in below while the person read further up: the list holds still for
  // them (it keeps to its end only within GOAT_BOT_AT_END_FRACTION) and a pill points down.
  const newBelow = useGoatBotNewBelow(
    visibleRows,
    JSON.stringify([displayEnvironment, displayThread, taskId ?? null]),
  );
  // The chat owns its file opener.
  const opener = useBotFileOpener(
    session.historyEnvironmentId,
    title,
    chatFilesScope(session.historyEnvironmentId, session.threadId),
  );
  // The computer skips pushes for the conversation the person is reading (agent-awareness/botChatOnScreen.ts):
  // only while the chat itself is on screen, not under a file, the bot's Home sheet or the app switcher.
  useBotChatOnScreen({
    visible: props.visible && props.foreground !== false && !opener.covered && !homeOpen,
    environmentId: session.historyEnvironmentId,
    threadId: session.threadId,
  });
  // The chat is a conversation only (owner 2026-12-10): no tool steps above replies, in the main chat or a task's.
  // What the bot is doing shows in the live progress line and the Active Work pill; a task's steps open in its Peek.
  const listRef = useRef<LegendListRef>(null);
  // The native feed's handle, whether this chat shows it, and whether the screen sent
  // the chat back to the RN list for something only it does (with that action waiting for the list).
  const nativeFeedRef = useRef<GoatThreadFeedHandle>(null);
  const [nativeFeedShown, setNativeFeedShown] = useState(false);
  // The conversation (sweepStatusKey) sent back to the RN list; another chat on this screen chooses afresh.
  const [nativeFeedReleasedFor, setNativeFeedReleasedFor] = useState<string | null>(null);
  const afterNativeFeed = useRef<(() => void) | null>(null);
  // A chat an alert opened stays on the RN list for that visit: useMobileAttentionScroll scrolls it
  // to the alert's row, which the native feed cannot, and must find the list mounted when the row first loads.
  // Keyed by visit (conversation + readSnapshot visit key) so switching bots or starting a fresh visit resets it.
  const visitKey = `${sweepStatusKey}:${props.readSnapshot?.key ?? ""}`;
  const visitKeyRef = useRef(visitKey);
  // oxlint-disable-next-line goat/react-effect-budget -- Keep latest visit identity available to async scrollToRow fallbacks.
  useLayoutEffect(() => {
    visitKeyRef.current = visitKey;
  }, [visitKey]);
  const unreadJumpSeq = useRef(0);
  const [screenReaderEnabled, setScreenReaderEnabled] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- Preserve VoiceOver/TalkBack divider focus parity when jumping to unread.
  useEffect(() => {
    if (typeof AccessibilityInfo?.isScreenReaderEnabled !== "function") return;
    let active = true;
    void AccessibilityInfo.isScreenReaderEnabled()
      .then((enabled) => {
        if (active) setScreenReaderEnabled(enabled);
      })
      .catch(() => undefined);
    const sub =
      typeof AccessibilityInfo.addEventListener === "function"
        ? AccessibilityInfo.addEventListener("screenReaderChanged", (enabled) => {
            setScreenReaderEnabled(enabled);
          })
        : null;
    return () => {
      active = false;
      sub?.remove?.();
    };
  }, []);
  const [alertOpenedFor, setAlertOpenedFor] = useState<string | null>(null);
  if (props.attentionRequest !== undefined && alertOpenedFor !== visitKey) {
    setAlertOpenedFor(visitKey);
  }
  const alertOpened = alertOpenedFor === visitKey;
  // Scrolling to a row and Find need the RN list: with the native feed showing, go back to
  // the list (for good) and act once it has mounted; otherwise act now.
  const withRnList = (action: () => void) => {
    if (!nativeFeedShown) return action();
    afterNativeFeed.current = action;
    setNativeFeedReleasedFor(sweepStatusKey);
  };
  useEffect(() => {
    const action = afterNativeFeed.current;
    if (nativeFeedShown || action === null) return;
    afterNativeFeed.current = null;
    requestAnimationFrame(action);
  }, [nativeFeedShown]);
  const reducedMotion = useReduceMotionEnabled();
  const caughtUp = newBelow.caughtUp;
  const scrollToNewest = useCallback(() => {
    triggerGoatBotSelectionHaptic();
    caughtUp();
    void listRef.current?.scrollToEnd({ animated: !reducedMotion });
    void nativeFeedRef.current?.scrollToBottom(!reducedMotion);
  }, [caughtUp, reducedMotion]);
  // A message the person sends shows at the end wherever they were reading, once it is in the list.
  const showSent = useCallback(() => {
    caughtUp();
    requestAnimationFrame(() => {
      void listRef.current?.scrollToEnd({ animated: !reducedMotion });
      void nativeFeedRef.current?.scrollToBottom(!reducedMotion);
    });
  }, [caughtUp, reducedMotion]);
  const attentionIndex = useMobileAttentionScroll(listRef, unread.items, props.attentionRequest);
  const hasAlertRequestBanner =
    attentionIndex < 0 &&
    props.attentionRequest !== undefined &&
    session.historyEnvironmentId !== null &&
    taskId !== undefined;
  // Apply header clearance above the feed ONLY when pinned top chrome actually renders; otherwise
  // leave paddingTop at 0 so the feed reaches under the iOS V5 sibling header and UIKit/native
  // feed insets align the resting top.
  const hasIosTopChrome =
    taskId !== undefined ||
    member?.state === "deleted" ||
    hasBanner ||
    Boolean(homeError) ||
    showChatSwitcher ||
    hasAlertRequestBanner ||
    hasPoolFailover ||
    hasUnreadProactiveBriefing;
  const topChromeInset =
    Platform.OS === "android" ? insets.top : hasIosTopChrome ? topInset : 0;
  const feedTopOverlayOffset = Platform.OS === "ios" && !hasIosTopChrome ? topInset : 0;
  // Earlier messages load as the person drags up toward the top, and the rows they read hold still.
  const historyControls = useGoatBotHistoryControls(session.historyEnvironmentId, session.threadId);
  const earlierHistory = useGoatBotEarlierHistory({
    controls: historyControls,
    threadKey: sweepStatusKey,
    itemCount: unread.items.length,
    topInset: feedTopOverlayOffset,
  });
  const earlierHistoryScroll = earlierHistory.onScroll;
  // While earlier history remains, the top edge keeps loading it; a pull refreshes only once the
  // conversation's start is loaded.
  const effectivePullRefresh = conversationStartLoaded(historyControls) ? pullRefresh : null;
  // Older binaries cannot anchor a prepend or signal a top-edge gesture.
  const [canPage] = useState(goatThreadFeedHistoryAvailable);
  const needsRnHistory =
    !canPage && historyControls !== undefined &&
    (historyControls.hasMoreHistory || historyControls.loading || historyControls.error !== null);
  if (needsRnHistory && nativeFeedReleasedFor !== sweepStatusKey) {
    setNativeFeedReleasedFor(sweepStatusKey);
  }
  // Find in chat: the header button, Cmd+F while the chat is on screen, and the bar over the feed.
  const findKey =
    session.historyEnvironmentId && session.threadId
      ? botConversationFindKey(session.historyEnvironmentId, session.threadId)
      : null;
  const revealFindIndex = (index: number) =>
    withRnList(
      () =>
        void listRef.current?.scrollToIndex({
          index,
          viewPosition: 0.3,
          viewOffset: feedTopOverlayOffset,
          animated: !reducedMotion,
        }),
    );
  const { clear: clearUnread } = unread;
  const { onAnswer: answer } = session;
  const onAnswer = useCallback(
    (text: string, answerTask?: ChannelTaskId, questionId?: ChannelQuestionId) => {
      const sent = answer(text, answerTask, questionId);
      if (sent) clearUnread();
      return sent;
    },
    [answer, clearUnread],
  );
  const onSomethingElse = useCallback((target: GoatBotAnswerTarget | null) => {
    composerPaneRef.current?.startAnswering(target);
  }, []);
  const { onDiscardInput } = session;
  const onEditFailedInput = useCallback(
    (key: string, failedText: string) => {
      if (composerPaneRef.current?.draft(failedText)) {
        onDiscardInput(key);
      }
    },
    [onDiscardInput],
  );
  const eventsKey = events.key;
  const workspaceRoot =
    session.chatShell?.worktreePath?.trim() ||
    session.chatShell?.source?.effectiveCwd?.trim() ||
    (session.chatShell?.projectId?.startsWith("goat2-folder:")
      ? session.chatShell.projectId.slice("goat2-folder:".length).trim() || null
      : null);
  const { width: windowWidth } = useWindowDimensions();
  const [feedWidth, setFeedWidth] = useState(0);
  // The chat keeps the thread's 760 reading column on a wide pane (iPad, Android tablet, unfolded
  // foldable); phones use the full width as before. Only styles change, so nothing remounts.
  const [paneWidth, setPaneWidth] = useState(0);
  const chatColumn = deriveChatColumn(paneWidth);
  const chatColumnStyle = paneWidth > 0 && chatColumn.sideMargin > 0 ? { width: chatColumn.width, alignSelf: "center" as const } : null;
  const markdownImageAvailableWidth = Math.max(
    0,
    (feedWidth > 0 ? feedWidth : windowWidth) - GOAT_BOT_LIST_PADDING * 2 - 28,
  );
  // Which replies are still arriving, as a value that changes when that does, never per token.
  const streamingKey = [...session.streamingReplyIds].join("\n");
  const streaming = useMemo(() => new Set(streamingKey.split("\n")), [streamingKey]);
  const focusDivider = unread.focusDivider;
  const { canSend, sendGeneration } = session;
  // The virtualized list must invalidate existing update labels on a profile-only edit.
  const profilePhoto = useMemo(() => botAvatarImageUrl ? (
    <GoatBotFaceAvatar
      state="idle"
      size={20}
      emoji={botEmoji}
      accent={accent}
      avatarImageUrl={botAvatarImageUrl}
      avatarEnvironmentId={botAvatarEnvironmentId}
      avatarSessionThreadId={botAvatarSession}
      imageCrop={botAvatarCrop}
    />
  ) : null, [accent, botAvatarCrop, botAvatarEnvironmentId, botAvatarImageUrl, botAvatarSession, botEmoji]);
  const listExtraData = useMemo(
    () => ({ accent, canSend, sendGeneration, eventsKey, focusDivider, streamingKey, workspaceRoot, title, botEmoji, profilePhoto }),
    [accent, canSend, sendGeneration, eventsKey, focusDivider, streamingKey, workspaceRoot, title, botEmoji, profilePhoto],
  );
  const draft = useCallback((request: string) => composerPaneRef.current?.draft(request) ?? false, []);
  const renderItem = useCallback(
    ({ item }: { item: GoatBotChatItem }) => {
      if (item.kind === "unread")
        return (
          <GoatBotUnreadDividerRow focus={unread.focusDivider} onFocused={unread.dividerFocused} />
        );
      return (
        <GoatBotTimelineRow
          row={item}
          canSend={session.canSend}
          onSend={onAnswer}
          onSomethingElse={onSomethingElse}
          onRetry={session.onRetryInput}
          onEdit={onEditFailedInput}
          onDiscard={session.onDiscardInput}
          onSelectThread={onSelectThread}
          resolveProposal={session.resolveProposal}
          onOpenEvent={onOpenEvent}
          environmentId={session.historyEnvironmentId}
          threadId={session.threadId}
          workspaceRoot={workspaceRoot}
          botName={title}
          botEmoji={botEmoji}
          profilePhoto={profilePhoto}
          accent={accent}
          streaming={streaming.has(item.id)}
          liveSourceThreadId={session.streamingReplySources.get(item.id) ?? null}
          executionText={modelPolicy.captions.get(item.id)}
          executionLocale={modelPolicy.locale}
          onPressMediaPreview={setMediaPreview}
          onComposerPrefill={session.canSend ? draft : undefined}
        />
      );
    },
    [
      unread.focusDivider,
      unread.dividerFocused,
      session.canSend,
      onAnswer,
      onSomethingElse,
      session.onRetryInput,
      onEditFailedInput,
      session.onDiscardInput,
      onSelectThread,
      onOpenEvent,
      session.resolveProposal,
      session.historyEnvironmentId,
      session.threadId,
      workspaceRoot,
      title,
      botEmoji,
      profilePhoto,
      accent,
      streaming,
      session.streamingReplySources,
      modelPolicy.captions, modelPolicy.locale,
      draft,
    ],
  );
  // Edit bot from the home sheet opens once the sheet has gone.
  const editOnDismiss = useRef(false);
  // A Settings page asked for from the home sheet is pushed over this chat once the sheet has gone,
  // so Back returns to the same bot; opening Settings as a tab would leave the chat.
  const settingsOnDismiss = useRef<MobileBotSettingsPage | null>(null);
  const openEdit = editing.openEdit;
  const sheetGone = useCallback(() => {
    composerPaneRef.current?.flushPendingFocus();
    if (editOnDismiss.current) {
      editOnDismiss.current = false;
      openEdit?.();
    }
    const page = settingsOnDismiss.current;
    settingsOnDismiss.current = null;
    if (page !== null) navigation.dispatch(StackActions.push(page, mobileBotSettingsParams(page)));
  }, [navigation, openEdit]);
  // oxlint-disable-next-line goat/react-effect-budget -- Android has no sheet dismissal event: flush pending sheet actions once Home closes.
  useEffect(() => {
    if (Platform.OS === "android" && !homeOpen) sheetGone();
  }, [homeOpen, sheetGone]);
  const support = session.attachmentSupport;
  const taskCard = taskId
    ? session.rows.find((row): row is TaskRow => row.kind === "task" && row.card.key === taskId)
    : undefined;
  // The main bot's menu is its default model too: none on a chat tab (#4246).
  const modelMenu = refreshingRoster || chatTabs?.chatThreadId
    ? null
    : goatBotModelPillMenu(memberModelMenu, mainModelMenu, member !== null);
  const setThreadRuntimeMode = useAtomCommand(threadEnvironment.setRuntimeMode);
  const changeRuntimeMode = useCallback((runtimeMode: RuntimeMode) => {
    if (!session.historyEnvironmentId || !session.threadId) return;
    void setThreadRuntimeMode({
      environmentId: session.historyEnvironmentId,
      input: {
        commandId: CommandId.make(uuidv4()),
        threadId: ThreadId.make(session.threadId),
        runtimeMode,
        createdAt: new Date().toISOString(),
      },
    });
  }, [session.historyEnvironmentId, session.threadId, setThreadRuntimeMode]);
  const chatTasks = useMemo(
    () =>
      taskId === undefined && homeListsTasks
        ? session.rows.flatMap((row) => (row.kind === "task" ? [row.card] : []))
        : [],
    [taskId, homeListsTasks, session.rows],
  );
  // A reply still arriving keeps streaming: true without cloning full row objects or mutating text.
  const fileReplies = useMemo(
    () => buildGoatBotFilesReplies(session.rows, session.streamingReplyIds),
    [session.rows, session.streamingReplyIds],
  );
  const QuestionCards = props.questionCards;
  const ApprovalCards = props.visible && session.homeConnected ? props.approvalCards : undefined;
  const renderApprovals = botApprovalRenderer(ApprovalCards, session, taskId, onSelectThread);
  // Active Work pill: a running task opens its worker thread, else its own screen, else Home.
  const openActiveWork = (item: MobileBotActiveWork) => {
    composerPaneRef.current?.dismiss();
    const target = mobileActiveWorkTarget(item, session.supportsTaskThreads);
    if (target.kind === "thread") onSelectThread({ environmentId: target.environmentId, id: target.threadId });
    else if (target.kind === "task") onSelectTask(target.taskId, target.title);
    else openHome();
  };
  // The message box is a native editor, which the list's keyboardShouldPersistTaps never blurs: a
  // tap anywhere on the chat puts the keyboard away, as in a coding thread, while a scroll (a move
  // past GOAT_BOT_TAP_SLOP) leaves it up. A row whose press put the caret in the box during the
  // same touch (Something else, a starter) keeps it: its press may run before or after this end.
  const feedTouch = useRef<{ id: number; pageX: number; pageY: number; focus: number } | null>(null);
  const touchSeq = useRef(0);
  const dismissedTouchId = useRef(0);
  const onFeedTouchStart = (event: GestureResponderEvent) => {
    const { pageX, pageY } = event.nativeEvent;
    const id = (touchSeq.current += 1);
    feedTouch.current = { id, pageX, pageY, focus: focusRequests.current };
  };
  const onFeedTouchMove = (event: GestureResponderEvent) => {
    const start = feedTouch.current;
    if (!start) return;
    const { pageX, pageY } = event.nativeEvent;
    if (Math.hypot(pageX - start.pageX, pageY - start.pageY) > GOAT_BOT_TAP_SLOP) {
      feedTouch.current = null;
    }
  };
  const onFeedTouchEnd = () => {
    const start = feedTouch.current;
    feedTouch.current = null;
    if (start && start.focus === focusRequests.current && dismissedTouchId.current !== start.id) {
      dismissedTouchId.current = start.id;
      composerPaneRef.current?.dismiss();
    }
  };
  const onFeedTouchCancel = () => {
    feedTouch.current = null;
  };
  // Native empty-space tap dismisses the keyboard once per touch sequence regardless of whether
  // onFeedTouchEnd or onBackgroundTap fires first, while respecting composer focus requests.
  const onNativeBackgroundTap = useCallback(() => {
    const start = feedTouch.current;
    feedTouch.current = null;
    if (start !== null && start.focus !== focusRequests.current) return;
    const id = start?.id ?? touchSeq.current;
    if (id !== 0 && dismissedTouchId.current === id) return;
    if (id !== 0) dismissedTouchId.current = id;
    composerPaneRef.current?.dismiss();
  }, []);
  const onUnreadViewable = unread.onViewable;
  const handleViewableItemsChanged = useCallback(
    ({ viewableItems }: { readonly viewableItems: ReadonlyArray<{ readonly index: number | null }> }) => {
      onUnreadViewable(
        viewableItems.flatMap((entry) => (entry.index === null ? [] : [entry.index])),
      );
    },
    [onUnreadViewable],
  );
  const onNewBelowScroll = newBelow.onScroll;
  const lastAtEndRef = useRef<boolean | null>(null);
  const handleFeedScroll = useCallback(
    (event: NativeSyntheticEvent<NativeScrollEvent>) => {
      const { contentOffset, contentSize, layoutMeasurement } = event.nativeEvent;
      measureList({
        offsetY: contentOffset.y,
        viewportHeight: layoutMeasurement.height,
        contentHeight: contentSize.height,
      });
      const atEnd = goatBotListAtEnd({
        offsetY: contentOffset.y,
        viewportHeight: layoutMeasurement.height,
        contentHeight: contentSize.height,
      });
      if (lastAtEndRef.current !== atEnd) {
        lastAtEndRef.current = atEnd;
        onNewBelowScroll(atEnd);
      }
      earlierHistoryScroll(event);
    },
    [earlierHistoryScroll, measureList, onNewBelowScroll],
  );
  const handleFeedContentSizeChange = useCallback(
    (_width: number, height: number) => measureList({ contentHeight: height }),
    [measureList],
  );
  const handleFeedLayout = useCallback(
    (event: LayoutChangeEvent) => {
      const { width, height } = event.nativeEvent.layout;
      if (width > 0) setFeedWidth(width);
      measureList({ viewportHeight: height });
    },
    [measureList],
  );
  const handleFooterLayout = useCallback(
    (event: LayoutChangeEvent) => measureList({ footerHeight: event.nativeEvent.layout.height }),
    [measureList],
  );
  const listEmptyComponent = useMemo(
    () => (
      <GoatBotEmptyChat
        title={title}
        taskView={taskId !== undefined}
        // A conversation that failed to load says so instead of looking empty.
        availability={session.historyFailed ? "error" : session.availability}
        historyLoading={session.historyLoading}
        refusedBy={session.refusedBy}
        isMember={member !== null}
        face={
          <GoatBotHeroFace
            activity={null}
            size={56}
            emoji={botEmoji}
            avatarImageUrl={botAvatarImageUrl}
            avatarSessionThreadId={botAvatarSession}
            avatarEnvironmentId={botAvatarEnvironmentId}
            imageCrop={botAvatarCrop}
            accent={accent}
            conversation={conversation}
          />
        }
        onSelectStarter={session.canSend ? draft : undefined}
      />
    ),
    [accent, botAvatarCrop, botAvatarEnvironmentId, botAvatarImageUrl, botAvatarSession, botEmoji, conversation, draft, member, session.availability, session.canSend, session.historyFailed, session.historyLoading, session.refusedBy, taskId, title],
  );
  const listFooterComponent = useMemo(
    () =>
      !taskId && session.homeConnected && session.activity && !session.liveStatus ? (
        <View>
          {/* Only the progress line is measured: its motion runs while it shows. */}
          <View testID="goat-bot-progress-line" onLayout={handleFooterLayout}>
            <GoatBotActivityLine
              activity={session.activity}
              botName={title}
              profilePhoto={profilePhoto}
              emoji={botEmoji}
              accent={accent}
              inView={footerInView}
            />
          </View>
        </View>
      ) : null,
    [accent, botEmoji, profilePhoto, footerInView, handleFooterLayout, session.activity, session.homeConnected, session.liveStatus, taskId, title],
  );
  const renderEarlier = (load: () => void) => historyControls ? (
    <ThreadFeedLoadEarlierControl {...historyControls} onLoadEarlier={load} />
  ) : null;
  // Keep the full RN list available for unsupported rows and handoffs from the native feed.
  const nativeBotFeed = (rnFeed: (landing?: { index: number; viewOffset: number }) => ReactElement) =>
    !goatBotNativeFeedViewAvailable() ||
    alertOpened ||
    props.attentionRequest !== undefined ||
    nativeFeedReleasedFor === sweepStatusKey ||
    needsRnHistory ? (
      rnFeed()
    ) : (
      <NativeChatFeed
        key={sweepStatusKey}
        fallback={rnFeed}
        contentInsetTop={feedTopOverlayOffset}
        handleRef={nativeFeedRef}
        items={unread.items}
        environmentId={session.historyEnvironmentId}
        threadId={session.threadId}
        streaming={streaming}
        streamingSources={session.streamingReplySources}
        captions={modelPolicy.captions}
        renderDocked={(item) => renderItem({ item })}
        onSelectThread={onSelectThread}
        onOpenEvent={onOpenEvent}
        resolveProposal={session.resolveProposal}
        released={nativeFeedReleasedFor === sweepStatusKey}
        onShownChange={setNativeFeedShown}
        onPinnedChange={(pinned) => {
          earlierHistory.onNativePinnedChange(pinned);
          onNewBelowScroll(pinned);
        }}
        onViewableIndexes={onUnreadViewable}
        onBackgroundTap={onNativeBackgroundTap}
        canPage={canPage}
        renderEarlier={renderEarlier}
        history={historyControls && { ...historyControls, onLoadEarlier: earlierHistory.loadEarlier }}
        pullRefresh={effectivePullRefresh}
        footer={listFooterComponent}
      />
    );
  return (
    <GoatBotFilesProvider
      environmentId={session.historyEnvironmentId}
      threadId={session.threadId}
      replies={fileReplies}
      opener={opener}
    >
      <KeyboardAvoidingView
        className="flex-1 bg-screen"
        automaticOffset
        behavior="padding"
        onLayout={(event) => setPaneWidth(event.nativeEvent.layout.width)}
      >
        {Platform.OS === "ios" ? (
          <GoatBotHeaderFace
            activity={session.activity ?? null}
            title={title}
            emoji={botEmoji}
            avatarImageUrl={botAvatarImageUrl}
            avatarSessionThreadId={botAvatarSession}
            avatarEnvironmentId={botAvatarEnvironmentId}
            imageCrop={botAvatarCrop}
            accent={accent}
            onPress={taskId ? undefined : openHome}
            onNewChat={onNewChat}
            newChatDisabled={newChatDisabled}
            trailingItemCount={(reopenChat ? 1 : 0) + (findKey !== null ? 1 : 0)}
            conversation={conversation}
          />
        ) : null}
        <BotFindHeaderButton findKey={findKey} reopenChat={reopenChat} />
        <View style={{ paddingTop: topChromeInset }}>
          <MobileBotWork
            taskId={taskId}
            open={homeOpen}
            onOpenChange={changeHomeOpen}
            focus={homeFocus}
            // iOS reports the sheet's dismissal; Android is handled once the closed sheet commits.
            onDismissed={sheetGone}
            heroFace={
              <GoatBotHeroFace
                activity={session.activity ?? null}
                emoji={botEmoji}
                avatarImageUrl={botAvatarImageUrl}
                avatarSessionThreadId={botAvatarSession}
                avatarEnvironmentId={botAvatarEnvironmentId}
                imageCrop={botAvatarCrop}
                accent={accent}
                conversation={conversation}
              />
            }
            chipFace={
              Platform.OS === "android" ? (
                <GoatBotChipFace
                  activity={session.activity ?? null}
                  emoji={botEmoji}
                  avatarImageUrl={botAvatarImageUrl}
                  avatarSessionThreadId={botAvatarSession}
                  avatarEnvironmentId={botAvatarEnvironmentId}
                  imageCrop={botAvatarCrop}
                  accent={accent}
                  conversation={conversation}
                />
              ) : null
            }
            chipTrailing={<BotFindChipButton findKey={findKey} reopenChat={reopenChat} />}
            onBack={canGoBack ? onAndroidBack : canGoBackIosTask ? onIosTaskBack : undefined}
            onNewChat={onNewChat}
            newChatDisabled={newChatDisabled}
            visible={props.visible}
            seen={props.seen ?? props.visible}
            onOpenTask={onSelectTask}
            onOpenThread={onSelectThread}
            member={
              member
                ? {
                    botId: member.botId,
                    environmentId: member.environmentId,
                    threadId: member.sessionThreadId,
                    name: member.name,
                    defaultModelSelection: member.defaultModelSelection,
                  }
                : null
            }
            turnsWaiting={session.turnsWaiting}
            botName={title}
            botAvatar={botEmoji}
            botAccent={accent}
            main={props.main ?? null}
            onDraft={session.canSend ? draft : undefined}
            onEditBot={
              editing.openEdit === undefined
                ? undefined
                : () => {
                    editOnDismiss.current = true;
                    setHomeOpen(false);
                  }
            }
            onOpenSettings={
              taskId
                ? undefined
                : (page) => {
                    settingsOnDismiss.current = page;
                    setHomeOpen(false);
                  }
            }
            notesRefreshKey={goatBotNotesRefreshKey(session.rows)}
            workRevision={session.workRevision}
            taskChips={session.taskChips}
            renderTaskApprovals={taskId && ApprovalCards ? renderApprovals : undefined}
            chatTasks={chatTasks}
            chatWork={session.keptWork}
            taskCardInfo={taskCard?.card ?? null}
            taskTitle={props.taskTitle}
            taskCard={
              taskCard ? (
                <GoatBotTaskRow card={taskCard.card} statusHidden onSelectThread={onSelectThread} />
              ) : null
            }
          />
        </View>
        {member === null && !taskId ? <PoolFailoverBanner environmentId={session.historyEnvironmentId} /> : null}
        {member?.state === "deleted" ? (
          <MobileDeletedBotBanner member={member} onRestore={props.onRestoreMember} />
        ) : null}
        {editing.editSheet}
        {hasBanner ? (
          <View
            accessibilityRole="alert"
            className="gap-2 border-b border-border px-4 py-3"
            style={{ paddingTop: 12 }}
          >
            <Text className="text-sm text-foreground-muted">
              {session.refusedBy !== null
                ? goatBotRefusedText(session.refusedBy)
                : session.availability === "home_offline"
                  ? session.homeKnown
                    ? `${mainName} runs on ${session.homeLabel}, which isn't connected.`
                    : `${mainName}'s home (${session.homeLabel}) isn't a computer this app knows.`
                  : session.availability === "error"
                    ? (session.error ?? copy.error)
                    : copy[session.availability]}
            </Text>
            {session.availability === "home_offline" && moveTarget ? (
              <Pressable
                accessibilityRole="button"
                disabled={homeSettings.busy}
                onPress={() => {
                  if (moveTarget) homeSettings.changeHome(moveTarget.environmentId);
                }}
                className="min-h-[44px] android:min-h-[48px] self-start justify-center rounded-lg border border-border px-3 py-2"
              >
                <Text className="text-sm text-foreground">
                  Move {mainName} to {moveTarget.label}
                </Text>
              </Pressable>
            ) : null}
            {(session.availability === "offline" || session.availability === "home_offline") &&
            switchTarget !== null &&
            !(session.availability === "home_offline" && moveTarget) ? (
              <Pressable
                accessibilityRole="button"
                testID="goat-bot-switch-computer"
                onPress={() => homeSettings.switchBotComputer(switchTarget.environmentId)}
                className="min-h-[44px] android:min-h-[48px] self-start justify-center rounded-lg border border-border px-3 py-2"
              >
                <Text className="text-sm text-foreground">
                  {gt("Switch to {name}", { name: switchTarget.label })}
                </Text>
              </Pressable>
            ) : null}
            {session.availability === "error" || session.availability === "legacy_active" ? (
              <Pressable
                accessibilityRole="button"
                onPress={session.onRetryAvailability}
                className="min-h-[44px] android:min-h-[48px] self-start justify-center rounded-lg border border-border px-3 py-2"
              >
                <Text className="text-sm text-foreground">Try again</Text>
              </Pressable>
            ) : null}
          </View>
        ) : null}
        {homeError ? (
          <Text
            accessibilityRole="alert"
            className="px-4 py-2 text-sm text-danger-foreground"
            style={hasBanner ? undefined : { paddingTop: 8 }}
          >
            {homeError}
          </Text>
        ) : null}
        {showChatSwitcher && chatBot && chatTabs ? (
          <MobileBotChatSwitcher bot={chatBot} tabs={chatTabs} hostSupports={session.chatTabsSupported} />
        ) : null}
        <MobileGoatBotAlertRequest
          requestId={attentionIndex < 0 ? props.attentionRequest : undefined}
          environmentId={session.historyEnvironmentId}
          botId={member?.botId}
          taskId={taskId}
        />
        {member === null && !taskId ? (
          <MobileProactiveBriefingCard
            environmentId={session.historyEnvironmentId}
            botId={mainBotId}
            onSelectThread={onSelectThread}
          />
        ) : null}
        <View
          testID="goat-bot-feed"
          style={[{ flex: 1 }, chatColumnStyle]}
          onTouchStart={onFeedTouchStart}
          onTouchMove={onFeedTouchMove}
          onTouchEnd={onFeedTouchEnd}
          onTouchCancel={onFeedTouchCancel}
        >
          <ThreadMediaVisibleContext value={props.visible && props.foreground !== false}>
            <MarkdownImageAvailableWidthContext value={markdownImageAvailableWidth}>
              {nativeBotFeed((landing) => (
                <LegendList
              renderScrollComponent={NativeScrollView}
              alwaysBounceVertical
              // A tap near the transparent header lands on the status bar; scrolling to the oldest row loses the reader's place.
              scrollsToTop={false}
              {...(effectivePullRefresh
                ? {
                    refreshing: effectivePullRefresh.refreshing,
                    onRefresh: effectivePullRefresh.onRefresh,
                  }
                : {})}
              // Bot rows hold stateful disclosures, approvals, and media; keep remount-on-reuse explicit to silence LegendList's default warning.
              recycleItems={false}
              style={{ flex: 1 }}
              ref={listRef}
              data={unread.items}
              keyExtractor={rowKey}
              getItemType={goatBotChatItemType}
              estimatedItemSize={GOAT_BOT_ESTIMATED_ITEM_SIZE}
              drawDistance={GOAT_BOT_DRAW_DISTANCE}
              onViewableItemsChanged={handleViewableItemsChanged}
              renderItem={renderItem}
              // Rows are memoized by key, data and this: a new accent must reach the avatars already shown,
              // the "New" line must learn when to take VoiceOver focus, and an event line where its
              // routine or task now opens.
              extraData={listExtraData}
              initialScrollAtEnd={!landing}
              initialScrollIndex={landing}
              maintainScrollAtEnd={!earlierHistory.readingAboveEnd}
              maintainScrollAtEndThreshold={GOAT_BOT_AT_END_FRACTION}
              alignItemsAtEnd
              keyboardShouldPersistTaps="handled"
              // A downward drag takes the keyboard with it on iOS; Android puts it away on any drag.
              keyboardDismissMode={Platform.OS === "ios" ? "interactive" : "on-drag"}
              // A manual contentInset would zero UIKit's header inset and its scroll-edge region.
              contentInsetAdjustmentBehavior="automatic"
              // Let short end scrolls reach the negative offset of the automatic header inset.
              contentInsetStartAdjustment={feedTopOverlayOffset}
              scrollToOverflowEnabled={feedTopOverlayOffset > 0}
              contentContainerStyle={GOAT_BOT_LIST_CONTENT_STYLE}
              scrollEventThrottle={32}
              onScroll={handleFeedScroll}
              onScrollBeginDrag={earlierHistory.onScrollBeginDrag}
              onScrollEndDrag={earlierHistory.onScrollEndDrag}
              onMomentumScrollBegin={earlierHistory.onMomentumScrollBegin}
              onMomentumScrollEnd={earlierHistory.onMomentumScrollEnd}
              onLoad={earlierHistory.onLoad}
              {...(earlierHistory.maintainVisibleContentPosition
                ? { maintainVisibleContentPosition: earlierHistory.maintainVisibleContentPosition }
                : {})}
              onContentSizeChange={handleFeedContentSizeChange}
              onLayout={handleFeedLayout}
              ListEmptyComponent={listEmptyComponent}
              ListHeaderComponent={renderEarlier(earlierHistory.loadEarlier)}
                  ListFooterComponent={listFooterComponent}
                />
              ))}
            </MarkdownImageAvailableWidthContext>
          </ThreadMediaVisibleContext>
          {unread.pill !== null ? (
            <View
              pointerEvents="box-none"
              style={{ position: "absolute", left: 0, right: 0, top: feedTopOverlayOffset }}
            >
              <GoatBotUnreadPill
                count={unread.pill}
                onPress={() => {
                  triggerGoatBotSelectionHaptic();
                  unread.jump();
                  const index = unread.dividerIndex;
                  const scrollRn = () =>
                    withRnList(
                      () =>
                        void listRef.current?.scrollToIndex({
                          index,
                          viewPosition: 0,
                          viewOffset: feedTopOverlayOffset,
                          animated: !reducedMotion,
                        }),
                    );
                  if (nativeFeedShown && nativeFeedRef.current && !screenReaderEnabled) {
                    const jumpVisit = visitKey;
                    const jumpSeq = (unreadJumpSeq.current += 1);
                    void nativeFeedRef.current
                      .scrollToRow("unread-divider", "top", !reducedMotion)
                      .then(
                        (scrolled) => {
                          if (!scrolled && visitKeyRef.current === jumpVisit && unreadJumpSeq.current === jumpSeq) {
                            scrollRn();
                          }
                        },
                        () => {
                          if (visitKeyRef.current === jumpVisit && unreadJumpSeq.current === jumpSeq) {
                            scrollRn();
                          }
                        },
                      );
                    return;
                  }
                  scrollRn();
                }}
                onDismiss={unread.settle}
              />
            </View>
          ) : null}
          {newBelow.count > 0 ? (
            <View
              pointerEvents="box-none"
              style={{ position: "absolute", left: 0, right: 0, bottom: 0 }}
            >
              <GoatBotNewBelowPill count={newBelow.count} onPress={scrollToNewest} />
            </View>
          ) : null}
          {activeSweepLabel !== null ? (
            <GoatBotConnectionSweep
              label={activeSweepLabel}
              inView={props.visible && props.foreground !== false && !opener.covered}
            />
          ) : null}
          <BotConversationFind
            environmentId={session.historyEnvironmentId}
            threadId={session.threadId}
            items={unread.items}
            onScreen={props.visible && props.foreground !== false && !opener.covered && !homeOpen}
            top={feedTopOverlayOffset}
            onRevealIndex={revealFindIndex}
            openThread={(environmentId, threadId) => onSelectThread({ environmentId, id: ThreadId.make(threadId) })}
          />
        </View>
        <GoatBotComposerPane
          draftScope={session.draftScope}
          key={`${generation}:${denied ? "refused" : "composer"}`}
          recovery={recovery}
          denied={denied}
          requestedTaskId={props.taskId}
          ref={composerPaneRef}
          title={title}
          visible={props.visible}
          foreground={props.foreground}
          openerCovered={opener.covered}
          settingsOwnerId={session.settingsOwnerId}
          homeOpen={homeOpen}
          member={member}
          taskId={taskId}
          historyEnvironmentId={session.historyEnvironmentId}
          threadId={session.threadId}
          sendEnvironmentId={session.sendEnvironmentId}
          sendThreadId={session.sendThreadId}
          providerInstanceId={session.chatShell?.modelSelection?.instanceId ?? null}
          runtimeMode={session.chatShell?.runtimeMode ?? null}
          onUpdateRuntimeMode={
            !refreshingRoster && session.historyEnvironmentId && session.threadId ? changeRuntimeMode : undefined
          }
          canSend={session.canSend}
          canType={session.canType}
          connecting={isConnecting || refreshingRoster}
          chatThreadId={chatTabs?.chatThreadId ?? null}
          holdsDraft={modelPolicy.holdsDraft}
          attachmentSupport={support}
          modelMenu={modelMenu}
          taskChips={session.taskChips}
          paddingStyle={[composerPaddingStyle, chatColumnStyle]}
          triggerBots={triggerBots}
          currentBotId={currentBotId}
          onSend={recipients.sendMessage}
          onRouted={recipients.openRoutedChat}
          onAnswer={onAnswer}
          turnStop={turnStop.composer}
          onSent={showSent}
          onClearUnread={clearUnread}
          onClearSession={
            !session.relayed && taskId === undefined && session.sendEnvironmentId !== null && session.sendThreadId !== null
              ? () => {
                  const envId = session.sendEnvironmentId;
                  const targetThreadId = session.sendThreadId;
                  if (envId === null || targetThreadId === null) return;
                  void clearMobileSession({
                    environmentId: envId,
                    threadId: String(targetThreadId),
                    reason: "bot_session_reset",
                  }).then((res) => {
                    if (!res.ok) {
                      Alert.alert(gt("Could not reset the bot session"), res.message);
                    }
                  });
                }
              : undefined
          }
          onResetBotMemory={
            !session.relayed && taskId === undefined && session.sendEnvironmentId !== null
              ? () => {
                  const envId = session.sendEnvironmentId;
                  if (envId === null) return;
                  const botId = String(member?.botId ?? props.main?.botId ?? "goat");
                  const botName = member?.name ?? title;
                  confirmResetMobileBotMemory(gt, {
                    botName,
                    onConfirm: () => {
                      void resetMobileBotMemory({ environmentId: envId, botId }).then((res) => {
                        Alert.alert(
                          gt("Reset bot memory"),
                          res.ok
                            ? gt("Bot memory reset. Active sessions will start fresh without prior memory.")
                            : res.message,
                        );
                      });
                    },
                  });
                }
              : undefined
          }
          onFocusRequested={onFocusRequested}
        >
          {!taskId && session.liveStatus ? (
            <MobileBotLiveStatusFooter
              status={session.liveStatus}
              botName={title}
              inView={props.visible && props.foreground !== false && !opener.covered}
              activeWork={session.activeWork}
              onOpenActiveWork={openActiveWork}
              onOpenWork={openHome}
            />
          ) : null}
          {QuestionCards && props.visible && !props.taskId && session.homeConnected &&
          session.historyEnvironmentId && session.threadId ? (
            <Suspense fallback={null}>
              <QuestionCards
                key={JSON.stringify([session.historyEnvironmentId, session.threadId])}
                environmentId={session.historyEnvironmentId}
                threadId={session.threadId}
              />
            </Suspense>
          ) : null}
          {(taskId === undefined || session.taskChips.has(taskId)) && renderApprovals()}
          {editing.nameRow}
          {props.templateRetry}
          {modelPolicy.dock}
          <GoatBotDeferredSwitch
            environmentId={session.historyEnvironmentId}
            threadId={session.threadId}
            shell={session.chatShell ?? null}
            next={modelMenu?.next ?? null}
            onStopTurn={turnStop.stopTarget}
            stopping={turnStop.stopping}
            mayStop={session.canSend}
          />
          <GoatBotQueuedSendNow
            environmentId={session.historyEnvironmentId}
            threadId={session.threadId}
            shell={session.chatShell ?? null}
            onSendNow={props.onSendQueuedNow ?? null}
            maySend={session.canSend}
          />
        </GoatBotComposerPane>
        {mediaPreview !== null ? (
          <Suspense fallback={null}>
            <LazyGoatBotMediaPreviewModal
              source={mediaPreview}
              onRequestClose={() => setMediaPreview(null)}
            />
          </Suspense>
        ) : null}
      </KeyboardAvoidingView>
    </GoatBotFilesProvider>
  );
}
