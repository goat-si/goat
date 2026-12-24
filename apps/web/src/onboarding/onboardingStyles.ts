// Shared quiet-chrome tokens, layout styles, and SAS formatting helper for onboarding surfaces.
import type { CSSProperties } from "react";
import "./onboarding.css";

export const SANS_FONT =
  'var(--font-sans, -apple-system, BlinkMacSystemFont, "Inter Variable", "Segoe UI", system-ui, sans-serif)';
export const MONO_FONT =
  'var(--font-mono, "SF Mono", "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace)';

/** Formats a 6-digit SAS verification code into a calm two-group display (e.g. "123 456"). */
export function formatSasCode(rawCode: string): string {
  const compact = rawCode.replace(/\s+/g, "").trim();
  if (/^\d{6}$/.test(compact)) {
    return `${compact.slice(0, 3)} ${compact.slice(3, 6)}`;
  }
  const digits = compact.replace(/\D+/g, "");
  if (digits.length === 6) {
    return `${digits.slice(0, 3)} ${digits.slice(3, 6)}`;
  }
  if (compact.length > 3 && compact.length % 3 === 0) {
    const groups: string[] = [];
    for (let index = 0; index < compact.length; index += 3) {
      groups.push(compact.slice(index, index + 3));
    }
    return groups.join(" ");
  }
  return compact;
}

export const cardSurfaceStyle: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 480,
  maxHeight: "calc(100dvh - 48px)",
  overflowY: "auto",
  backgroundColor: "var(--goat2-surface)",
  color: "var(--goat2-ink)",
  border: "1px solid var(--goat2-card-border)",
  borderRadius: "var(--radius-menu)",
  padding: 24,
  fontFamily: SANS_FONT,
  display: "flex",
  flexDirection: "column",
  gap: 20,
};

export const dockCardStyle: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 420,
  backgroundColor: "var(--goat2-surface)",
  color: "var(--goat2-ink)",
  border: "1px solid var(--goat2-card-border)",
  borderRadius: "var(--radius-row)",
  padding: 20,
  fontFamily: SANS_FONT,
  display: "flex",
  flexDirection: "column",
  gap: 16,
  boxShadow: "var(--goat2-shadow-popover)",
};

export const headerStackStyle: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 6,
};

export const headerMetaRowStyle: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
};

export const eyebrowStyle: CSSProperties = {
  fontSize: 12,
  fontWeight: 600,
  letterSpacing: "0.02em",
  color: "var(--goat2-muted)",
  margin: 0,
};

export const stepProgressStyle: CSSProperties = {
  fontSize: 12,
  fontWeight: 500,
  color: "var(--goat2-faint)",
  fontVariantNumeric: "tabular-nums",
};

export const headingStyle: CSSProperties = {
  margin: 0,
  fontSize: 20,
  lineHeight: "26px",
  fontWeight: 600,
  letterSpacing: "-0.015em",
  color: "var(--goat2-ink)",
};

export const dockHeadingStyle: CSSProperties = {
  margin: 0,
  fontSize: 16,
  lineHeight: "22px",
  fontWeight: 600,
  letterSpacing: "-0.01em",
  color: "var(--goat2-ink)",
};

export const subtitleStyle: CSSProperties = {
  margin: 0,
  fontSize: 13.5,
  lineHeight: "20px",
  color: "var(--goat2-muted)",
};

export const insetPanelStyle: CSSProperties = {
  boxSizing: "border-box",
  backgroundColor: "var(--goat2-surface-subtle)",
  border: "1px solid var(--goat2-border)",
  borderRadius: "var(--radius-control)",
  padding: 14,
  display: "flex",
  flexDirection: "column",
  gap: 10,
};

export const sasPlateStyle: CSSProperties = {
  boxSizing: "border-box",
  backgroundColor: "var(--goat2-surface-subtle)",
  border: "1px solid var(--goat2-border-strong)",
  borderRadius: "var(--radius-control)",
  paddingBlock: 16,
  paddingInline: 20,
  display: "flex",
  flexDirection: "column",
  alignItems: "center",
  gap: 6,
};

export const sasCodeTextStyle: CSSProperties = {
  fontFamily: MONO_FONT,
  fontSize: 28,
  lineHeight: "34px",
  fontWeight: 600,
  letterSpacing: "0.14em",
  fontVariantNumeric: "tabular-nums",
  color: "var(--goat2-ink)",
};

export const primaryButtonStyle: CSSProperties = {
  boxSizing: "border-box",
  appearance: "none",
  border: "1px solid transparent",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: "var(--goat2-ink)",
  color: "var(--goat2-primary-ink)",
  fontFamily: SANS_FONT,
  fontSize: 13.5,
  lineHeight: "18px",
  fontWeight: 600,
  paddingBlock: 9,
  paddingInline: 14,
  cursor: "pointer",
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
};

export const secondaryButtonStyle: CSSProperties = {
  boxSizing: "border-box",
  appearance: "none",
  border: "1px solid var(--goat2-border-strong)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: "var(--goat2-surface)",
  color: "var(--goat2-ink)",
  fontFamily: SANS_FONT,
  fontSize: 13.5,
  lineHeight: "18px",
  fontWeight: 500,
  paddingBlock: 9,
  paddingInline: 14,
  cursor: "pointer",
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
};

export const ghostButtonStyle: CSSProperties = {
  boxSizing: "border-box",
  appearance: "none",
  border: "1px solid transparent",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: "transparent",
  color: "var(--goat2-muted)",
  fontFamily: SANS_FONT,
  fontSize: 13,
  lineHeight: "18px",
  fontWeight: 500,
  paddingBlock: 7,
  paddingInline: 10,
  cursor: "pointer",
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 6,
};

export const dangerButtonStyle: CSSProperties = {
  boxSizing: "border-box",
  appearance: "none",
  border: "1px solid var(--goat2-danger-border)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: "var(--goat2-surface)",
  color: "var(--goat2-danger-text)",
  fontFamily: SANS_FONT,
  fontSize: 13.5,
  lineHeight: "18px",
  fontWeight: 600,
  paddingBlock: 9,
  paddingInline: 14,
  cursor: "pointer",
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
};

export const compactButtonStyle: CSSProperties = {
  paddingBlock: 6,
  paddingInline: 11,
  fontSize: 12.5,
  lineHeight: "16px",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
};

export const textInputStyle: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  border: "1px solid var(--goat2-input-border)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: "var(--goat2-surface)",
  color: "var(--goat2-ink)",
  fontFamily: MONO_FONT,
  fontSize: 13,
  lineHeight: "18px",
  paddingBlock: 8,
  paddingInline: 10,
};

export const switchTrackStyle = (checked: boolean, disabled: boolean): CSSProperties => ({
  boxSizing: "border-box",
  appearance: "none",
  position: "relative",
  width: 36,
  height: 20,
  padding: 2,
  borderRadius: 999,
  border: "none",
  backgroundColor: checked ? "var(--fg-primary, var(--goat2-ink))" : "var(--goat2-toggle-off)",
  cursor: disabled ? "not-allowed" : "pointer",
  opacity: disabled ? 0.5 : 1,
  display: "inline-flex",
  alignItems: "center",
  flexShrink: 0,
});

export const switchThumbStyle = (checked: boolean): CSSProperties => ({
  width: 16,
  height: 16,
  borderRadius: 999,
  backgroundColor: "var(--goat2-surface)",
  boxShadow: "var(--goat2-shadow-switch-thumb)",
  transform: checked ? "translateX(16px)" : "translateX(0px)",
  display: "block",
});

export function disabledStyle(disabled: boolean): CSSProperties {
  return disabled ? { opacity: 0.48, cursor: "not-allowed" } : {};
}
