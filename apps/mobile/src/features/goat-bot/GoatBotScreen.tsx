import { useMobileBotTemplateDraft } from "./useMobileBotTemplateDraft";
import { GoatBotProposalCard } from "./GoatBotProposalCard";
import { MobileGoatBotAlertRequest, useMobileAttentionScroll } from "./mobileGoatBotAlertRoute";
import { MemoryReportLink } from "../settings/SettingsMemoryRouteScreen";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import {
  goatBotAccent,
  goatBotEventSubjectSpan,
  goatBotName,
  goatBotNotesRefreshKey,
  goatBotRefusedText,
  hasGoatBotMarkdown,
  type GoatBotAccent,
  type GoatBotReplyRepository,
  type GoatBotRow,
} from "@goat/client-runtime/goatBot";
import {
  ChannelQuestionId,
  ChannelTaskId,
  CommandId,
  ProviderInstanceId,
  ThreadId,
  type EnvironmentId,
  type GoatBotEventSubject,
  type RuntimeMode,
} from "@goat/contracts";
import { HeaderHeightContext } from "@react-navigation/elements";
import { StackActions, useNavigation } from "@react-navigation/native";
import { lazy, memo, Suspense, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { mediaMimeTypeFromExtension } from "@goat/shared/mediaPreview";
import {
  Alert,
  type GestureResponderEvent,
  Keyboard,
  Platform,
  Pressable,
  Text,
  View,
} from "react-native";
import {
  KeyboardAvoidingView,
  useReanimatedKeyboardAnimation,
} from "react-native-keyboard-controller";
import { useAnimatedStyle } from "react-native-reanimated";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import type { ComposerEditorHandle } from "../../native/GoatComposerEditor";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { useReduceMotionEnabled } from "../../lib/appState";
import { useDelayedStatus } from "../../lib/useDelayedStatus";
import {
  GoatBotAttachButton,
  goatBotAttachmentPaste,
} from "./GoatBotComposerAttachments";
import type { FilePreviewSource } from "../../components/FilePreviewModal.types";

const LazyGoatBotUserAttachments = lazy(() =>
  import("./GoatBotUserAttachments").then((module) => ({
    default: module.GoatBotUserAttachments,
  })),
);
const LazyGoatBotMediaPreviewModal = lazy(() =>
  import("./GoatBotUserAttachments").then((module) => ({
    default: module.GoatBotMediaPreviewModal,
  })),
);

function hasGoatBotMediaAttachment(
  attachments: ReadonlyArray<{ readonly type: string; readonly name: string }>,
): boolean {
  return attachments.some((file) => {
    if (file.type === "image") return true;
    const dot = file.name.lastIndexOf(".");
    if (dot < 0) return false;
    const mime = mediaMimeTypeFromExtension(file.name.slice(dot));
    return mime !== null && (mime.startsWith("image/") || mime.startsWith("video/"));
  });
}
import { GoatBotComposer } from "./GoatBotComposer";
import { GoatBotConnectionSweep } from "./GoatBotConnectionSweep";
import { MobileBotChatSwitcher, useMobileBotChatTabs, type MobileBotChatTabRun } from "./MobileBotChatSwitcher";
import { GoatBotComposerMenu } from "./GoatBotComposerMenu";
import { GoatBotEmptyChat } from "./GoatBotEmptyChat";
import { GOAT_BOT_NEW_ROUTINE_DRAFT } from "./goatBotDraftRequests";
import { useGoatBotDraftAttachments } from "./useGoatBotDraftAttachments";
import { useGoatBotDraftOwner } from "./useGoatBotDraftOwner";
import { useGoatBotTriggerSources } from "./useGoatBotTriggerSources";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import {
  startOpeningDetail,
  useSelectWorkspaceDetail,
} from "../workspace/useSelectWorkspaceDetail";
import { botThreadDetail, openBotThreadAction } from "./goatBotThreadNavigation";
import { useMobileGoatBotHomeSettings } from "./useMobileGoatBotHomeSettings";
import { useSafeGT } from "../../i18n/safeGT";
import { useMobileGoatBotSession } from "./useMobileGoatBotSession";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { uuidv4 } from "../../lib/uuid";
import { GoatBotDayStamp } from "./GoatBotDayStamp";
import { GoatBotChipFace, GoatBotHeaderFace } from "./GoatBotFace";
import { GoatBotHeroFace } from "./GoatBotHeroFace";
import { GoatBotLinkedText } from "./GoatBotLinkedText";
import { GoatBotMarkdown } from "./GoatBotMarkdown";
import {
  GoatBotActivityLine,
  GoatBotBotCaption,
  GoatBotUpdateLabel,
  GoatBotPersonCaption,
  GoatBotPersonPill,
  GoatBotQuestionCard,
  GoatBotReplyQuote,
  goatBotRowGap,
  goatBotTime,
} from "./GoatBotMessageParts";
import {
  GoatBotAnsweringChip,
  type GoatBotAnswerTarget,
  useGoatBotAnswering,
} from "./GoatBotAnsweringChip";
import { GoatBotDeferredSwitch } from "./GoatBotDeferredSwitch";
import { goatBotModelPillMenu } from "./goatBotModelPillMenu";
import { useGoatBotSettingsSheet } from "./useGoatBotSettingsSheet";
import { GoatBotReplyCards } from "./GoatBotReplyCards";
import { GoatBotHtmlRenderRow } from "./GoatBotHtmlRender";
import { MobileBotLiveStatusFooter } from "./MobileBotLiveStatusFooter";
import { mobileActiveWorkTarget, type MobileBotActiveWork } from "./mobileBotLiveStatus";
import { useMobileBotEditing } from "./MobileNewBotNameRow";
import { chatFilesScope, GoatBotFilesProvider, GoatBotReplyFiles } from "./GoatBotReplyFiles";
import { useBotFileOpener } from "./MobileBotFileViewer";
import { GoatBotStepsAbove, GoatBotStepsMark } from "./GoatBotStepsMark";
import { useGoatBotActivityMarks } from "./useGoatBotActivityMarks";
import { GoatBotTaskRow } from "./GoatBotTaskRow";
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
import { type MobileBotHomeFocus, useGoatBotEventTargets } from "./useGoatBotEventTargets";
import { goatBotChatRows, goatBotRenderKey, goatBotVisualScope } from "./goatBotChatRows";
import { goatBotComposerBottomPadding } from "./goatBotComposerInsets";
import {
  GOAT_BOT_AT_END_FRACTION,
  GOAT_BOT_LIST_PADDING,
  goatBotFooterInView,
  goatBotListAtEnd,
} from "./goatBotListEnd";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { MobileBotWork } from "./MobileBotWork";
import type { MobileBotSettingsPage } from "./mobileBotSuggestions";
import { botApprovalRenderer } from "./botApprovalRenderer";
import { MobileDeletedBotBanner } from "./MobileDeletedBotBanner";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";
import { availabilityCopy } from "./goatBotAvailabilityCopy";
import { GoatBotReplyExecutionCaption } from "./GoatBotModelDock";
import { useGoatBotScreenModelPolicy } from "./useGoatBotScreenModelPolicy";
import type { GoatBotScreenProps, ThreadSelection } from "./goatBotScreenProps";

const rowKey = (item: GoatBotChatItem) => goatBotRenderKey(item);
type TaskRow = Extract<GoatBotRow, { kind: "task" }>;
type ListMetrics = Parameters<typeof goatBotFooterInView>[0];
// How far a touch on the chat may move and still count as a tap, as in a coding thread's feed.
const GOAT_BOT_TAP_SLOP = 8;
// Short hysteresis delay so instant warm reconnects do not blink the horizontal sweep bar.
const GOAT_BOT_CONNECTING_SWEEP_DELAY_MS = 250;

/** Puts the keyboard away: the message box is a native editor, so it is blurred by its handle. */
function dismissGoatBotComposer(editor: ComposerEditorHandle | null) {
  editor?.blur();
  Keyboard.dismiss();
}

export const GoatBotTimelineRow = memo(function GoatBotTimelineRow(props: {
  readonly row: GoatBotRow;
  readonly canSend: boolean;
  /** Sends an answer, to the task whose question offered it when the row names one. */
  readonly onSend: (
    answer: string,
    taskId?: ChannelTaskId,
    questionId?: ChannelQuestionId,
  ) => boolean;
  /** A question's Something else: the message box answers it, or takes a plain message. */
  readonly onSomethingElse?: ((target: GoatBotAnswerTarget | null) => void) | undefined;
  readonly onRetry: (key: string) => void;
  readonly onDiscard?: (key: string) => void;
  readonly onSelectThread: (thread: ThreadSelection) => void;
  readonly resolveProposal?: Parameters<typeof GoatBotProposalCard>[0]["resolve"];
  /** Where an event line's routine or task opens; undefined leaves the line plain. */
  readonly onOpenEvent?: ((subject: GoatBotEventSubject) => (() => void) | undefined) | undefined;
  /** The environment whose bot history is shown; thread links in bot text open there. */
  readonly environmentId?: EnvironmentId | null;
  /** The shown conversation's thread, where a page the bot made (html.render) lives. */
  readonly threadId?: string | null;
  /** Who the conversation belongs to; its name heads each run of bot messages. */
  readonly botName?: string;
  /** The bot's profile avatar, shown beside its name. */
  readonly botEmoji?: string | null | undefined;
  /** A member bot's color, on its avatar beside an update; messages and controls stay neutral. */
  readonly accent?: GoatBotAccent | null | undefined;
  /** The reply is still arriving; it reads as a document only once it has finished. */
  readonly streaming?: boolean | undefined;
  /** S5c-C2: what this reply ran on (confirmed facts only) and the caption's locale. */
  readonly execution?: { readonly text: string; readonly locale: "en" | "ko" } | undefined;
  readonly onPressMediaPreview?: ((source: FilePreviewSource) => void) | undefined;
}) {
  const { row } = props;
  const botName = props.botName ?? "GOAT Bot";
  const bodyText = useScaledTextRole("body");
  const [nowMs] = useState(() => Date.now());
  if (row.kind === "day") {
    return <GoatBotDayStamp at={row.at} nowMs={nowMs} formatTime={goatBotTime} />;
  }
  if (row.kind === "html-render") {
    return (
      <GoatBotHtmlRenderRow
        row={row}
        environmentId={props.environmentId ?? null}
        threadId={props.threadId ?? null}
      />
    );
  }
  if (row.kind === "event") {
    if (row.botProposal) {
      return <GoatBotProposalCard card={row.botProposal} resolve={props.resolveProposal} />;
    }
    const subject = row.subject;
    const span = goatBotEventSubjectSpan(row);
    const open =
      subject === undefined || span === undefined ? undefined : props.onOpenEvent?.(subject);
    if (subject === undefined || span === undefined || open === undefined) {
      return (
        <Text accessibilityRole="text" className="my-2 text-center text-xs text-foreground-muted">
          {row.text}
        </Text>
      );
    }
    // The whole line is the target, so a thumb need not find the name in small type.
    return (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`${row.text}. Open ${subject.kind} ${subject.name}`}
        onPress={open}
        className="min-h-[44px] justify-center"
      >
        <Text className="text-center text-xs text-foreground-muted">
          {span.before}
          <Text className="text-foreground underline">{span.name}</Text>
          {span.after}
        </Text>
      </Pressable>
    );
  }
  const marginTop = goatBotRowGap(row.groupPosition);
  if (row.kind === "task") {
    // Only a server without task threads keeps work cards in the chat: nothing else lists them.
    return (
      <View className="gap-1.5" style={{ marginTop }}>
        <GoatBotTaskRow card={row.card} onSelectThread={props.onSelectThread} />
        <GoatBotBotCaption at={row.createdAt} groupPosition={row.groupPosition} />
      </View>
    );
  }
  if (row.kind === "user") {
    const time = goatBotTime(row.createdAt);
    return (
      <View className="items-end gap-1" style={{ marginTop }}>
        <GoatBotPersonPill>
          <View className="gap-1">
            {row.text ? (
              <Text
                selectable
                accessibilityLabel={time ? `You, ${time}: ${row.text}` : `You: ${row.text}`}
                className="text-goat-person-message-foreground"
                style={bodyText}
              >
                {row.text}
              </Text>
            ) : null}
            {row.attachments && row.attachments.length > 0 ? (
              props.environmentId != null &&
              props.onPressMediaPreview !== undefined &&
              hasGoatBotMediaAttachment(row.attachments) ? (
                <Suspense
                  fallback={row.attachments.map((file) => (
                    <Text
                      key={file.id}
                      numberOfLines={1}
                      className="text-goat-person-message-foreground"
                      style={{ opacity: 0.85, ...bodyText }}
                    >
                      {(file.type === "image" ? "Photo · " : "File · ") + file.name}
                    </Text>
                  ))}
                >
                  <LazyGoatBotUserAttachments
                    environmentId={props.environmentId}
                    messageId={row.id}
                    attachments={row.attachments}
                    bodyTextStyle={bodyText}
                    onPressPreview={props.onPressMediaPreview}
                  />
                </Suspense>
              ) : (
                row.attachments.map((file) => (
                  <Text
                    key={file.id}
                    numberOfLines={1}
                    className="text-goat-person-message-foreground"
                    style={{ opacity: 0.85, ...bodyText }}
                  >
                    {(file.type === "image" ? "Photo · " : "File · ") + file.name}
                  </Text>
                ))
              )
            ) : null}
          </View>
        </GoatBotPersonPill>
        <GoatBotPersonCaption
          row={row}
          botName={botName}
          canSend={props.canSend}
          onRetry={props.onRetry}
          onDiscard={props.onDiscard}
        />
      </View>
    );
  }
  const renderText = (text: string, repository?: GoatBotReplyRepository | null) =>
    hasGoatBotMarkdown(text) ? (
      <GoatBotMarkdown
        text={text}
        repository={repository}
        failed={row.tone === "failure"}
        environmentId={props.environmentId ?? null}
        onSelectThread={props.onSelectThread}
        streaming={props.streaming}
        visualScopeId={goatBotVisualScope(row)}
        onVisualFollowUp={props.canSend ? (prompt) => void (prompt.trim() && props.onSend(prompt.trim())) : undefined}
      />
    ) : (
      <Text
        selectable
        className={row.tone === "failure" ? "text-danger-foreground" : "text-foreground"}
        style={bodyText}
        accessibilityLabel={row.tone === "failure" ? `Failed: ${text}` : undefined}
      >
        <GoatBotLinkedText text={text} repository={repository} />
      </Text>
    );
  const memory = row.memory ? <MemoryReportLink reference={row.memory} /> : null;
  return (
    <View className="gap-1.5" style={{ marginTop }}>
      {row.firstInGroup && row.proactive ? (
        <GoatBotUpdateLabel
          at={row.createdAt}
          name={botName}
          emoji={props.botEmoji}
          accent={props.accent}
        />
      ) : null}
      {row.replyTo ? <GoatBotReplyQuote text={row.replyTo} /> : null}
      {row.options.length > 0 || row.answer !== undefined ? (
        <GoatBotQuestionCard
          row={row}
          canAnswer={props.canSend}
          onPick={(answer) =>
            props.onSend(
              answer,
              row.answerTaskId === undefined ? undefined : ChannelTaskId.make(row.answerTaskId),
              row.answerQuestionId === undefined
                ? undefined
                : ChannelQuestionId.make(row.answerQuestionId),
            )
          }
          onSomethingElse={
            props.onSomethingElse
              ? () =>
                  props.onSomethingElse?.(
                    row.answerTaskId === undefined
                      ? null
                      : {
                          rowId: row.id,
                          taskId: ChannelTaskId.make(row.answerTaskId),
                          ...(row.answerQuestionId === undefined
                            ? {}
                            : { questionId: ChannelQuestionId.make(row.answerQuestionId) }),
                          question: row.text,
                        },
                  )
              : undefined
          }
        >
          {renderText(row.text)}
          {memory}
        </GoatBotQuestionCard>
      ) : (
        <>
          <GoatBotReplyCards
            text={row.text}
            renderText={renderText}
            footer={memory}
            groupPosition={row.groupPosition}
            collapsible
            streaming={props.streaming}
          />
        </>
      )}
      <GoatBotReplyFiles text={row.text} />
      {props.execution ? <GoatBotReplyExecutionCaption text={props.execution.text} locale={props.execution.locale} /> : null}
      <GoatBotBotCaption at={row.createdAt} groupPosition={row.groupPosition} />
    </View>
  );
});

export function GoatBotScreen(props: GoatBotScreenProps) {
  const member = props.member ?? null;
  const conversation = member
    ? { environmentId: member.environmentId, threadId: member.sessionThreadId }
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
  );
  const onChatTab = session.onChatTab;
  useEffect(() => {
    chatTabRun.current = onChatTab;
  }, [onChatTab]);
  const title = goatBotName(member ?? props.main ?? null);
  const gt = useSafeGT();
  const editing = useMobileBotEditing(member, mainName);
  const copy = availabilityCopy(mainName, title, gt);
  const botEmoji = member ? (member.avatar ?? mobileGoatBotMemberPicture(member)) : props.main?.avatar;
  // A member bot's color says who speaks: its faces and the avatar beside its updates. The person's
  // messages, Send and picked answers stay in the theme's neutrals in every chat.
  // Kept while the role and colour stay the same, so the list redraws its rows only when they change.
  const accentRole = member?.role;
  const accentColor = member?.color?.toUpperCase();
  const accent = useMemo(
    () =>
      accentRole === undefined ? null : goatBotAccent({ role: accentRole, color: accentColor }),
    [accentRole, accentColor],
  );
  const taskId = session.supportsTaskThreads ? props.taskId : undefined;
  const homeSettings = useMobileGoatBotHomeSettings();
  const moveTarget = homeSettings.moveTarget;
  const switchTarget = homeSettings.failoverTarget ?? null;
  const selectDetail = useSelectWorkspaceDetail();
  const navigation = useNavigation();
  const selectThread = useCallback(
    (thread: ThreadSelection) => {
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
    (taskId: ChannelTaskId, taskTitle?: string) =>
      navigation.dispatch(
        StackActions.push("GoatBot", {
          taskId,
          ...(member ? { botId: member.botId } : {}),
          ...(taskTitle ? { taskTitle } : {}),
        }),
      ),
    [navigation, member],
  );
  const insets = useSafeAreaInsets();
  const composerPadding = goatBotComposerBottomPadding(
    props.floatingTabs
      ? { bottomSafeArea: props.floatingTabs.bottomSafeArea, floatingTabs: true }
      : { bottomSafeArea: insets.bottom, floatingTabs: false },
  );
  // The padding follows the keyboard frame by frame on the UI thread, in step with the
  // KeyboardAvoidingView lift, so the composer never jumps when the keyboard opens or closes.
  const keyboard = useReanimatedKeyboardAnimation();
  const composerPaddingStyle = useAnimatedStyle(() => ({
    paddingBottom:
      composerPadding.closed +
      (composerPadding.open - composerPadding.closed) * keyboard.progress.value,
  }));
  // A glass header is transparent: the list reaches under it and UIKit insets it, so the header's
  // scroll-edge effect covers the rows. Anything pinned above the list starts below that header.
  // An opaque header already sits above the content.
  const headerHeight = useContext(HeaderHeightContext) ?? insets.top + IOS_NAV_BAR_HEIGHT;
  // Transient connecting uses the zero-shift horizontal sweep below the cached chat instead of a flow banner.
  const isConnecting = session.availability === "connecting" && session.refusedBy === null;
  const hasBanner =
    session.availability !== "ready" && !isConnecting && !modelPolicy.replacesBanner;
  const homeError = homeSettings.error;
  const topInset = Platform.OS === "ios" && NATIVE_LIQUID_GLASS_SUPPORTED ? headerHeight : 0;
  // Android hides the native header and draws edge to edge, so the Home chip starts below the status bar.
  const homeChipTop = Platform.OS === "android" ? insets.top : topInset;
  // LegendList can't see UIKit's adjusted inset, so leave its top padding at zero.
  const templateDraft = useMobileBotTemplateDraft(member, taskId);
  const [text, setText] = useState(templateDraft);
  const [homeOpen, setHomeOpen] = useState(false);
  // Something else hands a question to the message box, which then answers it until sent.
  const inputRef = useRef<ComposerEditorHandle>(null);
  // Each time the chat puts the caret in the message box; a tap on the chat that asked for it keeps
  // the keyboard (see the feed's touch handlers below).
  const focusRequests = useRef(0);
  // The home sheet never opens over a keyboard left up behind it.
  const openHome = useCallback(() => {
    dismissGoatBotComposer(inputRef.current);
    setHomeOpen(true);
  }, []);
  const changeHomeOpen = useCallback((next: boolean) => {
    if (next) dismissGoatBotComposer(inputRef.current);
    setHomeOpen(next);
  }, []);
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
  const draftOwner = useGoatBotDraftOwner(
    {
      botId: member?.botId ?? null,
      taskId: props.taskId ?? null,
      environmentId: session.sendEnvironmentId,
      threadId: session.sendThreadId,
    },
    () => setText(templateDraft()),
  );
  const files = useGoatBotDraftAttachments(props.visible, draftOwner);
  const { attachments, intake } = files;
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
  const visibleRows = useMemo(
    () =>
      hidesTaskCards ? goatBotChatRows(session.rows, (row) => row.kind === "task") : session.rows,
    [hidesTaskCards, session.rows],
  );
  const sweepStatusKey = `${session.historyEnvironmentId ?? ""}:${session.threadId ?? ""}:${taskId ?? ""}`;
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
    JSON.stringify([session.historyEnvironmentId, session.threadId, taskId ?? null]),
  );
  // The chat owns its file opener, so an image shown over it also pauses reading the steps.
  const opener = useBotFileOpener(
    session.historyEnvironmentId,
    title,
    chatFilesScope(session.historyEnvironmentId, session.threadId),
  );
  const {
    placement,
    opened,
    toggle: toggleSteps,
  } = useGoatBotActivityMarks({
    chat: session,
    taskId: taskId ?? null,
    rows: visibleRows,
    // Steps lines belong to a task's own view, like the web's thread view; the main chat shows
    // only the live progress line, and reads no session's steps at all.
    reading: taskId !== undefined && props.visible && props.foreground !== false && !opener.covered,
  });
  const listRef = useRef<LegendListRef>(null);
  const reducedMotion = useReduceMotionEnabled();
  const scrollToNewest = () => {
    newBelow.caughtUp();
    void listRef.current?.scrollToEnd({ animated: !reducedMotion });
  };
  // A message the person sends shows at the end wherever they were reading, once it is in the list.
  const showSent = () => {
    newBelow.caughtUp();
    requestAnimationFrame(() => void listRef.current?.scrollToEnd({ animated: !reducedMotion }));
  };
  const attentionIndex = useMobileAttentionScroll(listRef, unread.items, props.attentionRequest);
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
  const answering = useGoatBotAnswering(
    session.taskChips,
    JSON.stringify([member?.botId ?? null, taskId ?? null, draftOwner]),
  );
  const startAnswering = answering.start;
  const onSomethingElse = useCallback(
    (target: GoatBotAnswerTarget | null) => {
      // The row used decides: its question, or none for a question no task asked.
      startAnswering(target);
      focusRequests.current += 1;
      inputRef.current?.focus();
    },
    [startAnswering],
  );
  const eventsKey = events.key;
  // Which replies are still arriving, as a value that changes when that does, never per token.
  const streamingKey = [...session.streamingReplyIds].join("\n");
  const streaming = useMemo(() => new Set(streamingKey.split("\n")), [streamingKey]);
  const focusDivider = unread.focusDivider;
  const listExtraData = useMemo(
    () => ({ accent, eventsKey, focusDivider, placement, opened, streamingKey }),
    [accent, eventsKey, focusDivider, placement, opened, streamingKey],
  );
  const renderItem = useCallback(
    ({ item }: { item: GoatBotChatItem }) => {
      if (item.kind === "unread")
        return (
          <GoatBotUnreadDividerRow focus={unread.focusDivider} onFocused={unread.dividerFocused} />
        );
      return (
        <GoatBotStepsAbove
          mark={placement.beforeRow.get(item.id)}
          opened={opened}
          onToggle={toggleSteps}
        >
          <GoatBotTimelineRow
            row={item}
            canSend={session.canSend}
            onSend={onAnswer}
            onSomethingElse={onSomethingElse}
            onRetry={session.onRetryInput}
            onDiscard={session.onDiscardInput}
            onSelectThread={onSelectThread}
            resolveProposal={session.resolveProposal}
            onOpenEvent={onOpenEvent}
            environmentId={session.historyEnvironmentId}
            threadId={session.threadId}
            botName={title}
            botEmoji={botEmoji}
            accent={accent}
            streaming={streaming.has(item.id)}
            execution={modelPolicy.captions.has(item.id) ? { text: modelPolicy.captions.get(item.id) ?? "", locale: modelPolicy.locale } : undefined}
            onPressMediaPreview={setMediaPreview}
          />
        </GoatBotStepsAbove>
      );
    },
    [
      unread.focusDivider,
      unread.dividerFocused,
      placement,
      opened,
      toggleSteps,
      session.canSend,
      onAnswer,
      onSomethingElse,
      session.onRetryInput,
      session.onDiscardInput,
      onSelectThread,
      onOpenEvent,
      session.resolveProposal,
      session.historyEnvironmentId,
      session.threadId,
      title,
      botEmoji,
      accent,
      streaming,
      modelPolicy.captions, modelPolicy.locale,
    ],
  );
  // Where the caret goes once the home sheet has gone, after a request filled the box from it.
  const focusOnDismiss = useRef<number | null>(null);
  // Edit bot from the home sheet opens once the sheet has gone.
  const editOnDismiss = useRef(false);
  // A Settings page asked for from the home sheet is pushed over this chat once the sheet has gone,
  // so Back returns to the same bot; opening Settings as a tab would leave the chat.
  const settingsOnDismiss = useRef<MobileBotSettingsPage | null>(null);
  const focusInput = (caret: number) => {
    focusRequests.current += 1;
    inputRef.current?.focus();
    inputRef.current?.setSelection({ start: caret, end: caret });
  };
  const sheetGone = () => {
    const caret = focusOnDismiss.current;
    focusOnDismiss.current = null;
    if (caret !== null) focusInput(caret);
    if (editOnDismiss.current) {
      editOnDismiss.current = false;
      editing.openEdit?.();
    }
    const page = settingsOnDismiss.current;
    settingsOnDismiss.current = null;
    if (page !== null) navigation.dispatch(StackActions.push(page));
  };
  // oxlint-disable-next-line goat/react-effect-budget -- Android has no sheet dismissal event: focus the box once the closed sheet and the drafted text have committed.
  useEffect(() => {
    if (Platform.OS === "android" && !homeOpen) sheetGone();
  });
  // A drafted request (New routine, Ask to change or forget) fills only a box with no words or files
  // (blank space counts as empty, as for Send); the caller keeps its sheet and wording otherwise.
  const draft = (request: string) => {
    if (text.trim().length > 0 || attachments.length > 0 || intake > 0) {
      Alert.alert(
        "Your message is still in the box",
        "Send or clear it, then try again to start this request.",
      );
      return false;
    }
    setText(request);
    // A drafted request is its own message, never an answer to a question.
    answering.stop();
    // Android moves the caret only once the drafted text has committed; see the effect above.
    if (homeOpen || Platform.OS === "android") focusOnDismiss.current = request.length;
    else focusInput(request.length);
    return true;
  };
  const answerBlockedByFiles = answering.target !== null && (attachments.length > 0 || intake > 0);
  const send = () => {
    // An answer to a question goes to its task as words alone.
    const target = answering.target;
    if (target !== null) {
      if (answerBlockedByFiles) return;
      if (onAnswer(text.trim(), target.taskId, target.questionId)) {
        answering.stop();
        setText("");
        showSent();
      }
      return;
    }
    // A photo or pasted image still being read belongs to this message: wait for it.
    if (intake > 0) return;
    if (session.onSend(text, attachments)) {
      unread.clear();
      files.sent();
      setText("");
      showSent();
    }
  };
  const support = session.attachmentSupport;
  const taskCard = taskId
    ? session.rows.find((row): row is TaskRow => row.kind === "task" && row.card.key === taskId)
    : undefined;
  const hasDraft = text.trim().length > 0 || attachments.length > 0;
  const canSubmit =
    session.canSend && !modelPolicy.holdsDraft &&
    (answering.target === null
      ? hasDraft && intake === 0
      : text.trim().length > 0 && !answerBlockedByFiles);
  // The main bot's menu is its default model too: none on a chat tab (#4246).
  const modelMenu = chatTabs?.chatThreadId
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
  const openModelSettings = useGoatBotSettingsSheet({
    menu: modelMenu,
    ownerId: `goat-bot:${session.historyEnvironmentId ?? ""}:${member?.botId ?? "main"}`,
    editorRef: inputRef,
    prompt: text,
    onPromptChange: setText,
    runtimeMode: session.chatShell?.runtimeMode ?? null,
    onUpdateRuntimeMode: session.historyEnvironmentId && session.threadId ? changeRuntimeMode : undefined,
  });
  // `$` skills, `@` threads and machines, `/` commands of the machine the message goes to.
  const triggerSources = useGoatBotTriggerSources({
    environmentId: session.sendEnvironmentId ?? session.historyEnvironmentId,
    chatThreadId: session.threadId,
    providerInstanceId: session.chatShell?.modelSelection?.instanceId ?? null,
    text,
  });
  const chatTasks = useMemo(
    () =>
      taskId === undefined && homeListsTasks
        ? session.rows.flatMap((row) => (row.kind === "task" ? [row.card] : []))
        : [],
    [taskId, homeListsTasks, session.rows],
  );
  // A reply still arriving asks for no listing until it has finished.
  const fileReplies = useMemo(
    () =>
      session.rows.flatMap((row) =>
        row.kind === "bot" ? [{ ...row, streaming: session.streamingReplyIds.has(row.id) }] : [],
      ),
    [session.rows, session.streamingReplyIds],
  );
  const ApprovalCards = props.visible && session.homeConnected ? props.approvalCards : undefined;
  const renderApprovals = botApprovalRenderer(ApprovalCards, session, taskId, onSelectThread);
  // Active Work pill: a running task opens its worker thread, else its own screen, else Home.
  const openActiveWork = (item: MobileBotActiveWork) => {
    const target = mobileActiveWorkTarget(item, session.supportsTaskThreads);
    if (target.kind === "thread") onSelectThread({ environmentId: target.environmentId, id: target.threadId });
    else if (target.kind === "task") onSelectTask(target.taskId, target.title);
    else openHome();
  };
  // The message box is a native editor, which the list's keyboardShouldPersistTaps never blurs: a
  // tap anywhere on the chat puts the keyboard away, as in a coding thread, while a scroll (a move
  // past GOAT_BOT_TAP_SLOP) leaves it up. A row whose press put the caret in the box during the
  // same touch (Something else, a starter) keeps it: its press may run before or after this end.
  const feedTouch = useRef<{ pageX: number; pageY: number; focus: number } | null>(null);
  const onFeedTouchStart = (event: GestureResponderEvent) => {
    const { pageX, pageY } = event.nativeEvent;
    feedTouch.current = { pageX, pageY, focus: focusRequests.current };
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
    if (start && start.focus === focusRequests.current) dismissGoatBotComposer(inputRef.current);
  };
  const onFeedTouchCancel = () => {
    feedTouch.current = null;
  };
  return (
    <GoatBotFilesProvider
      environmentId={session.historyEnvironmentId}
      threadId={session.threadId}
      replies={fileReplies}
      opener={opener}
    >
      <KeyboardAvoidingView className="flex-1 bg-screen" automaticOffset behavior="padding">
        {Platform.OS === "ios" ? (
          <GoatBotHeaderFace
            activity={session.activity ?? null}
            title={title}
            emoji={botEmoji}
            accent={accent}
            onPress={taskId ? undefined : openHome}
            conversation={conversation}
          />
        ) : null}
        <View style={{ paddingTop: homeChipTop }}>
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
                accent={accent}
                conversation={conversation}
              />
            }
            chipFace={
              Platform.OS === "android" ? (
                <GoatBotChipFace
                  activity={session.activity ?? null}
                  emoji={botEmoji}
                  accent={accent}
                  conversation={conversation}
                />
              ) : null
            }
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
                className="self-start rounded-lg border border-border px-3 py-2"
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
                className="self-start rounded-lg border border-border px-3 py-2"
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
                className="self-start rounded-lg border border-border px-3 py-2"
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
        {chatBot && chatTabs ? <MobileBotChatSwitcher bot={chatBot} tabs={chatTabs} hostSupports={session.chatTabsSupported} /> : null}
        <MobileGoatBotAlertRequest
          requestId={attentionIndex < 0 ? props.attentionRequest : undefined}
          environmentId={session.historyEnvironmentId}
          botId={member?.botId}
          taskId={taskId}
        />
        <View
          testID="goat-bot-feed"
          style={{ flex: 1 }}
          onTouchStart={onFeedTouchStart}
          onTouchMove={onFeedTouchMove}
          onTouchEnd={onFeedTouchEnd}
          onTouchCancel={onFeedTouchCancel}
        >
          <LegendList
            renderScrollComponent={NativeScrollView}
            // Bot rows hold stateful disclosures, approvals, and media; keep remount-on-reuse explicit to silence LegendList's default warning.
            recycleItems={false}
            style={{ flex: 1 }}
            ref={listRef}
            data={unread.items}
            keyExtractor={rowKey}
            onViewableItemsChanged={({ viewableItems }) =>
              unread.onViewable(viewableItems.map((entry) => entry.index))
            }
            renderItem={renderItem}
            // Rows are memoized by key, data and this: a new accent must reach the avatars already shown,
            // the "New" line must learn when to take VoiceOver focus, and an event line where its
            // routine or task now opens.
            extraData={listExtraData}
            initialScrollAtEnd
            maintainScrollAtEnd
            maintainScrollAtEndThreshold={GOAT_BOT_AT_END_FRACTION}
            alignItemsAtEnd
            keyboardShouldPersistTaps="handled"
            // A downward drag takes the keyboard with it on iOS; Android puts it away on any drag.
            keyboardDismissMode={Platform.OS === "ios" ? "interactive" : "on-drag"}
            // A manual contentInset would zero UIKit's header inset and its scroll-edge region.
            contentInsetAdjustmentBehavior="automatic"
            contentInsetStartAdjustment={0}
            contentContainerStyle={{ padding: GOAT_BOT_LIST_PADDING }}
            scrollEventThrottle={100}
            onScroll={(event) => {
              const { contentOffset, contentSize, layoutMeasurement } = event.nativeEvent;
              measureList({
                offsetY: contentOffset.y,
                viewportHeight: layoutMeasurement.height,
                contentHeight: contentSize.height,
              });
              newBelow.onScroll(
                goatBotListAtEnd({
                  offsetY: contentOffset.y,
                  viewportHeight: layoutMeasurement.height,
                  contentHeight: contentSize.height,
                }),
              );
            }}
            onContentSizeChange={(_width, height) => measureList({ contentHeight: height })}
            onLayout={(event) => measureList({ viewportHeight: event.nativeEvent.layout.height })}
            ListEmptyComponent={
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
                    accent={accent}
                    conversation={conversation}
                  />
                }
                onSelectStarter={session.canSend ? draft : undefined}
              />
            }
            ListFooterComponent={
              placement.trailing || (!taskId && session.homeConnected && session.activity && !session.liveStatus) ? (
                <View>
                  {placement.trailing ? (
                    <GoatBotStepsMark
                      mark={placement.trailing}
                      opened={opened}
                      onToggle={toggleSteps}
                    />
                  ) : null}
                  {!taskId && session.homeConnected && session.activity && !session.liveStatus ? (
                    // Only the progress line is measured: its motion runs while it shows.
                    <View
                      testID="goat-bot-progress-line"
                      onLayout={(event) =>
                        measureList({ footerHeight: event.nativeEvent.layout.height })
                      }
                    >
                      <GoatBotActivityLine
                        activity={session.activity}
                        botName={title}
                        emoji={botEmoji}
                        accent={accent}
                        inView={footerInView}
                      />
                    </View>
                  ) : null}
                </View>
              ) : null
            }
          />
          {unread.pill !== null ? (
            <View
              pointerEvents="box-none"
              style={{ position: "absolute", left: 0, right: 0, top: topInset }}
            >
              <GoatBotUnreadPill
                count={unread.pill}
                onPress={() => {
                  unread.jump();
                  void listRef.current?.scrollToIndex({
                    index: unread.dividerIndex,
                    viewPosition: 0,
                    viewOffset: topInset,
                    animated: !reducedMotion,
                  });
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
        </View>
        <GoatBotComposer
          title={title}
          inputRef={inputRef}
          text={text}
          onChangeText={setText}
          editable={session.canSend}
          canSend={canSubmit}
          onSend={send}
          modelMenu={modelMenu}
          onOpenModelSettings={openModelSettings}
          voice={
            props.visible && session.sendEnvironmentId !== null && session.sendThreadId !== null
              ? {
                  ownerKey: `goat-bot:${session.sendEnvironmentId}:${session.sendThreadId}:${taskId ?? ""}`,
                  environmentId: session.sendEnvironmentId,
                  threadId: session.sendThreadId,
                }
              : null
          }
          attachments={attachments}
          environmentId={session.historyEnvironmentId}
          onRemoveAttachment={files.remove}
          triggerSources={triggerSources}
          // A pasted image joins the message like a picked photo, where the chat takes files.
          onPasteImages={
            support ? goatBotAttachmentPaste(files.target(support.maxUploadBytes)) : undefined
          }
          paddingStyle={composerPaddingStyle}
          plus={
            taskId === undefined ? (
              <GoatBotComposerMenu
                shown={props.visible && props.foreground !== false && !opener.covered && !homeOpen}
                disabled={!session.canSend}
                attach={support ? files.target(support.maxUploadBytes) : null}
                onNewRoutine={session.canSend ? () => draft(GOAT_BOT_NEW_ROUTINE_DRAFT) : undefined}
              />
            ) : support ? (
              <GoatBotAttachButton
                disabled={!session.canSend}
                {...files.target(support.maxUploadBytes)}
              />
            ) : null
          }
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
          {(taskId === undefined || session.taskChips.has(taskId)) && renderApprovals()}
          {editing.nameRow}
          {props.templateRetry}
          {modelPolicy.dock}
          <GoatBotDeferredSwitch
            environmentId={session.historyEnvironmentId}
            threadId={session.threadId}
            shell={session.chatShell ?? null}
            next={modelMenu?.next ?? null}
            onStopTurn={props.onStopBotTurn ?? null}
            mayStop={session.canSend}
          />
          {answering.target !== null ? (
            <GoatBotAnsweringChip
              target={answering.target}
              blockedByFiles={answerBlockedByFiles}
              onStop={answering.stop}
            />
          ) : null}
        </GoatBotComposer>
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
