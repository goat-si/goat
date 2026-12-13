import { utf8ByteLength } from "@goat2/client";
import type {
  BotProfile,
  ChannelQuestionId,
  ChannelTaskId,
  EnvironmentId,
  RuntimeMode,
  ThreadId,
} from "@goat2/contracts";
import {
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
  type Ref,
} from "react";
import { Alert, Keyboard, Platform, Text, View } from "react-native";
import type Animated from "react-native-reanimated";

import { useSafeGT } from "../../i18n/safeGT";
import type { ComposerBotMentionTarget } from "../../lib/composerBotMentions";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import type { ComposerEditorHandle } from "../../native/GoatComposerEditor";
import {
  GoatBotAnsweringChip,
  type GoatBotAnswerTarget,
  useGoatBotAnswering,
} from "./GoatBotAnsweringChip";
import { GoatBotComposer } from "./GoatBotComposer";
import type { GoatBotComposerStopControl } from "./useGoatBotTurnStop";
import { GoatBotAttachButton, goatBotAttachmentPaste } from "./GoatBotComposerAttachments";
import { GoatBotComposerMenu } from "./GoatBotComposerMenu";
import { formatGoatBotAtHandle } from "./goatBotAtTag";
import type { GoatBotTriggerBot } from "./goatBotComposerTriggers";
import { GOAT_BOT_NEW_ROUTINE_DRAFT } from "./goatBotDraftRequests";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";
import { directMobileBotAvatarUri } from "./mobileBotAvatarPath";
import { useGoatBotDraftAttachments } from "./useGoatBotDraftAttachments";
import { useGoatBotDraftOwnerState } from "./useGoatBotDraftOwner";
import { useGoatBotSettingsSheet } from "./useGoatBotSettingsSheet";
import { useGoatBotTriggerSources } from "./useGoatBotTriggerSources";
import { useMobileBotTemplateDraft } from "./useMobileBotTemplateDraft";

/** Matches the host `BLOB_THRESHOLD_BYTES` 64 KiB cap on `send_input.text`. */
const GOAT_BOT_MAX_MESSAGE_BYTES = 64 * 1024;

export interface GoatBotComposerPaneHandle {
  /** Fills an empty draft (e.g. New routine, starter, or note request); alerts if non-empty. */
  readonly draft: (request: string) => boolean;
  /** Blurs the native editor and dismisses the software keyboard. */
  readonly dismiss: () => void;
  /** Starts answering a specific task question and focuses the editor. */
  readonly startAnswering: (target: GoatBotAnswerTarget | null) => void;
  /** Applies any deferred caret focus once a sheet has dismissed or Android draft committed. */
  readonly flushPendingFocus: () => void;
}

export interface GoatBotComposerPaneProps {
  readonly ref?: Ref<GoatBotComposerPaneHandle> | undefined;
  readonly title: string;
  readonly visible: boolean;
  readonly foreground?: boolean | undefined;
  readonly openerCovered: boolean;
  readonly homeOpen: boolean;
  readonly member: BotProfile | null;
  readonly taskId?: ChannelTaskId | undefined;
  readonly historyEnvironmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly sendEnvironmentId: EnvironmentId | null;
  readonly sendThreadId: ThreadId | null;
  readonly providerInstanceId: string | null;
  readonly runtimeMode: RuntimeMode | null;
  readonly onUpdateRuntimeMode?: ((mode: RuntimeMode) => void) | undefined;
  readonly canSend: boolean;
  /** Typing is open while the bot still connects (session canType); Send keeps waiting for canSend. */
  readonly canType?: boolean | undefined;
  /** The selected bot chat (tab); null for the bot's own chat. */
  readonly chatThreadId?: string | null | undefined;
  readonly holdsDraft: boolean;
  readonly attachmentSupport: { readonly maxUploadBytes: number | null } | null;
  readonly modelMenu: GoatBotModelPillMenu | null;
  readonly taskChips: Parameters<typeof useGoatBotAnswering>[0];
  readonly paddingStyle: ComponentProps<typeof Animated.View>["style"];
  /** Active bots suggested first under `@` in the composer tray and rendered as bot avatar chips. */
  readonly triggerBots: ReadonlyArray<GoatBotTriggerBot>;
  readonly onSend: (text: string, attachments: ReadonlyArray<DraftComposerAttachment>) => boolean;
  readonly onAnswer: (
    text: string,
    taskId?: ChannelTaskId,
    questionId?: ChannelQuestionId,
  ) => boolean;
  readonly turnStop?: GoatBotComposerStopControl | null | undefined;
  readonly onSent: () => void;
  readonly onClearUnread: () => void;
  readonly onClearSession?: (() => void) | undefined;
  readonly onResetBotMemory?: (() => void) | undefined;
  readonly onFocusRequested: () => void;
  readonly children?: ReactNode;
}

/**
 * Isolated composer controller for `GoatBotScreen`: owns draft `text`, attachments, trigger
 * sources, answering target, and settings sheet so typing never re-renders the chat feed or
 * `MobileBotWork` home sheet.
 */
export const GoatBotComposerPane = memo(function GoatBotComposerPane(
  props: GoatBotComposerPaneProps,
) {
  const {
    ref,
    title,
    visible,
    foreground,
    openerCovered,
    homeOpen,
    member,
    taskId,
    historyEnvironmentId,
    threadId,
    sendEnvironmentId,
    sendThreadId,
    providerInstanceId,
    runtimeMode,
    onUpdateRuntimeMode,
    canSend,
    canType = canSend,
    chatThreadId,
    holdsDraft,
    attachmentSupport,
    modelMenu,
    taskChips,
    paddingStyle,
    triggerBots,
    onSend,
    onAnswer,
    turnStop,
    onSent,
    onClearUnread,
    onClearSession,
    onResetBotMemory,
    onFocusRequested,
    children,
  } = props;

  const templateDraft = useMobileBotTemplateDraft(member, taskId);
  const [text, setText] = useState(templateDraft);
  // Counts the times this pane replaced the box itself, so the native editor applies those values
  // over keystrokes it has not rendered yet (a Send tapped while the chat streams).
  const [replacement, setReplacement] = useState({ revision: 0, keepsTyping: false });
  // Only Send keeps typing made after it; an owner reset, a drafted request or a settings prompt
  // replaces the box outright.
  const replaceText = useCallback((next: string, keepsTyping = false) => {
    setText(next);
    setReplacement((current) => ({ revision: current.revision + 1, keepsTyping }));
  }, []);
  const clearSent = useCallback(() => replaceText("", true), [replaceText]);
  const replacePrompt = useCallback((prompt: string) => replaceText(prompt), [replaceText]);
  const inputRef = useRef<ComposerEditorHandle>(null);
  const pendingFocusCaret = useRef<number | null>(null);
  const [pendingFocusTick, setPendingFocusTick] = useState(0);

  const focusInput = useCallback(
    (caret: number) => {
      onFocusRequested();
      inputRef.current?.focus();
      inputRef.current?.setSelection({ start: caret, end: caret });
    },
    [onFocusRequested],
  );

  const flushPendingFocus = useCallback(() => {
    const caret = pendingFocusCaret.current;
    pendingFocusCaret.current = null;
    if (caret !== null) focusInput(caret);
  }, [focusInput]);

  // oxlint-disable-next-line goat/react-effect-budget -- Android commits drafted text before moving the caret and has no sheet dismissal callback.
  useEffect(() => {
    if (Platform.OS === "android" && !homeOpen) flushPendingFocus();
  }, [pendingFocusTick, homeOpen, flushPendingFocus]);

  const draftOwnerState = useGoatBotDraftOwnerState(
    {
      botId: member?.botId ?? null,
      taskId: taskId ?? null,
      environmentId: sendEnvironmentId,
      threadId: sendThreadId,
      chatId: chatThreadId,
    },
    () => replaceText(templateDraft()),
  );
  const draftOwner = draftOwnerState.generation;
  // Typing before the bot can take a message is open only while this draft has no destination yet: the first one that
  // resolves adopts it, so early text can only reach this bot. After a destination is known, a reconnect waits for Send.
  const editable = canSend || (canType && !draftOwnerState.destinationKnown);
  const files = useGoatBotDraftAttachments(visible, draftOwner);
  const { attachments, intake } = files;
  const answering = useGoatBotAnswering(
    taskChips,
    JSON.stringify([member?.botId ?? null, taskId ?? null, draftOwner]),
  );
  const stopAnswering = answering.stop;
  const startAnsweringTarget = answering.start;

  const draft = useCallback(
    (request: string) => {
      if (text.trim().length > 0 || attachments.length > 0 || intake > 0) {
        Alert.alert(
          "Your message is still in the box",
          "Send or clear it, then try again to start this request.",
        );
        return false;
      }
      replaceText(request);
      // A drafted request is its own message, never an answer to a question.
      stopAnswering();
      // Android moves the caret only once the drafted text has committed; iOS waits for sheet dismissal when open.
      if (homeOpen || Platform.OS === "android") {
        pendingFocusCaret.current = request.length;
        setPendingFocusTick((tick) => tick + 1);
      } else {
        focusInput(request.length);
      }
      return true;
    },
    [attachments.length, focusInput, homeOpen, intake, replaceText, stopAnswering, text],
  );

  const dismiss = useCallback(() => {
    inputRef.current?.blur();
    Keyboard.dismiss();
  }, []);

  const startAnswering = useCallback(
    (target: GoatBotAnswerTarget | null) => {
      startAnsweringTarget(target);
      onFocusRequested();
      inputRef.current?.focus();
    },
    [onFocusRequested, startAnsweringTarget],
  );

  useImperativeHandle(
    ref,
    () => ({
      draft,
      dismiss,
      startAnswering,
      flushPendingFocus,
    }),
    [draft, dismiss, startAnswering, flushPendingFocus],
  );

  const gt = useSafeGT();
  const answerBlockedByFiles = answering.target !== null && (attachments.length > 0 || intake > 0);
  const outgoingForLimit = text.trim();
  const outgoingBytes =
    outgoingForLimit.length > 0 ? utf8ByteLength(outgoingForLimit) : 0;
  const messageTooLarge = outgoingBytes > GOAT_BOT_MAX_MESSAGE_BYTES;
  const outgoingSizeKB = messageTooLarge ? Math.ceil(outgoingBytes / 1024) : 0;
  const send = () => {
    if (messageTooLarge) return;
    const target = answering.target;
    if (target !== null) {
      if (answerBlockedByFiles) return;
      if (onAnswer(text.trim(), target.taskId, target.questionId)) {
        answering.stop();
        clearSent();
        triggerGoatBotSelectionHaptic();
        onSent();
      }
      return;
    }
    if (intake > 0) return;
    if (
      taskId === undefined &&
      onClearSession !== undefined &&
      attachments.length === 0 &&
      text.trim().toLowerCase() === "/clear"
    ) {
      clearSent();
      triggerGoatBotSelectionHaptic();
      onClearSession();
      return;
    }
    if (onSend(text, attachments)) {
      onClearUnread();
      files.sent();
      clearSent();
      triggerGoatBotSelectionHaptic();
      onSent();
    }
  };

  const hasDraft = text.trim().length > 0 || attachments.length > 0;
  const canSubmit =
    canSend &&
    !holdsDraft &&
    !messageTooLarge &&
    (answering.target === null
      ? hasDraft && intake === 0
      : text.trim().length > 0 && !answerBlockedByFiles);

  const openModelSettings = useGoatBotSettingsSheet({
    menu: modelMenu,
    ownerId: `goat-bot:${historyEnvironmentId ?? ""}:${member?.botId ?? "main"}`,
    editorRef: inputRef,
    prompt: text,
    onPromptChange: replacePrompt,
    runtimeMode,
    onUpdateRuntimeMode,
  });

  const triggerSources = useGoatBotTriggerSources({
    environmentId: sendEnvironmentId ?? historyEnvironmentId,
    chatThreadId: threadId,
    providerInstanceId,
    text,
    bots: triggerBots,
  });

  const botMentions = useMemo<ReadonlyArray<ComposerBotMentionTarget>>(
    () =>
      triggerBots.map((bot) => ({
        botId: bot.botId,
        handle: formatGoatBotAtHandle(bot.name, bot.botId),
        name: bot.name,
        role: bot.role ?? "member",
        avatar: bot.avatar ?? null,
        color: bot.color,
        avatarImageUri: directMobileBotAvatarUri(bot.avatarImageUrl),
        avatarCrop: bot.avatarCrop,
      })),
    [triggerBots],
  );

  return (
    <GoatBotComposer
      title={title}
      inputRef={inputRef}
      text={text}
      replaceRevision={replacement.revision}
      replaceKeepsTyping={replacement.keepsTyping}
      onChangeText={setText}
      editable={editable}
      canSend={canSubmit}
      onSend={send}
      turnStop={turnStop}
      modelMenu={modelMenu}
      onOpenModelSettings={openModelSettings}
      onClearSession={taskId === undefined && canSend ? onClearSession : undefined}
      botMentions={botMentions}
      voice={
        visible && sendEnvironmentId !== null && sendThreadId !== null
          ? {
              ownerKey: `goat-bot:${sendEnvironmentId}:${sendThreadId}:${taskId ?? ""}`,
              environmentId: sendEnvironmentId,
              threadId: sendThreadId,
            }
          : null
      }
      attachments={attachments}
      environmentId={historyEnvironmentId}
      onRemoveAttachment={files.remove}
      triggerSources={triggerSources}
      onPasteImages={
        attachmentSupport
          ? goatBotAttachmentPaste(files.target(attachmentSupport.maxUploadBytes))
          : undefined
      }
      paddingStyle={paddingStyle}
      plus={
        taskId === undefined ? (
          <GoatBotComposerMenu
            shown={visible && foreground !== false && !openerCovered && !homeOpen}
            disabled={!canSend}
            attach={attachmentSupport ? files.target(attachmentSupport.maxUploadBytes) : null}
            onNewRoutine={canSend ? () => draft(GOAT_BOT_NEW_ROUTINE_DRAFT) : undefined}
            onResetSession={canSend ? onClearSession : undefined}
            onResetBotMemory={canSend ? onResetBotMemory : undefined}
          />
        ) : attachmentSupport ? (
          <GoatBotAttachButton
            disabled={!canSend}
            {...files.target(attachmentSupport.maxUploadBytes)}
          />
        ) : null
      }
    >
      {children}
      {messageTooLarge ? (
        <View
          accessibilityRole="alert"
          className="mb-2 rounded-xl border border-danger-border bg-danger px-3 py-2"
        >
          <Text className="text-xs text-danger-foreground">
            {gt("Message is too long ({sizeKB} KB / 64 KB max). Shorten it before sending.", {
              sizeKB: outgoingSizeKB,
            })}
          </Text>
        </View>
      ) : null}
      {answering.target !== null ? (
        <GoatBotAnsweringChip
          target={answering.target}
          blockedByFiles={answerBlockedByFiles}
          onStop={answering.stop}
        />
      ) : null}
    </GoatBotComposer>
  );
});
