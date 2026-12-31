import { CheckIcon, PlusIcon } from "../components/solar/index.tsx";

/** Whether a bot or an app is on the rail, at the end of its row in the More popover. */
export function RailPinBadge({ pinned, pinnedLabel, pinLabel }: { readonly pinned: boolean; readonly pinnedLabel: string; readonly pinLabel: string }) {
  if (pinned) {
    return (
      <span
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-overlay-item-selected, var(--goat2-surface-muted))",
          border: "var(--hairline-width, 1px) solid var(--goat2-overlay-border, var(--goat2-border))",
          borderRadius: "var(--radius-mark)",
          color: "var(--goat2-ink)",
          display: "inline-flex",
          flexShrink: 0,
          fontSize: 12,
          gap: 4,
          padding: "2px 6px",
        }}
      >
        <CheckIcon aria-hidden="true" style={{ width: 12, height: 12 }} />
        {pinnedLabel}
      </span>
    );
  }
  return (
    <span
      style={{
        alignItems: "center",
        color: "var(--goat2-muted)",
        display: "inline-flex",
        flexShrink: 0,
        fontSize: 12,
        gap: 3,
        padding: "2px 6px",
      }}
    >
      <PlusIcon aria-hidden="true" style={{ width: 12, height: 12 }} />
      {pinLabel}
    </span>
  );
}
