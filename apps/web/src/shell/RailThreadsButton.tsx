// Leftmost rail "Threads" button using GOAT Mobile's exact Threads icon
// (iOS SF Symbol "text.alignleft" / Android Tabler IconAlignLeft) without hand-editing generated paper/parts.tsx.
import type { ButtonHTMLAttributes } from "react";
import type * as P from "../paper/parts.tsx";

export interface RailThreadsButtonProps {
  readonly active: boolean;
  readonly button: ButtonHTMLAttributes<HTMLButtonElement> | P.El;
}

export function RailThreadsButton({ active, button }: RailThreadsButtonProps) {
  const {
    role: _role,
    tabIndex: _tabIndex,
    onKeyDown,
    ...rest
  } = button as ButtonHTMLAttributes<HTMLButtonElement>;
  const stroke = active ? "var(--goat2-ink, #0D0D0D)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <button
      {...rest}
      onKeyDown={"data-rail-hover-target" in button ? onKeyDown : undefined}
      type="button"
      data-rail-threads=""
      data-active={active}
      aria-current={active ? "page" : undefined}
      style={{
        alignItems: "center",
        ...(active
          ? { backgroundColor: "var(--goat2-row-selected, var(--goat2-surface-muted, #F3F3F3))" }
          : {}),
        border: "none",
        borderRadius: "8px",
        boxSizing: "border-box",
        cursor: "pointer",
        display: "flex",
        flexShrink: "0",
        height: "var(--chrome-control-size)",
        justifyContent: "center",
        padding: 0,
        width: "var(--chrome-control-size)",
        ...(rest.style ?? {}),
      }}
    >
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
        aria-hidden="true"
        data-icon="threads-align-left"
        style={{ flexShrink: "0" }}
      >
        <path d="M4 6h16" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M4 12h10" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M4 18h14" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </button>
  );
}
