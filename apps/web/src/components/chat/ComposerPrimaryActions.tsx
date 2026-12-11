import { useWebT } from "~/composer/webI18n";
import { memo, type MouseEventHandler, type PointerEventHandler } from "react";
import {
  ArrowUpIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  MinimizeIcon as Minimize2Icon,
  PlayIcon,
  SquareIcon,
  CornerUpRightIcon,
  ListPlusIcon,
} from "~/components/solar";
import { useClientSettings } from "~/hooks/useSettings";
import { formatContextWindowTokens } from "~/lib/contextWindow";
import { cn, isMacPlatform } from "~/lib/utils";
import { useShortcutModifierState } from "../../shortcutModifierState";
import { Button } from "../ui/button";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../ui/menu";
import { Spinner } from "../ui/spinner";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { useComposerStopState } from "./useComposerStopState";
import { composerFloatingLayerProps } from "./composerEventScope";
import { ComposerVoiceButton, type ComposerVoiceButtonProps } from "./ComposerVoiceButton";
import {
  alternateComposerDispatchAction,
  resolveComposerDispatchMode,
} from "@goat2/client-runtime/state/composer-dispatch";

interface PendingActionState {
  questionIndex: number;
  isLastQuestion: boolean;
  canAdvance: boolean;
  isResponding: boolean;
  isComplete: boolean;
}

interface ComposerPrimaryActionsProps {
  voiceControl?: ComposerVoiceButtonProps | undefined;
  compact: boolean;
  canOperateThread: boolean;
  pendingAction: PendingActionState | null;
  isRunning: boolean;
  canInterrupt: boolean;
  runId?: string | null;
  followUpBehavior?: "queue" | "steer";
  canSteer?: boolean;
  alternateShortcutLabel?: string | null;
  showPlanFollowUpPrompt: boolean;
  promptHasText: boolean;
  isSendBusy: boolean;
  sendDisabledReason: string | null;
  isConnecting: boolean;
  isEnvironmentUnavailable: boolean;
  isPreparingWorktree: boolean;
  hasSendableContent: boolean;
  canResume?: boolean;
  preserveComposerFocusOnPointerDown?: boolean;
  isEditingQueuedMessage?: boolean;
  onSubmitMessage?: MouseEventHandler<HTMLButtonElement>;
  onResume?: () => void;
  onPreviousPendingQuestion: () => void;
  onInterrupt: () => void;
  onImplementPlanInNewThread: () => void;
  compactBeforeSendTokens?: number | null;
  keepFullHistory?: boolean;
  onToggleKeepFullHistory?: () => void;
}

const formatPendingPrimaryActionLabel = (input: {
  compact: boolean;
  isLastQuestion: boolean;
  isResponding: boolean;
  questionIndex: number;
  t: ReturnType<typeof useWebT>;
}) => {
  if (input.isResponding) {
    return input.t("ux.decision.submitting");
  }
  if (input.compact) {
    return input.t(input.isLastQuestion ? "ux.decision.submit" : "ux.decision.next");
  }
  if (!input.isLastQuestion) {
    return input.t("ux.decision.nextQuestion");
  }
  return input.t(input.questionIndex > 0 ? "ux.decision.submitAnswers" : "ux.decision.submitAnswer");
};

const messageActionPillClassName =
  "relative inline-flex h-7 shrink-0 cursor-pointer items-center justify-center gap-1.5 whitespace-nowrap rounded-full bg-composer-send font-medium text-base text-message-action-foreground shadow-xs shadow-message-action/24 outline-none hover:bg-message-action focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring focus-visible:ring-offset-1 focus-visible:ring-offset-background disabled:pointer-events-none disabled:opacity-64 disabled:shadow-none sm:text-sm pointer-coarse:after:absolute pointer-coarse:after:size-full pointer-coarse:after:min-h-11";

/**
 * Round primary actions (send, stop) stay within the footer's 28px control row, visually no
 * taller than the model and reasoning labels beside them, like Codex. Coarse pointers keep a
 * 44px hit area through a transparent overlay, the same way ComposerControl does, so the
 * visual size stays small on touch screens.
 */
export const composerRoundActionClassName =
  "relative flex size-[26px] shrink-0 items-center justify-center rounded-full pointer-coarse:after:absolute pointer-coarse:after:size-full pointer-coarse:after:min-h-11 pointer-coarse:after:min-w-11 [&_svg]:pointer-events-none";

const preventPointerFocus: PointerEventHandler<HTMLElement> = (event) => {
  event.preventDefault();
};

export const ComposerPrimaryActions = memo(function ComposerPrimaryActions({
  voiceControl,
  compact,
  canOperateThread,
  pendingAction,
  isRunning,
  canInterrupt,
  runId = null,
  followUpBehavior = "steer",
  canSteer = true,
  alternateShortcutLabel = null,
  showPlanFollowUpPrompt,
  promptHasText,
  isSendBusy,
  sendDisabledReason,
  isConnecting,
  isEnvironmentUnavailable,
  isPreparingWorktree,
  hasSendableContent,
  canResume = false,
  preserveComposerFocusOnPointerDown = false,
  isEditingQueuedMessage = false,
  onSubmitMessage,
  onResume,
  onPreviousPendingQuestion,
  onInterrupt,
  onImplementPlanInNewThread,
  compactBeforeSendTokens = null,
  keepFullHistory = false,
  onToggleKeepFullHistory,
}: ComposerPrimaryActionsProps) {
  const t = useWebT();
  const stop = useComposerStopState(runId, canInterrupt, canOperateThread);
  const stopLabel =
    stop.phase === "pending" ? t("composer.actions.stopping") : t("composer.actions.stopGeneration");
  const pointerFocusProps = preserveComposerFocusOnPointerDown
    ? { onPointerDown: preventPointerFocus }
    : undefined;
  const redesign = useClientSettings((s) => s.redesignEnabled);
  const shortcutModifiers = useShortcutModifierState();
  const isQueuing =
    !isEditingQueuedMessage &&
    resolveComposerDispatchMode({
      running: isRunning,
      activeTurnDefault: followUpBehavior,
      canSteer,
      alternateModifier: shortcutModifiers.metaKey || shortcutModifiers.ctrlKey,
    }) === "queue";
  const alternateAction = alternateComposerDispatchAction(followUpBehavior);
  const isSendDisabled = !canOperateThread || sendDisabledReason !== null;
  const voiceButton = voiceControl ? (
    <ComposerVoiceButton
      {...voiceControl}
      disabled={
        voiceControl.disabled ||
        !canOperateThread ||
        isSendBusy ||
        isConnecting ||
        isEnvironmentUnavailable
      }
    />
  ) : null;

  const renderStopGenerationButton = () => (
    <Tooltip key="interrupt">
      <TooltipTrigger
        render={
          <button
            type="button"
            className={cn(
              composerRoundActionClassName,
              "cursor-pointer bg-(--fg-primary) text-(--fg-on-primary) transition-colors hover:opacity-90 active:shadow-none",
            )}
            {...pointerFocusProps}
            disabled={!canOperateThread || stop.disabled}
            onClick={() => {
              if (!canOperateThread || stop.disabled) return;
              stop.start();
              onInterrupt();
            }}
            aria-label={stopLabel}
          />
        }
      >
        <SquareIcon className="size-3.5 fill-current" aria-hidden="true" />
      </TooltipTrigger>
      <TooltipPopup>
        {stop.phase === "pending"
          ? t("composer.actions.stoppingTooltip")
          : t("composer.actions.interrupt")}
      </TooltipPopup>
    </Tooltip>
  );

  if (pendingAction) {
    return (
      <div className={cn("flex items-center justify-end", compact ? "gap-1.5" : "gap-2")}>
        {pendingAction.questionIndex > 0 ? (
          compact ? (
            <Button
              size="icon-sm"
              variant="outline"
              {...pointerFocusProps}
              onClick={onPreviousPendingQuestion}
              disabled={pendingAction.isResponding}
              aria-label={t("composer.actions.previousQuestion")}
            >
              <ChevronLeftIcon className="size-3.5" />
            </Button>
          ) : (
            <Button
              size="sm"
              variant="outline"
              {...pointerFocusProps}
              onClick={onPreviousPendingQuestion}
              disabled={pendingAction.isResponding}
            >
              {t("composer.actions.previous")}
            </Button>
          )
        ) : null}
        <button
          type="submit"
          className={cn(messageActionPillClassName, compact ? "px-3" : "px-4")}
          {...pointerFocusProps}
          onClick={(event) => {
            if (stop.phase === "landed") event.preventDefault();
          }}
          disabled={
            !canOperateThread ||
            isEnvironmentUnavailable ||
            pendingAction.isResponding ||
            (pendingAction.isLastQuestion ? !pendingAction.isComplete : !pendingAction.canAdvance)
          }
        >
          {formatPendingPrimaryActionLabel({
            t,
            compact,
            isLastQuestion: pendingAction.isLastQuestion,
            isResponding: pendingAction.isResponding,
            questionIndex: pendingAction.questionIndex,
          })}
        </button>
        {canInterrupt || stop.phase === "pending" || stop.phase === "timedOut"
          ? renderStopGenerationButton()
          : null}
      </div>
    );
  }

  if (showPlanFollowUpPrompt && (promptHasText || !canResume)) {
    if (promptHasText) {
      return (
        <>
          {voiceButton}
          <button
            type="submit"
            className={cn(messageActionPillClassName, compact ? "px-3" : "px-4")}
            {...pointerFocusProps}
            disabled={isSendBusy || isSendDisabled || isConnecting || isEnvironmentUnavailable}
          >
            {isConnecting || isSendBusy ? t("composer.actions.sending") : t("composer.actions.refine")}
          </button>
          {stop.phase === "pending" || stop.phase === "timedOut"
            ? renderStopGenerationButton()
            : null}
        </>
      );
    }

    return (
      <>
        {voiceButton}
        <div data-chat-composer-implement-actions="true" className="flex items-center justify-end">
          <button
            type="submit"
            className={cn(messageActionPillClassName, "rounded-r-none px-4")}
            {...pointerFocusProps}
            disabled={isSendBusy || isSendDisabled || isConnecting || isEnvironmentUnavailable}
          >
            {isConnecting || isSendBusy
              ? t("composer.actions.sending")
              : t("composer.actions.implement")}
          </button>
          <Menu>
            <MenuTrigger
              render={
                <button
                  type="button"
                  className={cn(
                    messageActionPillClassName,
                    "rounded-l-none border-l border-message-action-foreground/20 px-2",
                  )}
                  aria-label={t("composer.actions.implementationActions")}
                  onMouseDown={
                    preserveComposerFocusOnPointerDown
                      ? (event) => event.preventDefault()
                      : undefined
                  }
                  disabled={
                    isSendBusy || isSendDisabled || isConnecting || isEnvironmentUnavailable
                  }
                />
              }
            >
              <ChevronDownIcon className="size-3.5" />
            </MenuTrigger>
            <MenuPopup align="end" side="top" {...composerFloatingLayerProps}>
              <MenuItem
                disabled={isSendBusy || isSendDisabled || isConnecting || isEnvironmentUnavailable}
                onClick={() => {
                  if (canOperateThread) onImplementPlanInNewThread();
                }}
              >
                {t("composer.actions.implementNewThread")}
              </MenuItem>
            </MenuPopup>
          </Menu>
        </div>
        {stop.phase === "pending" || stop.phase === "timedOut"
          ? renderStopGenerationButton()
          : null}
      </>
    );
  }

  if (
    (canInterrupt || stop.phase === "pending" || stop.phase === "timedOut") &&
    !hasSendableContent &&
    !isEditingQueuedMessage
  ) {
    return (
      <span className="inline-flex items-center gap-1">
        {voiceButton}
        {renderStopGenerationButton()}
      </span>
    );
  }

  const showResume = canResume && !hasSendableContent && !isEditingQueuedMessage;

  const compactTokens =
    compactBeforeSendTokens !== null && !showResume && !isEditingQueuedMessage
      ? formatContextWindowTokens(compactBeforeSendTokens)
      : null;
  const compactsBeforeSend = compactTokens !== null && !keepFullHistory;

  const submitLabel = showResume
    ? t("composer.actions.resume")
    : isEditingQueuedMessage
      ? t("composer.actions.updateQueued")
      : compactsBeforeSend
        ? t("composer.actions.compactAndSend")
        : isQueuing
          ? t("composer.actions.queue")
          : isRunning
            ? t("composer.actions.steer")
            : t("composer.actions.submit");
  const submitStatus = isEnvironmentUnavailable
    ? t("composer.actions.envDisconnected")
    : (sendDisabledReason ??
      (isConnecting
        ? t("composer.actions.connecting")
        : isPreparingWorktree
          ? t("composer.actions.preparingWorktree")
          : isSendBusy
            ? isEditingQueuedMessage
              ? t("composer.actions.updatingQueued")
              : t("composer.actions.submitting")
            : null));
  const dispatchVerb = (action: typeof alternateAction) =>
    t(
      action === "queue"
        ? "composer.actions.verbQueue"
        : action === "restart"
          ? "composer.actions.verbRestart"
          : "composer.actions.verbSteer",
    );
  const dispatchHintParams = {
    primary: dispatchVerb(followUpBehavior),
    modifier: isMacPlatform(navigator.platform) ? "⌘" : "Ctrl",
    alternate: dispatchVerb(alternateAction),
  };
  const submitTooltip =
    submitStatus ??
    (compactsBeforeSend
      ? t("composer.actions.summarizeThenSend", { tokens: compactTokens ?? "" })
      : isRunning && !isEditingQueuedMessage && canSteer
        ? alternateShortcutLabel
          ? t("composer.actions.clickHintShortcut", {
              ...dispatchHintParams,
              shortcut: alternateShortcutLabel,
            })
          : t("composer.actions.clickHint", dispatchHintParams)
        : submitLabel);

  const sendButton = (
    <button
      type={showResume ? "button" : "submit"}
      className={cn(
        composerRoundActionClassName,
        "ms-[3px] isolate transition-all duration-90 enabled:cursor-pointer enabled:border enabled:border-(--border-bevel-inner) enabled:shadow-[inset_0_1px_0_var(--bevel-highlight),0_1px_2px_var(--bevel-contact-shadow)] active:scale-[0.97] active:shadow-none disabled:pointer-events-none disabled:opacity-64 disabled:bg-foreground/12 disabled:text-muted-foreground disabled:shadow-none",
        "bg-(--fg-primary) text-(--fg-on-primary) hover:opacity-90",
      )}
      {...pointerFocusProps}
      onClick={(event) => {
        if (stop.phase === "landed") {
          event.preventDefault();
          return;
        }
        if (showResume) onResume?.();
        else onSubmitMessage?.(event);
      }}
      disabled={
        isSendBusy ||
        isSendDisabled ||
        isConnecting ||
        isEnvironmentUnavailable ||
        (!hasSendableContent && !showResume)
      }
      aria-label={submitStatus ?? submitLabel}
    >
      {isConnecting || isSendBusy ? (
        <Spinner size="sm" aria-hidden="true" />
      ) : showResume ? (
        <PlayIcon className="size-3.5 fill-current" aria-hidden="true" />
      ) : isEditingQueuedMessage ? (
        <CheckIcon className="size-3.5" aria-hidden="true" />
      ) : isRunning ? (
        isQueuing ? (
          <ListPlusIcon className="size-3.5" />
        ) : (
          <CornerUpRightIcon className="size-3.5" />
        )
      ) : (
        <ArrowUpIcon className="size-4" aria-hidden="true" />
      )}
    </button>
  );

  const submit = (
    <span className="inline-flex items-center gap-1">
      {voiceButton}
      <Tooltip key="submit">
        <TooltipTrigger render={<span className="inline-flex" />}>{sendButton}</TooltipTrigger>
        <TooltipPopup>{submitTooltip}</TooltipPopup>
      </Tooltip>
    </span>
  );
  if (compactTokens === null)
    return (
      <>
        {submit}
        {stop.phase === "pending" || stop.phase === "timedOut"
          ? renderStopGenerationButton()
          : null}
      </>
    );

  return (
    <div data-chat-composer-compact-send="true" className="flex items-center gap-2">
      <Tooltip>
        <TooltipTrigger
          render={
            <button
              type="button"
              className={
                redesign
                  ? "relative flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-(--control-radius) px-2 font-medium text-base text-foreground/80 tabular-nums outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-64 sm:text-sm aria-pressed:bg-accent/60 aria-pressed:text-foreground [&_svg]:pointer-events-none [&_svg]:size-4 [&_svg]:text-muted-foreground"
                  : cn(
                      "relative flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-full border px-2.5 text-xs tabular-nums pointer-coarse:after:absolute pointer-coarse:after:size-full pointer-coarse:after:min-h-11 outline-none transition-colors focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-64 sm:h-8 [&_svg]:pointer-events-none [&_svg]:size-3.5",
                      keepFullHistory
                        ? "border-border text-muted-foreground hover:text-foreground"
                        : "border-warning/40 text-warning hover:bg-warning/8",
                    )
              }
              {...pointerFocusProps}
              aria-pressed={!keepFullHistory}
              aria-label={t("composer.actions.compactAria", { tokens: compactTokens })}
              disabled={!canOperateThread}
              onClick={onToggleKeepFullHistory}
            />
          }
        >
          <Minimize2Icon aria-hidden="true" />
          {redesign
            ? keepFullHistory
              ? t("composer.actions.keepFull")
              : t("composer.actions.compactNext")
            : keepFullHistory
              ? t("composer.actions.full")
              : t("composer.actions.compact")}
          <span>{compactTokens}</span>
        </TooltipTrigger>
        <TooltipPopup>
          <div>
            {keepFullHistory
              ? t("composer.actions.nextKeeps", { tokens: compactTokens })
              : t("composer.actions.nextCompacts", { tokens: compactTokens })}
          </div>
          <div>
            {keepFullHistory
              ? t("composer.actions.clickToCompact")
              : t("composer.actions.clickToKeepFull")}
          </div>
        </TooltipPopup>
      </Tooltip>
      {submit}
      {stop.phase === "pending" || stop.phase === "timedOut" ? renderStopGenerationButton() : null}
    </div>
  );
});
