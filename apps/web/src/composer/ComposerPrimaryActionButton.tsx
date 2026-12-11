import type { CSSProperties, KeyboardEvent, MouseEvent } from "react";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { composerStopButtonProps } from "../threads/usePersistentComposerStop.ts";
import { HintTooltip } from "../HintTooltip.tsx";

export interface ComposerPrimaryActionStopState {
  readonly isStopping: boolean;
  readonly requestStop: () => void;
}

export interface ComposerPrimaryActionButtonProps {
  readonly mode: "send" | "stop";
  /** For mode="send": whether the draft/context can currently be sent. */
  readonly canSend?: boolean | undefined;
  /** For mode="send": set native HTML disabled attribute instead of aria-disabled. */
  readonly nativeDisabled?: boolean | undefined;
  /** For mode="send": accessible label. */
  readonly sendAriaLabel?: string | undefined;
  /** For mode="send": optional tooltip title. */
  readonly sendTitle?: string | undefined;
  /** For mode="send": activation handler; receives alternateModifier for Cmd/Ctrl+Click or Cmd/Ctrl+Enter. */
  readonly onSend?: ((options?: { readonly alternateModifier?: boolean }) => void) | undefined;
  /** For mode="stop": persistent stop state from usePersistentComposerStop. */
  readonly stop?: ComposerPrimaryActionStopState | undefined;
  /** Optional extra data-* attributes attached only while mode="stop" (e.g. data-bot-stop, data-stop). */
  readonly stopDataAttrs?: Readonly<Record<string, string | number | boolean | undefined>> | undefined;
}

const FALLBACK_STOP_STATE: ComposerPrimaryActionStopState = {
  isStopping: false,
  requestStop: () => {},
};

const FIXED_BUTTON_BASE_STYLE: CSSProperties = {
  alignItems: "center",
  appearance: "none",
  border: 0,
  borderRadius: 9999,
  boxSizing: "border-box",
  color: "var(--goat2-primary-ink, #FFFFFF)",
  display: "inline-flex",
  flexShrink: 0,
  height: 28,
  justifyContent: "center",
  margin: 0,
  minWidth: 28,
  padding: 0,
  width: 28,
};

/**
 * Single persistent 28x28 circular primary action button for every GOAT 2 composer
 * (ThreadMode, BotChat, AgentDetail). Keeps an identical footprint across Disabled Send,
 * Enabled Send, Stop, and Stopping so neighboring controls never wobble horizontally, and
 * transitions background/color/opacity calmly in GOAT 2's carbon ink palette.
 */
export function ComposerPrimaryActionButton({
  mode,
  canSend = false,
  nativeDisabled = false,
  sendAriaLabel = "Send",
  sendTitle,
  onSend,
  stop,
  stopDataAttrs,
}: ComposerPrimaryActionButtonProps) {
  const isStop = mode === "stop";
  const stopProps = isStop ? composerStopButtonProps(stop ?? FALLBACK_STOP_STATE) : null;
  const isStopping = isStop && Boolean(stop?.isStopping);

  const actionState = isStop
    ? isStopping
      ? "stopping"
      : "stop"
    : canSend
      ? "send-ready"
      : "send-disabled";

  const backgroundColor =
    isStop || canSend
      ? "var(--goat2-ink, #0D0D0D)"
      : "var(--goat2-primary-disabled, #0D0D0D33)";

  const cursor: CSSProperties["cursor"] = isStop
    ? isStopping
      ? "not-allowed"
      : "pointer"
    : canSend
      ? "pointer"
      : "default";

  const style: CSSProperties = {
    ...FIXED_BUTTON_BASE_STYLE,
    backgroundColor,
    cursor,
    opacity: isStopping ? 0.5 : 1,
    ...(isStopping ? { pointerEvents: "none" } : {}),
  };

  const handleClick = (event: MouseEvent<HTMLButtonElement>) => {
    if (isStop) {
      stopProps?.onClick();
      return;
    }
    if (nativeDisabled && !canSend) return;
    onSend?.({ alternateModifier: event.metaKey || event.ctrlKey });
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (isStop) {
      stopProps?.onKeyDown(event);
      return;
    }
    if (event.key !== "Enter" && event.key !== " ") return;
    if (isImeComposingEvent(event)) {
      event.preventDefault();
      return;
    }
    event.preventDefault();
    if (nativeDisabled && !canSend) return;
    onSend?.({ alternateModifier: event.metaKey || event.ctrlKey });
  };

  const extraAttrs = isStop
    ? (stopDataAttrs ?? {})
    : ({ "data-send": "" } as const);

  return (
    <HintTooltip label={!isStop && sendTitle ? sendTitle : undefined} describe>
      <button
        type="button"
        data-composer-primary-action=""
        data-action-state={actionState}
        aria-label={isStop ? stopProps?.["aria-label"] : sendAriaLabel}
        aria-disabled={
          isStop
            ? stopProps?.["aria-disabled"]
            : nativeDisabled
              ? undefined
              : !canSend
        }
        disabled={!isStop && nativeDisabled ? !canSend : undefined}
        data-disabled={isStop ? stopProps?.["data-disabled"] : undefined}
        tabIndex={isStop ? stopProps?.tabIndex : undefined}
        onClick={handleClick}
        onKeyDown={handleKeyDown}
        className="outline-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        style={style}
        {...extraAttrs}
      >
        {isStop ? (
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            aria-hidden="true"
            style={{ display: "block", flexShrink: 0 }}
          >
            <rect x="6" y="6" width="12" height="12" rx="2.5" fill="currentColor" />
          </svg>
        ) : (
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            aria-hidden="true"
            style={{ display: "block", flexShrink: 0 }}
          >
            <path
              d="M12 19V5M5 12l7-7 7 7"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        )}
      </button>
    </HintTooltip>
  );
}
