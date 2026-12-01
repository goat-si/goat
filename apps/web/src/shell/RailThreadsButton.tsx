// Leftmost rail "Threads" button using GOAT Mobile's exact Threads icon
// (iOS SF Symbol "text.alignleft" / Android Tabler IconAlignLeft) without hand-editing generated paper/parts.tsx.
import type * as P from "../paper/parts.tsx";

export interface RailThreadsButtonProps {
  readonly active: boolean;
  readonly button: P.El;
}

export function RailThreadsButton({ active, button }: RailThreadsButtonProps) {
  const stroke = active ? "var(--goat2-ink, #0D0D0D)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div
      data-rail-threads=""
      {...button}
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
        borderRadius: "8px",
        boxSizing: "border-box",
        display: "flex",
        flexShrink: "0",
        height: "30px",
        justifyContent: "center",
        width: "30px",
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
    </div>
  );
}
