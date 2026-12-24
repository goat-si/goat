// Neutral-chrome Computer Use status pill covering all 7 live states with EN/KO i18n.
// Color appears only in semantic status dots (--signal-needs waiting, ready green, warn amber).
import type { CSSProperties } from "react";
import {
  useCuaCopy,
  type ComputerUseSessionStatus,
  type CuaLocale,
} from "./cuaCopy.ts";
import {
  CursorArrowGlyph,
  HandControlGlyph,
  LockGlyph,
  PauseGlyph,
  PermissionKeyGlyph,
  StopSquareGlyph,
} from "./cuaIcons.tsx";

export type { ComputerUseSessionStatus };

export interface ComputerUseStatusPillProps {
  readonly status: ComputerUseSessionStatus;
  /** Bot name used in "Return to {bot}" when status is "user_controlling". */
  readonly botName?: string | null;
  /** When true on "private_paused", displays "Paused, you used the screen · Resume". */
  readonly pausedByHumanInput?: boolean;
  /** Disables action buttons while a state transition is in flight. */
  readonly busy?: boolean;
  /** Renders as a borderless 1-line attached composer cap row instead of a standalone pill cluster. */
  readonly attached?: boolean;
  /** Suppresses Resume / Open settings buttons already owned by an active composer request drawer. */
  readonly hideDuplicateActions?: boolean;
  readonly onReturnToBot?: () => void;
  readonly onResume?: () => void;
  readonly onStop?: () => void;
  readonly onOpenSettings?: () => void;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

const PILL_CONTAINER_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  flexWrap: "wrap",
  gap: 8,
  minWidth: 0,
};

const ATTACHED_CONTAINER_STYLE: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  flexWrap: "nowrap",
  gap: 8,
  width: "100%",
  minWidth: 0,
  minHeight: 30,
};

const PILL_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
  height: 24,
  padding: "0 10px",
  borderRadius: 999,
  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  color: "var(--goat2-ink, #0D0D0D)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  whiteSpace: "nowrap",
};

const ATTACHED_LABEL_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
  minWidth: 0,
  color: "var(--goat2-ink, #0D0D0D)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  whiteSpace: "nowrap",
  overflow: "hidden",
  textOverflow: "ellipsis",
};

const ACTION_BUTTON_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 5,
  height: 24,
  padding: "0 10px",
  borderRadius: 999,
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  color: "var(--goat2-ink, #0D0D0D)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  cursor: "pointer",
  whiteSpace: "nowrap",
  flexShrink: 0,
};

const ATTACHED_ACTION_BUTTON_STYLE: CSSProperties = {
  ...ACTION_BUTTON_STYLE,
  height: 22,
  padding: "0 8px",
  borderRadius: "var(--radius-mark)",
};

const ESC_HINT_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 4,
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  color: "var(--goat2-muted, #5D5D5D)",
  whiteSpace: "nowrap",
};

function StatusDot({ color }: { readonly color: string }) {
  return (
    <span
      aria-hidden="true"
      data-cua-status-dot=""
      style={{
        width: 6,
        height: 6,
        borderRadius: 999,
        backgroundColor: color,
        flexShrink: 0,
      }}
    />
  );
}

function StatusGlyph({ status }: { readonly status: ComputerUseSessionStatus }) {
  switch (status) {
    case "agent_controlling":
      return (
        <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
          <StatusDot color="var(--goat2-status-ready, #1F9D55)" />
          <CursorArrowGlyph size={11} />
        </span>
      );
    case "user_controlling":
      return <HandControlGlyph size={12} />;
    case "waiting_for_you":
      return <StatusDot color="var(--signal-needs)" />;
    case "private_paused":
      return <PauseGlyph size={11} />;
    case "screen_locked":
      return <LockGlyph size={11} />;
    case "permission_needed":
      return (
        <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
          <StatusDot color="var(--goat2-status-warn, #C27A0E)" />
          <PermissionKeyGlyph size={11} />
        </span>
      );
    case "stopped":
      return <StopSquareGlyph size={10} />;
  }
}

export function ComputerUseStatusPill({
  status,
  botName,
  pausedByHumanInput = false,
  busy = false,
  attached = false,
  hideDuplicateActions = false,
  onReturnToBot,
  onResume,
  onStop,
  onOpenSettings,
  locale,
  className,
}: ComputerUseStatusPillProps) {
  const copy = useCuaCopy(locale);
  const resolvedBot = botName && botName.trim().length > 0 ? botName.trim() : "GOAT";
  const label = copy.statusPills.labels[status];
  const buttonStyle = attached ? ATTACHED_ACTION_BUTTON_STYLE : ACTION_BUTTON_STYLE;

  return (
    <div
      data-cua-status-container=""
      data-cua-status={status}
      className={className}
      style={attached ? ATTACHED_CONTAINER_STYLE : PILL_CONTAINER_STYLE}
    >
      <span role="status" data-cua-status-pill={status} style={attached ? ATTACHED_LABEL_STYLE : PILL_STYLE}>
        <StatusGlyph status={status} />
        <span style={attached ? { overflow: "hidden", textOverflow: "ellipsis" } : undefined}>{label}</span>
      </span>

      {status === "agent_controlling" ? (
        onStop ? (
          <button
            type="button"
            data-cua-esc-hint=""
            aria-label={copy.statusPills.stopControlAria}
            disabled={busy}
            onClick={onStop}
            style={{
              ...buttonStyle,
              color: "var(--goat2-muted, #5D5D5D)",
              opacity: busy ? 0.55 : 1,
              cursor: busy ? "default" : "pointer",
            }}
          >
            <StopSquareGlyph size={9} />
            <span>{copy.statusPills.escToStop}</span>
          </button>
        ) : (
          <span data-cua-esc-hint="" style={ESC_HINT_STYLE}>
            {copy.statusPills.escToStop}
          </span>
        )
      ) : null}

      {status === "user_controlling" ? (
        <button
          type="button"
          data-cua-return-to-bot=""
          disabled={busy || !onReturnToBot}
          onClick={onReturnToBot}
          style={{
            ...buttonStyle,
            opacity: busy || !onReturnToBot ? 0.55 : 1,
            cursor: busy || !onReturnToBot ? "default" : "pointer",
          }}
        >
          {copy.statusPills.returnToBot(resolvedBot)}
        </button>
      ) : null}

      {status === "private_paused" && pausedByHumanInput && !hideDuplicateActions ? (
        <span
          data-cua-human-paused=""
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 6,
            fontSize: 12,
            color: "var(--goat2-muted, #5D5D5D)",
            minWidth: 0,
            flexShrink: 0,
          }}
        >
          <span>{copy.statusPills.humanPausedPrefix}</span>
          <span aria-hidden="true">·</span>
          <button
            type="button"
            data-cua-human-resume=""
            disabled={busy || !onResume}
            onClick={onResume}
            style={{
              ...buttonStyle,
              opacity: busy || !onResume ? 0.55 : 1,
              cursor: busy || !onResume ? "default" : "pointer",
            }}
          >
            {copy.statusPills.resume}
          </button>
        </span>
      ) : null}

      {status === "permission_needed" && onOpenSettings && !hideDuplicateActions ? (
        <button
          type="button"
          data-cua-open-settings-pill=""
          disabled={busy}
          onClick={onOpenSettings}
          style={{
            ...buttonStyle,
            opacity: busy ? 0.55 : 1,
            cursor: busy ? "default" : "pointer",
          }}
        >
          {copy.statusPills.openSettings}
        </button>
      ) : null}
    </div>
  );
}
