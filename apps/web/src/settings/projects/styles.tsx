import type { CSSProperties, ReactNode } from "react";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";

export type PillTone = "ready" | "info" | "warn" | "danger" | "muted";

export const PAGE_SHELL: CSSProperties = {
  backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))",
  display: "flex",
  flex: "1 1 0%",
  justifyContent: "center",
  minWidth: 0,
  overflow: "auto",
};

export const PAGE_COLUMN: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 720,
  padding: "28px min(28px, 5vw) 48px",
  display: "flex",
  flexDirection: "column",
  gap: 18,
};

export const CARD_STYLE: CSSProperties = {
  backgroundColor: "var(--surface-well, var(--goat2-surface, #FFFFFF))",
  border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
  borderRadius: 12,
  padding: "18px 20px",
  display: "flex",
  flexDirection: "column",
  gap: 14,
};

export const DANGER_CARD_STYLE: CSSProperties = {
  ...CARD_STYLE,
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
};

export const SUBTLE_BOX_STYLE: CSSProperties = {
  backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #FAFAFA))",
  border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
  borderRadius: 8,
  padding: "10px 12px",
  display: "flex",
  flexDirection: "column",
  gap: 8,
};

export const MONO_TEXT: CSSProperties = {
  fontFamily: "var(--font-mono, ui-monospace, monospace)",
  overflowWrap: "anywhere",
};

export const INPUT_STYLE: CSSProperties = {
  boxSizing: "border-box",
  backgroundColor: "var(--goat2-input-bg, #FFFFFF)",
  color: INK,
  border: "1px solid var(--goat2-input-border, #DADADA)",
  borderRadius: 6,
  padding: "6px 9px",
  ...text(13, INK),
};

export const SELECT_STYLE: CSSProperties = {
  appearance: "none",
  WebkitAppearance: "none",
  boxSizing: "border-box",
  backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
  color: INK,
  border: "1px solid var(--goat2-input-border, #D8DADF)",
  borderRadius: 7,
  padding: "5px 28px 5px 10px",
  cursor: "pointer",
  ...text(12, INK, 500),
};

export const SECONDARY_BUTTON: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  borderRadius: 6,
  cursor: "pointer",
  padding: "5px 10px",
  flexShrink: 0,
  ...text(12, INK, 500),
};

export const PRIMARY_BUTTON: CSSProperties = {
  backgroundColor: INK,
  border: "1px solid transparent",
  borderRadius: 6,
  cursor: "pointer",
  padding: "5px 12px",
  flexShrink: 0,
  ...text(12, "var(--goat2-primary-ink, #FFFFFF)", 500),
};

export const SEGMENT_TRACK: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 2,
  padding: 2,
  borderRadius: 8,
  backgroundColor: "var(--goat2-seg-track, #F3F3F3)",
  border: "1px solid var(--goat2-border, #ECECEC)",
};

export function segmentButtonStyle(active: boolean): CSSProperties {
  return {
    backgroundColor: active ? "var(--goat2-seg-active, #FFFFFF)" : "transparent",
    border: active ? "1px solid var(--goat2-border, #ECECEC)" : "1px solid transparent",
    borderRadius: 6,
    cursor: "pointer",
    padding: "4px 10px",
    ...text(12, active ? INK : MUTED, active ? 500 : undefined),
  };
}

export function disabledStyle(disabled?: boolean): CSSProperties {
  return disabled ? { opacity: 0.55, cursor: "default" } : {};
}

function toneDotColor(tone: PillTone): string {
  switch (tone) {
    case "ready":
      return "var(--goat2-status-ready, #1F9D55)";
    case "info":
      return "var(--signal-needs, var(--goat2-status-info, #0169CC))";
    case "warn":
      return "var(--goat2-status-warn, #C27A0E)";
    case "danger":
      return "var(--goat2-danger, #D83A3A)";
    default:
      return FAINT;
  }
}

export function StatusPill({
  label,
  tone = "muted",
  dot = false,
}: {
  readonly label: string;
  readonly tone?: PillTone;
  readonly dot?: boolean;
}) {
  return (
    <span
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 6,
        backgroundColor: "var(--surface-code-well, var(--goat2-surface-muted, #F3F3F3))",
        border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
        borderRadius: 999,
        padding: "2px 9px",
        ...text(12, tone === "danger" ? "var(--goat2-danger-text, var(--goat2-danger, #B42318))" : MUTED, 500),
        whiteSpace: "nowrap",
      }}
    >
      {dot && (
        <span
          aria-hidden="true"
          style={{
            width: 6,
            height: 6,
            borderRadius: 999,
            backgroundColor: toneDotColor(tone),
            flexShrink: 0,
          }}
        />
      )}
      {label}
    </span>
  );
}

export function SettingRow({
  label,
  description,
  first = false,
  monoDescription = false,
  children,
}: {
  readonly label: string;
  readonly description?: string;
  readonly first?: boolean;
  readonly monoDescription?: boolean;
  readonly children: ReactNode;
}) {
  return (
    <div
      style={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 18,
        paddingTop: first ? 0 : 14,
        borderTop: first ? undefined : `1px solid ${LINE}`,
        flexWrap: "wrap",
      }}
    >
      <div style={{ flex: "1 1 240px", minWidth: 0, display: "flex", flexDirection: "column", gap: 3 }}>
        <div style={text(13, INK, 500)}>{label}</div>
        {description && (
          <div
            style={{
              ...text(12, MUTED),
              ...(monoDescription ? MONO_TEXT : { overflowWrap: "anywhere" }),
            }}
          >
            {description}
          </div>
        )}
      </div>
      <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0, flexWrap: "wrap" }}>
        {children}
      </div>
    </div>
  );
}

export function CardHeader({
  title,
  description,
  action,
}: {
  readonly title: string;
  readonly description?: string;
  readonly action?: ReactNode;
}) {
  return (
    <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
      <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
        <h3 style={{ ...text(14, INK, 600), margin: 0 }}>{title}</h3>
        {description && <p style={{ ...text(12, MUTED), margin: 0 }}>{description}</p>}
      </div>
      {action ? <div style={{ flexShrink: 0 }}>{action}</div> : null}
    </div>
  );
}
