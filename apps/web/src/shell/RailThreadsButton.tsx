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
  const stroke = active ? "var(--fg-primary)" : "var(--fg-muted)";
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
          ? { backgroundColor: "var(--surface-row-selected)" }
          : {}),
        border: "none",
        borderRadius: "calc(var(--radius-control) - 2px)",
        boxSizing: "border-box",
        cursor: "pointer",
        display: "flex",
        flexShrink: "0",
        height: "30px",
        justifyContent: "center",
        padding: 0,
        width: "30px",
        ...(rest.style ?? {}),
      }}
    >
      <svg
        width="17"
        height="17"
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
