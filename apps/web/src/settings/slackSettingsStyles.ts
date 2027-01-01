// Shared inline styles for Settings > Channels > Slack (the page, its setup wizard and their parts).
// Neutral ink controls; color only for status dots, danger and the focus ring (dev-design FE-COLOR-RESTRAINT-01).
import type { CSSProperties } from "react";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { CARD_SURFACE } from "../cardSurface.ts";

export const MONO = '"SF Mono", ui-monospace, SFMono-Regular, Menlo, monospace';
export const SURFACE = "var(--goat2-surface, #FFFFFF)";
export const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";
export const SURFACE_MUTED = "var(--goat2-surface-muted, #F3F3F3)";
export const BORDER = "var(--goat2-border, #ECECEC)";
export const BORDER_STRONG = "var(--goat2-border-strong, #DFDFDF)";
export const DANGER = "var(--goat2-danger, #D83A3A)";
export const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";
export const WARN = "var(--goat2-status-warn, #C27A0E)";
export const PRIMARY_INK = "var(--goat2-primary-ink, #FFFFFF)";

export const rowBetween: CSSProperties = { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" };
export const rowCenter: CSSProperties = { display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" };
export const colGap = (gap: number): CSSProperties => ({ display: "flex", flexDirection: "column", gap });
export const cardStyle: CSSProperties = { ...CARD_SURFACE, padding: 16, ...colGap(12) };
export const boxStyle = (borderColor = BORDER): CSSProperties => ({ padding: "10px 12px", borderRadius: "max(1px, calc(var(--radius-control) - 2px))", border: "1px solid " + borderColor, backgroundColor: SURFACE });
export const inputStyle = (disabled?: boolean): CSSProperties => ({
  boxSizing: "border-box", width: "100%", height: 34, paddingInline: 10, borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  border: "1px solid " + BORDER_STRONG, backgroundColor: disabled ? SURFACE_SUBTLE : SURFACE, ...text(13, INK), opacity: disabled ? 0.65 : 1,
});
export const pillStyle = (tone: "neutral" | "subtle" = "neutral"): CSSProperties => ({
  display: "inline-flex", alignItems: "center", height: 22, paddingInline: 8, borderRadius: "var(--radius-mark)",
  backgroundColor: tone === "neutral" ? SURFACE_MUTED : SURFACE, border: "1px solid " + BORDER, ...text(12, MUTED, 500), whiteSpace: "nowrap",
});
export const codeChipStyle: CSSProperties = {
  fontFamily: MONO, fontSize: 12, color: INK, backgroundColor: SURFACE_MUTED,
  border: "1px solid " + BORDER, borderRadius: "max(1px, calc(var(--radius-mark) - 1px))", padding: "1px 6px",
};
export const disclosureBtnStyle: CSSProperties = { all: "unset", display: "inline-flex", alignItems: "center", gap: 6, cursor: "pointer", ...text(13, INK, 500) };
/** A neutral selectable pill (preset, channel scope): ink border when chosen, never a colored fill. */
export const choicePillStyle = (selected: boolean, disabled?: boolean): CSSProperties => ({
  boxSizing: "border-box", padding: "7px 12px", borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  border: "1px solid " + (selected ? INK : BORDER_STRONG), backgroundColor: selected ? SURFACE_MUTED : SURFACE,
  cursor: disabled ? "default" : "pointer", ...text(13, INK, selected ? 600 : 500),
});
export const primaryLinkStyle: CSSProperties = {
  boxSizing: "border-box", display: "inline-flex", alignItems: "center", gap: 6, height: 28, paddingInline: 12, borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: INK, textDecoration: "none", ...text(13, PRIMARY_INK, 500), lineHeight: "16px", whiteSpace: "nowrap",
};
export const unsavedDraftAttr = (...dirty: readonly boolean[]): "true" | undefined => (dirty.some(Boolean) ? "true" : undefined);

