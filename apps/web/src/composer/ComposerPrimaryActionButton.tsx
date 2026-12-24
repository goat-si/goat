import type { CSSProperties, KeyboardEvent, MouseEvent } from "react";
import type { LiveVoiceMode } from "@goat2/contracts-rs";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { composerStopButtonProps } from "../threads/usePersistentComposerStop.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import "../i18n/groups/composerView.ts";
import { useWebT } from "../i18n/index.ts";
import "../providers/composerControls.css";

export interface ComposerPrimaryActionStopState {
  readonly isStopping: boolean;
  readonly requestStop: () => void;
}

export interface ComposerPrimaryActionButtonProps {
  readonly mode: "send" | "stop" | "live" | "live-active";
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
  /** For mode="live" | "live-active": Live Voice mode, accessible label, tooltip, hover warm-up and click handler. */
  readonly liveMode?: LiveVoiceMode | undefined;
  readonly liveAriaLabel?: string | undefined;
  readonly liveTitle?: string | undefined;
  readonly onLivePrepare?: (() => void) | undefined;
  readonly onLiveAction?: (() => void) | undefined;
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
  height: 26,
  justifyContent: "center",
  margin: 0,
  minWidth: 26,
  padding: 0,
  position: "relative",
  width: 26,
};

function LiveWaveformGlyph() {
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      aria-hidden="true"
      style={{ display: "block", flexShrink: 0 }}
    >
      <path d="M2.5 6.5v3" />
      <path d="M5.25 4v8" />
      <path d="M8 2.5v11" />
      <path d="M10.75 4.5v7" />
      <path d="M13.5 6.5v3" />
    </svg>
  );
}

/**
 * Single persistent 26x26 circular primary action button for every GOAT 2 composer (composer controls v23; coarse
 * pointers keep a 44px hit area through a transparent overlay in providers/composerControls.css)
 * (ThreadColumn, BotChat, AgentDetail). Morphs smoothly across Live (empty idle),
 * Live Active (empty while Orb is active -> focus Orb), Send (draft/attachments),
 * Stop, and Stopping with an identical 26x26 footprint (0.0px horizontal shift).
 */
export function ComposerPrimaryActionButton({
  mode,
  canSend = false,
  nativeDisabled = false,
  sendAriaLabel,
  sendTitle,
  onSend,
  stop,
  stopDataAttrs,
  liveMode = "thread_live",
  liveAriaLabel,
  liveTitle,
  onLivePrepare,
  onLiveAction,
}: ComposerPrimaryActionButtonProps) {
  const t = useWebT();
  const isStop = mode === "stop";
  const isLive = mode === "live" || mode === "live-active";
  const isLiveActive = mode === "live-active";
  const stopProps = isStop ? composerStopButtonProps(stop ?? FALLBACK_STOP_STATE) : null;
  const isStopping = isStop && Boolean(stop?.isStopping);

  const actionState = isStop
    ? isStopping
      ? "stopping"
      : "stop"
    : isLiveActive
      ? "live-active"
      : isLive
        ? "live"
        : canSend
          ? "send-ready"
          : "send-disabled";

  const backgroundColor =
    isStop || isLive || canSend
      ? "var(--goat2-ink, #0D0D0D)"
      : "var(--goat2-primary-disabled, #0D0D0D33)";

  const cursor: CSSProperties["cursor"] = isStop
    ? isStopping
      ? "not-allowed"
      : "pointer"
    : isLive || canSend
      ? "pointer"
      : "default";

  const style: CSSProperties = {
    ...FIXED_BUTTON_BASE_STYLE,
    backgroundColor,
    cursor,
    opacity: isStopping ? 0.5 : 1,
    ...(isLiveActive
      ? { boxShadow: "0 0 0 2px var(--goat2-canvas, #FFFFFF), 0 0 0 3.5px var(--goat2-accent-blue, #0169CC)" }
      : {}),
    ...(isStopping ? { pointerEvents: "none" } : {}),
  };

  const handleClick = (event: MouseEvent<HTMLButtonElement>) => {
    if (isStop) {
      stopProps?.onClick();
      return;
    }
    if (isLive) {
      onLiveAction?.();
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
    if (isLive) {
      onLiveAction?.();
      return;
    }
    if (nativeDisabled && !canSend) return;
    onSend?.({ alternateModifier: event.metaKey || event.ctrlKey });
  };

  const extraAttrs = isStop
    ? (stopDataAttrs ?? {})
    : isLive
      ? ({
          "data-composer-live-voice-button": "",
          "data-live-voice-mode": liveMode,
        } as const)
      : ({ "data-send": "" } as const);

  const tooltipLabel = isStop ? undefined : isLive ? liveTitle : sendTitle;
  const ariaLabel = isStop ? stopProps?.["aria-label"] : isLive ? (liveAriaLabel ?? t("composerView.startLiveVoice")) : (sendAriaLabel ?? t("composer.send.label"));

  return (
    <HintTooltip label={tooltipLabel} describe>
      <button
        type="button"
        data-composer-primary-action=""
        data-action-state={actionState}
        aria-label={ariaLabel}
        aria-pressed={isLive ? isLiveActive : undefined}
        aria-disabled={
          isStop
            ? stopProps?.["aria-disabled"]
            : isLive
              ? undefined
              : nativeDisabled
                ? undefined
                : !canSend
        }
        disabled={!isStop && !isLive && nativeDisabled ? !canSend : undefined}
        data-disabled={isStop ? stopProps?.["data-disabled"] : undefined}
        tabIndex={isStop ? stopProps?.tabIndex : undefined}
        onPointerEnter={isLive ? onLivePrepare : undefined}
        onFocus={isLive ? onLivePrepare : undefined}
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
        ) : isLive ? (
          <LiveWaveformGlyph />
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
