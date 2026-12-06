// Physical Esc emergency-stop frontend banner, concise single-line thread history record,
// and keyboard/host listener helper with explicit-only resume (never auto-resumes).
import { useEffect, useRef, type CSSProperties } from "react";
import { useCuaCopy, type CuaLocale } from "./cuaCopy.ts";
import { StopSquareGlyph } from "./cuaIcons.tsx";

export const CUA_EMERGENCY_STOP_EVENT = "goat2:cua-emergency-stop";

export type EmergencyStopSource = "keyboard" | "host";

export interface UseEscEmergencyStopOptions {
  /** Only active while agent screen automation is controlling a surface. */
  readonly active: boolean;
  /** Called once when physical Esc (host event) or active-session Escape triggers stop. */
  readonly onEmergencyStop: (source: EmergencyStopSource) => void;
  /** Optional custom event target for tests; defaults to window. */
  readonly target?: EventTarget | null;
  /** Listen during capture phase so host-wide emergency stop runs before bubble shortcuts (e.g. stop_turn). */
  readonly capture?: boolean;
}

const MODAL_OR_POPUP_SELECTOR = [
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[role="listbox"]',
  '[contenteditable="true"]',
  '[data-slot="popover-popup"]',
  '[data-slot$="popup"]:not([data-slot="tooltip-popup"])',
  "[data-context-usage-popover]",
].join(", ");

const OPEN_DISMISSIBLE_POPUP_SELECTOR = [
  '[data-slot="popover-popup"]:not([data-closed])',
  '[data-slot="menu-popup"]:not([data-closed])',
  '[data-slot="dialog-popup"]:not([data-closed])',
  '[data-slot="alert-dialog-popup"]:not([data-closed])',
  '[data-slot="select-popup"]:not([data-closed])',
  '[data-slot="combobox-popup"]:not([data-closed])',
  '[data-slot="context-menu-popup"]:not([data-closed])',
  '[data-slot$="popup"]:not([data-slot="tooltip-popup"]):not([data-closed])',
  "[data-context-usage-popover]",
].join(", ");

function isFocusedInModalOrInput(eventTarget: EventTarget | null): boolean {
  if (typeof Element === "undefined" || !(eventTarget instanceof Element)) {
    return false;
  }
  const tag = eventTarget.tagName.toLowerCase();
  if (tag === "input" || tag === "textarea" || tag === "select") {
    return true;
  }
  if (eventTarget instanceof HTMLElement && eventTarget.isContentEditable) {
    return true;
  }
  if (eventTarget.closest(MODAL_OR_POPUP_SELECTOR) !== null) {
    return true;
  }
  return false;
}

function hasOpenDismissiblePopup(eventTarget: EventTarget | null): boolean {
  const doc =
    typeof Element !== "undefined" && eventTarget instanceof Element
      ? eventTarget.ownerDocument
      : typeof document !== "undefined"
        ? document
        : null;
  if (!doc) return false;
  return doc.querySelector(OPEN_DISMISSIBLE_POPUP_SELECTOR) !== null;
}

function isUnconditionalPanicChord(event: KeyboardEvent): boolean {
  return (
    (event.metaKey || event.ctrlKey) &&
    !event.altKey &&
    !event.shiftKey &&
    (event.key === "." || event.code === "Period")
  );
}

/**
 * Listens for host emergency-stop CustomEvents and active-session Escape key presses.
 * Never steals Escape from modals, menus, or text inputs, and stays completely inert when inactive.
 */
export function useEscEmergencyStop({
  active,
  onEmergencyStop,
  target,
  capture = false,
}: UseEscEmergencyStopOptions): void {
  const onStopRef = useRef(onEmergencyStop);
  onStopRef.current = onEmergencyStop;

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to external window keydown and host emergency-stop events only while computer use is active.
  useEffect(() => {
    if (!active) return;
    const eventTarget: EventTarget | null =
      target !== undefined ? target : typeof window !== "undefined" ? window : null;
    if (!eventTarget) return;

    const handleKeyDown = (event: Event) => {
      if (!(event instanceof KeyboardEvent)) return;
      if (isUnconditionalPanicChord(event)) {
        event.preventDefault();
        event.stopPropagation();
        onStopRef.current("keyboard");
        return;
      }
      if (event.defaultPrevented) return;
      if (event.isComposing || event.key === "Process" || event.keyCode === 229) return;
      if (event.key !== "Escape") return;
      if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (isFocusedInModalOrInput(event.target)) return;
      if (hasOpenDismissiblePopup(event.target)) return;
      event.preventDefault();
      onStopRef.current("keyboard");
    };

    const handleHostStop = () => {
      onStopRef.current("host");
    };

    eventTarget.addEventListener("keydown", handleKeyDown, capture);
    eventTarget.addEventListener(CUA_EMERGENCY_STOP_EVENT, handleHostStop);
    return () => {
      eventTarget.removeEventListener("keydown", handleKeyDown, capture);
      eventTarget.removeEventListener(CUA_EMERGENCY_STOP_EVENT, handleHostStop);
    };
  }, [active, target, capture]);
}

export interface ComputerUseEscStopNoticeProps {
  /** Explicit resume action; never auto-invoked. */
  readonly onResume: () => void;
  readonly onDismiss?: () => void;
  readonly resuming?: boolean;
  readonly targetSummary?: string | null;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

const NOTICE_STYLE: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  flexWrap: "wrap",
  padding: "10px 14px",
  borderRadius: 12,
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  color: "var(--goat2-ink, #0D0D0D)",
};

const PRIMARY_BUTTON_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  height: 28,
  padding: "0 12px",
  borderRadius: 8,
  border: "1px solid var(--goat2-ink, #0D0D0D)",
  backgroundColor: "var(--goat2-ink, #0D0D0D)",
  color: "var(--goat2-primary-ink, #FFFFFF)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  cursor: "pointer",
  whiteSpace: "nowrap",
};

const SECONDARY_BUTTON_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  height: 28,
  padding: "0 10px",
  borderRadius: 8,
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  color: "var(--goat2-ink, #0D0D0D)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  cursor: "pointer",
  whiteSpace: "nowrap",
};

export function ComputerUseEscStopNotice({
  onResume,
  onDismiss,
  resuming = false,
  targetSummary,
  locale,
  className,
}: ComputerUseEscStopNoticeProps) {
  const copy = useCuaCopy(locale);

  return (
    <div
      role="status"
      aria-live="polite"
      data-cua-esc-stop-notice=""
      className={className}
      style={NOTICE_STYLE}
    >
      <div style={{ display: "flex", alignItems: "flex-start", gap: 10, minWidth: 0, flex: "1 1 200px" }}>
        <span
          style={{
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            width: 24,
            height: 24,
            borderRadius: 999,
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            color: "var(--goat2-ink, #0D0D0D)",
            flexShrink: 0,
            marginTop: 1,
          }}
        >
          <StopSquareGlyph size={10} />
        </span>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span
            data-cua-esc-stop-headline=""
            style={{
              fontSize: 13,
              fontWeight: 600,
              lineHeight: "18px",
              color: "var(--goat2-ink, #0D0D0D)",
            }}
          >
            {copy.escStop.headline}
          </span>
          <span
            style={{
              fontSize: 12,
              fontWeight: 400,
              lineHeight: "17px",
              color: "var(--goat2-muted, #5D5D5D)",
            }}
          >
            {targetSummary && targetSummary.trim().length > 0
              ? `${copy.escStop.detail} (${targetSummary.trim()})`
              : copy.escStop.detail}
          </span>
        </div>
      </div>

      <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
        <button
          type="button"
          data-cua-esc-resume=""
          disabled={resuming}
          onClick={onResume}
          style={{
            ...PRIMARY_BUTTON_STYLE,
            opacity: resuming ? 0.6 : 1,
            cursor: resuming ? "default" : "pointer",
          }}
        >
          {resuming ? copy.escStop.resuming : copy.escStop.resume}
        </button>
        {onDismiss ? (
          <button
            type="button"
            data-cua-esc-dismiss=""
            disabled={resuming}
            onClick={onDismiss}
            style={{
              ...SECONDARY_BUTTON_STYLE,
              opacity: resuming ? 0.6 : 1,
              cursor: resuming ? "default" : "pointer",
            }}
          >
            {copy.escStop.dismiss}
          </button>
        ) : null}
      </div>
    </div>
  );
}

export interface ComputerUseEscStopHistoryLineProps {
  readonly targetSummary?: string | null;
  readonly timestampLabel?: string | null;
  readonly onResume?: () => void;
  readonly resuming?: boolean;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

/** Concise single-line thread history record for an Esc emergency stop event. */
export function ComputerUseEscStopHistoryLine({
  targetSummary,
  timestampLabel,
  onResume,
  resuming = false,
  locale,
  className,
}: ComputerUseEscStopHistoryLineProps) {
  const copy = useCuaCopy(locale);

  return (
    <div
      data-cua-esc-history-line=""
      className={className}
      style={{
        display: "flex",
        alignItems: "center",
        gap: 8,
        minWidth: 0,
        padding: "4px 0",
        color: "var(--goat2-muted, #5D5D5D)",
        fontSize: 12,
        lineHeight: "17px",
      }}
    >
      <span
        style={{
          display: "inline-flex",
          alignItems: "center",
          color: "var(--goat2-ink, #0D0D0D)",
        }}
      >
        <StopSquareGlyph size={10} />
      </span>
      <span
        style={{
          color: "var(--goat2-ink, #0D0D0D)",
          fontWeight: 500,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {copy.escStop.historyLine(targetSummary)}
      </span>
      {timestampLabel ? (
        <span
          data-cua-esc-timestamp=""
          style={{
            color: "var(--goat2-faint, #8F8F8F)",
            fontSize: 11,
            fontVariantNumeric: "tabular-nums",
            flexShrink: 0,
          }}
        >
          {timestampLabel}
        </span>
      ) : null}
      {onResume ? (
        <button
          type="button"
          data-cua-esc-history-resume=""
          disabled={resuming}
          onClick={onResume}
          style={{
            marginLeft: "auto",
            height: 22,
            padding: "0 9px",
            borderRadius: 6,
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            color: "var(--goat2-ink, #0D0D0D)",
            fontSize: 11,
            fontWeight: 500,
            cursor: resuming ? "default" : "pointer",
            opacity: resuming ? 0.55 : 1,
            flexShrink: 0,
          }}
        >
          {resuming ? copy.escStop.resuming : copy.escStop.resume}
        </button>
      ) : null}
    </div>
  );
}
