// Shared Recessed Precision / Layered Neutral styles for CloudAuthGate and AccountMeshJoinPanel.
import type { CSSProperties } from "react";

export const FONT = '"SF Pro", system-ui, sans-serif';
export const MONO = "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace";
export const INK = "var(--onb-fg-primary)";
export const MUTED = "var(--onb-fg-muted)";
export const BORDER = "var(--onb-border-subtle)";
export const BORDER_BEVEL = "var(--onb-border-bevel)";
export const WELL = "var(--onb-well)";
export const CODE_WELL = "var(--onb-code-well)";
export const BEVEL_INNER = "var(--onb-bevel-inner)";
export const DANGER = "var(--goat2-danger, #D83A3A)";
export const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";
export const READY_BORDER = "color-mix(in srgb, var(--goat2-status-ready, #1F9D55) 35%, var(--onb-border-subtle))";

export const SHELL_STYLE: CSSProperties = {
  position: "fixed",
  inset: 0,
  zIndex: 60,
  minHeight: "100dvh",
  overflowY: "auto",
  backgroundColor: WELL,
  display: "flex",
  alignItems: "flex-start",
  justifyContent: "center",
  // viewport-fit=cover lets a phone draw under the notch and home indicator; keep the gate clear of them.
  padding:
    "max(24px, env(safe-area-inset-top)) max(24px, env(safe-area-inset-right)) max(24px, env(safe-area-inset-bottom)) max(24px, env(safe-area-inset-left))",
  boxSizing: "border-box",
};

export const COLUMN_STYLE: CSSProperties = {
  width: "100%",
  maxWidth: 420,
  margin: "auto",
  boxSizing: "border-box",
};

export const CARD_STYLE: CSSProperties = {
  padding: 24,
  display: "flex",
  flexDirection: "column",
  gap: 16,
  boxSizing: "border-box",
};

export const PRIMARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "flex-start",
  justifyContent: "center",
  gap: 8,
  width: "100%",
  minHeight: 40,
  padding: "8px 14px",
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 500,
  lineHeight: "18px",
  cursor: "pointer",
  boxSizing: "border-box",
};

export const SECONDARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "flex-start",
  justifyContent: "center",
  gap: 8,
  width: "100%",
  minHeight: 40,
  padding: "8px 14px",
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 500,
  lineHeight: "18px",
  cursor: "pointer",
  boxSizing: "border-box",
};

export const COMPACT_BTN: CSSProperties = {
  ...SECONDARY_BTN,
  width: "auto",
  minHeight: 34,
  padding: "6px 12px",
  fontSize: 12,
};

export const QUIET_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "flex-start",
  justifyContent: "center",
  padding: "6px 12px",
  minHeight: 36,
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 500,
  lineHeight: "18px",
  cursor: "pointer",
  boxSizing: "border-box",
};

export const SUBTLE_BOX: CSSProperties = {
  padding: 14,
  display: "flex",
  flexDirection: "column",
  gap: 10,
};

export const ALERT_BOX: CSSProperties = {
  backgroundColor: CODE_WELL,
  border: `1px solid ${DANGER_BORDER}`,
  borderRadius: 10,
  padding: "10px 12px",
  color: DANGER,
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "18px",
};

export const SUCCESS_BOX: CSSProperties = {
  backgroundColor: CODE_WELL,
  border: `1px solid ${READY_BORDER}`,
  borderRadius: 10,
  padding: "10px 12px",
  color: INK,
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "18px",
};

export const CODE_INPUT_STYLE: CSSProperties = {
  width: "100%",
  minHeight: 40,
  padding: "8px 12px",
  borderRadius: 10,
  border: `1px solid ${BORDER_BEVEL}`,
  backgroundColor: BEVEL_INNER,
  color: INK,
  fontFamily: MONO,
  fontSize: 14,
  fontVariantNumeric: "tabular-nums",
  letterSpacing: "0.08em",
  textTransform: "uppercase",
  boxSizing: "border-box",
};
