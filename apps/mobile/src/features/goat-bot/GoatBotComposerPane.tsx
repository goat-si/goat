import { useParkedBotDraft, type DraftAddress, type BotDraftScope } from "./parkedBotDrafts";
import { MAIN_BOT_ID } from "@goat2/contracts";
import { HOST_MAIN_BOT_ID } from "./proactiveClient";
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
  useLayoutEffect,
  useMemo,
  useSyncExternalStore,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
  type Ref,
} from "react";
import { Alert, Keyboard, Platform, Pressable, Text, View } from "react-native";
import type Animated from "react-native-reanimated";

import { useSafeGT } from "../../i18n/safeGT";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import { useStableCallback } from "../../lib/useStableCallback";
import type { ComposerEditorHandle } from "../../native/GoatComposerEditor";
import {
  GoatBotAnsweringChip,
  type GoatBotAnswerTarget,
  GoatBotTargetChip,
  useGoatBotAnswering,
} from "./GoatBotAnsweringChip";
import { GoatBotComposer } from "./GoatBotComposer";
import type { GoatBotComposerStopControl } from "./useGoatBotTurnStop";
import { GoatBotAttachButton, goatBotAttachmentPaste, releaseGoatBotAttachments } from "./GoatBotComposerAttachments";
import { GoatBotComposerMenu } from "./GoatBotComposerMenu";
import {
  type GoatBotComposerTarget,
  pickComposerTarget,
  readTypedBotAddress,
} from "./goatBotComposerTarget";
import type { GoatBotTriggerBot } from "./goatBotComposerTriggers";
import { GOAT_BOT_NEW_ROUTINE_DRAFT } from "./goatBotDraftRequests";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";
import { useGoatBotDraftAttachments } from "./useGoatBotDraftAttachments";
import type { useBotDraftRoute } from "./useBotDraftRecovery";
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
  readonly draftScope?: BotDraftScope | undefined;
  readonly ref?: Ref<GoatBotComposerPaneHandle> | undefined;
  readonly recovery: ReturnType<typeof useBotDraftRoute>;
  readonly denied: boolean;
  readonly requestedTaskId: ChannelTaskId | undefined;
  readonly title: string;
  readonly visible: boolean;
  readonly foreground?: boolean | undefined;
  readonly openerCovered: boolean;
  /** The owner this chat's settings sheet presents under (the session's settingsOwnerId). */
  readonly settingsOwnerId: string;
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
  readonly connecting?: boolean;
  /** The selected bot chat (tab); null for the bot's own chat. */
  readonly chatThreadId?: string | null | undefined;
  readonly holdsDraft: boolean;
  readonly attachmentSupport: { readonly maxUploadBytes: number | null } | null;
  readonly modelMenu: GoatBotModelPillMenu | null;
  readonly taskChips: Parameters<typeof useGoatBotAnswering>[0];
  readonly paddingStyle: ComponentProps<typeof Animated.View>["style"];
  /** Active bots on this chat's machine, suggested first under `@`; a pick addresses the message to that bot. */
  readonly triggerBots: ReadonlyArray<GoatBotTriggerBot>;
  /** The chat's own bot: the default recipient, never a target. */
  readonly currentBotId: string;
  /** Sends the message; `target` set when it is addressed to another bot. */
  readonly onSend: (
    text: string,
    attachments: ReadonlyArray<DraftComposerAttachment>,
    target?: GoatBotComposerTarget,
  ) => boolean;
  /** After a message addressed to another bot was queued: that bot's chat shows it and its reply. */
  readonly onRouted?: ((target: GoatBotComposerTarget) => void) | undefined;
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
  const current: DraftAddress | null = props.draftScope ? {
    ...props.draftScope,
    environmentId: props.sendEnvironmentId,
    threadId: props.sendThreadId,
    taskId: props.taskId ?? null,
    chatId: props.chatThreadId ?? null,
  } : null;
  // A reconnect can temporarily show an older saved history. It cannot
  // establish or change the destination of the editor that owns the draft.
  const [last, setLast] = useState(current);
  const address =
    props.connecting && !props.denied && current && !current.threadId && last?.threadId &&
    current.owner === last.owner && current.account === last.account &&
    current.logicalBot === last.logicalBot && current.taskId === last.taskId &&
    current.chatId === last.chatId ? last : current;
  const key = JSON.stringify(address);
  if (key !== JSON.stringify(last)) setLast(address);
  return <DraftPane key={key} {...props} address={address} />;
});

function DraftPane(props: GoatBotComposerPaneProps & { address: DraftAddress | null }) {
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
    recovery,
    denied,
    requestedTaskId,
    chatThreadId,
    holdsDraft,
    attachmentSupport,
    modelMenu,
    taskChips,
    paddingStyle,
    triggerBots,
    currentBotId,
    onSend,
    onRouted,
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
  const suspended = useSyncExternalStore(recovery.subscribe, recovery.suspended);
  const locked = denied || suspended;
  const canSend = !locked && props.canSend;
  const canType = !locked && (props.canType ?? canSend);
  const [value, setText] = useState(() => locked ? "" : templateDraft());
  const [local, setLocal] = useState(false);
  const text = locked ? "" : value;
  // Counts the times this pane replaced the box itself, so the native editor applies those values
  // over keystrokes it has not rendered yet (a Send tapped while the chat streams).
  const [replacement, setReplacement] = useState({ revision: 0, keepsTyping: false });
  // Only Send keeps typing made after it; an owner reset, a drafted request or a settings prompt
  // replaces the box outright.
  const replaceText = useCallback((next: string, keepsTyping = false) => {
    setLocal(false);
    setText(next);
    setReplacement((current) => ({ revision: current.revision + 1, keepsTyping }));
  }, []);
  // Return and a tap can both arrive before React commits the clear. Only consume
  // the revision on acceptance, so a refused attempt can still be retried.
  const consumedRevision = useRef(-1);
  const clearSent = () => {
    consumedRevision.current = replacement.revision;
    replaceText("", true);
  };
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
  // Only a confirmed send target owns a draft. While it reconnects, the displayed
  // history may prove we are still editing that draft, but never enables Send.
  const sameHistory =
    props.connecting === true &&
    draftOwnerState.destination === JSON.stringify([historyEnvironmentId, threadId]);
  const editable = canSend || (canType && (draftOwnerState.destination === null || sameHistory));
  const localFiles = useGoatBotDraftAttachments(visible && !denied && !props.address, draftOwner);
  const answering = useGoatBotAnswering(
    taskChips,
    JSON.stringify([member?.botId ?? null, taskId ?? null, draftOwner]),
  );
  const stopAnswering = answering.stop;
  const startAnsweringTarget = answering.start;
  // The bot the message goes to when it is not this chat's own (a `@` pick), held for this draft only.
  const [heldTarget, setHeldTarget] = useState<{
    readonly target: GoatBotComposerTarget;
    readonly owner: number;
  } | null>(null);
  const recipient =
    heldTarget !== null &&
    heldTarget.owner === draftOwner &&
    taskId === undefined &&
    triggerBots.some((bot) => bot.botId === heldTarget.target.botId)
      ? heldTarget.target
      : null;
  const pickBot = useCallback(
    (botId: string) => {
      const next = pickComposerTarget(botId, triggerBots, currentBotId);
      setHeldTarget(next === null ? null : { target: next, owner: draftOwner });
    },
    [triggerBots, currentBotId, draftOwner],
  );
  const restoreText = useCallback((saved: string) => {
    replaceText(saved);
    setLocal(true);
  }, [replaceText]);
  const parked = useParkedBotDraft(props.address, text, recipient, restoreText, pickBot);
  const files = parked ?? localFiles;
  const { intake } = files;
  const attachments = locked ? [] : files.attachments;
  const confirmed = props.canSend && sendEnvironmentId && sendThreadId &&
    sendEnvironmentId === historyEnvironmentId && sendThreadId === threadId &&
    requestedTaskId === taskId && !denied;
  const ownerKey = confirmed
    ? JSON.stringify([sendEnvironmentId, sendThreadId, currentBotId, member?.botId, taskId, chatThreadId, props.draftScope])
    : null;
  const restoreFiles = files.restore;
  const retireEditor = parked?.retire;
  useLayoutEffect(() => {
    if (denied) {
      recovery.suspend();
      return;
    }
    if (!ownerKey || !sendEnvironmentId) {
      if (retireEditor && !suspended) return recovery.guardUnbound(retireEditor);
      return;
    }
    if (suspended) {
      return recovery.resume(ownerKey, (saved) => {
        setLocal(true);
        setText(saved.text);
        setReplacement((current) => ({ revision: current.revision + 1, keepsTyping: false }));
        restoreFiles(saved.files);
      });
    }
    recovery.bind(sendEnvironmentId, ownerKey, JSON.stringify([sendEnvironmentId, sendThreadId]), retireEditor);
  }, [denied, ownerKey, recovery, restoreFiles, retireEditor, sendEnvironmentId, sendThreadId, suspended]);
  useLayoutEffect(() => {
    if (!locked) recovery.edited(draftOwnerState.destination, local ? text : "", attachments, releaseGoatBotAttachments);
  }, [attachments, draftOwnerState.destination, local, locked, recovery, text]);
  const offer = canSend ? parked?.offer : null;
  const clearTarget = useCallback(() => setHeldTarget(null), []);
  // A typed leading `@handle` no active bot answers to, for the text it was read from; editing clears it.
  const [unknownAddress, setUnknownAddress] = useState<{
    readonly handle: string;
    readonly text: string;
  } | null>(null);
  const unknownHandle = unknownAddress !== null && unknownAddress.text === text ? unknownAddress.handle : null;

  const draft = useCallback(
    (request: string) => {
      if (locked) return false;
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
    [attachments.length, focusInput, homeOpen, intake, locked, replaceText, stopAnswering, text],
  );

  // The + keeps its props while the person types: New routine reads the box when it is pressed, and
  // the pick target changes only with the draft's files or the server's upload limit.
  const newRoutine = useStableCallback(() => {
    draft(GOAT_BOT_NEW_ROUTINE_DRAFT);
  });
  const pickTarget = files.target;
  const maxUploadBytes = attachmentSupport?.maxUploadBytes;
  const attach = useMemo(
    () => (maxUploadBytes === undefined ? null : pickTarget(maxUploadBytes)),
    // The target reads the draft's file count when it is built, so a change of files builds a new one.
    [pickTarget, maxUploadBytes, attachments],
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
  const triggerSources = useGoatBotTriggerSources({
    environmentId: sendEnvironmentId ?? historyEnvironmentId,
    chatThreadId: threadId,
    providerInstanceId,
    text,
    bots: triggerBots,
  });
  const outgoingForLimit = text.trim();
  const outgoingBytes =
    outgoingForLimit.length > 0 ? utf8ByteLength(outgoingForLimit) : 0;
  const messageTooLarge = outgoingBytes > GOAT_BOT_MAX_MESSAGE_BYTES;
  const outgoingSizeKB = messageTooLarge ? Math.ceil(outgoingBytes / 1024) : 0;
  const send = () => {
    if (!canSend || messageTooLarge || consumedRevision.current >= replacement.revision) return;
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
      recipient === null &&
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
    // A hand-typed leading `@handle` addresses the message too; one no active bot answers to sends nothing.
    const typed =
      recipient === null && taskId === undefined
        ? readTypedBotAddress(text, triggerBots, currentBotId, triggerSources?.machines ?? [])
        : ({ kind: "none" } as const);
    if (typed.kind === "unknown") {
      setUnknownAddress({ handle: typed.handle, text });
      return;
    }
    const to = recipient ?? (typed.kind === "bot" ? typed.target : null);
    const body = typed.kind === "bot" ? typed.text : text;
    if (to !== null && body.trim().length === 0 && attachments.length === 0) return;
    if (onSend(body, attachments, to ?? undefined)) {
      onClearUnread();
      files.sent();
      clearSent();
      setHeldTarget(null);
      triggerGoatBotSelectionHaptic();
      onSent();
      if (to !== null) onRouted?.(to);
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
    ownerId: props.settingsOwnerId,
    editorRef: inputRef,
    prompt: text,
    onPromptChange: replacePrompt,
    runtimeMode,
    onUpdateRuntimeMode,
  });

  return (
    <GoatBotComposer
      title={title}
      inputRef={inputRef}
      text={text}
      replaceRevision={replacement.revision}
      replaceKeepsTyping={replacement.keepsTyping}
      onChangeText={(next) => {
        if (locked) return;
        setLocal(true);
        setText(next);
      }}
      editable={editable}
      canSend={canSubmit}
      onSend={send}
      turnStop={turnStop}
      modelMenu={locked ? null : modelMenu}
      onOpenModelSettings={openModelSettings}
      onClearSession={taskId === undefined && canSend ? onClearSession : undefined}
      onPickBot={taskId === undefined && answering.target === null ? pickBot : undefined}
      voice={
        !locked && visible && sendEnvironmentId !== null && sendThreadId !== null
          ? {
              ...(taskId === undefined && answering.target === null && recipient === null
                ? { botId: currentBotId === MAIN_BOT_ID ? HOST_MAIN_BOT_ID : currentBotId, liveDisabled: !canSend || holdsDraft || intake > 0 }
                : {}),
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
        !locked && attachmentSupport
          ? goatBotAttachmentPaste(files.target(attachmentSupport.maxUploadBytes))
          : undefined
      }
      paddingStyle={paddingStyle}
      plus={
        taskId === undefined ? (
          <GoatBotComposerMenu
            shown={visible && foreground !== false && !openerCovered && !homeOpen}
            disabled={!canSend}
            attach={attach}
            onNewRoutine={canSend ? newRoutine : undefined}
            onResetSession={canSend ? onClearSession : undefined}
            onResetBotMemory={canSend ? onResetBotMemory : undefined}
          />
        ) : attach ? (
          <GoatBotAttachButton disabled={!canSend} {...attach} />
        ) : null
      }
    >
      {children}
      {offer ? (
        <View className="flex-row items-center gap-3 px-3">
          {offer.missing ? (
            <Text accessibilityRole="alert" className="flex-1 text-sm text-foreground">
              {gt("File missing: {file}.", { file: offer.missing })}
            </Text>
          ) : null}
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={offer.original ? gt("Restore draft") : gt("Move draft here")}
            className="min-h-12 flex-1 justify-center"
            disabled={offer.pending}
            onPress={() => void offer.restore()}
          >
            <Text className="text-sm font-medium text-foreground">
              {offer.pending ? gt("Adding files…") : offer.original ? gt("Restore draft") : gt("Move draft here")}
            </Text>
          </Pressable>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Discard draft")}
            className="min-h-12 justify-center"
            onPress={offer.discard}
          >
            <Text className="text-sm text-foreground-muted">{gt("Discard draft")}</Text>
          </Pressable>
        </View>
      ) : null}
      {answering.target === null ? (
        <GoatBotTargetChip target={recipient} onClear={clearTarget} unknownHandle={unknownHandle} />
      ) : null}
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
}
