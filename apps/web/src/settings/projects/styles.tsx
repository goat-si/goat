import { Children, Fragment, type CSSProperties, type HTMLAttributes, type ReactNode } from "react";
import { CARD_SURFACE } from "../../cardSurface.ts";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";

/** "needs" is the amber of "needs you": a sign-in the person owes. "warn" is a warning. */
export type PillTone = "ready" | "info" | "needs" | "warn" | "danger" | "muted";

export const PAGE_SHELL: CSSProperties = {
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
  gap: 24,
};

export const CARD_STYLE: CSSProperties = {
  ...CARD_SURFACE,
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
  backgroundColor: "var(--surface-code-well)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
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
  borderRadius: "var(--radius-mark)",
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
  borderRadius: "max(1px, calc(var(--radius-control) - 3px))",
  padding: "5px 28px 5px 10px",
  cursor: "pointer",
  ...text(12, INK, 500),
};

export const SECONDARY_BUTTON: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "5px 10px",
  flexShrink: 0,
  ...text(12, INK, 500),
};

export const PRIMARY_BUTTON: CSSProperties = {
  backgroundColor: INK,
  border: "1px solid transparent",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "5px 12px",
  flexShrink: 0,
  ...text(12, "var(--goat2-primary-ink, #FFFFFF)", 500),
};

export function disabledStyle(disabled?: boolean): CSSProperties {
  return disabled ? { opacity: 0.55, cursor: "default" } : {};
}

function toneDotColor(tone: PillTone): string {
  switch (tone) {
    case "ready":
      return "var(--goat2-status-ready, #1F9D55)";
    case "info":
      return "var(--goat2-status-info)";
    case "needs":
      return "var(--signal-needs)";
    case "warn":
      return "var(--goat2-status-warn, #C27A0E)";
    case "danger":
      return "var(--goat2-danger, #D83A3A)";
    default:
      return FAINT;
  }
}

/** The words of a failure (DESIGN.md §2.3). */
export const DANGER_TEXT = "var(--goat2-danger-text, var(--goat2-danger, #B42318))";

/**
 * A state as quiet text, with a dot when the state has a colour to show (DESIGN.md §2.3: no pill for a state). A failure
 * also colours its words. data-* and aria attributes go to the outer element.
 */
export function StatusPill({
  label,
  tone = "muted",
  dot = false,
  ...rest
}: {
  readonly label: ReactNode;
  readonly tone?: PillTone;
  readonly dot?: boolean;
} & Omit<HTMLAttributes<HTMLSpanElement>, "children" | "style">) {
  return (
    <span
      data-status-pill={tone}
      {...rest}
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 6,
        ...text(12, tone === "danger" ? DANGER_TEXT : MUTED),
        fontVariantNumeric: "tabular-nums",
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

/** Facts beside each other on one line, a middle dot between them. */
export function FactRow({ children }: { readonly children: ReactNode }) {
  return (
    <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
      {Children.toArray(children).map((child, index) => (
        <Fragment key={index}>
          {index > 0 ? <span aria-hidden="true" style={text(12, FAINT)}>·</span> : null}
          {child}
        </Fragment>
      ))}
    </div>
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
