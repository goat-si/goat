// The bot home's top bar actions: open a thread beside the chat, and show or hide the right panel. Real buttons on the
// shared 28px chrome button, filled only while the panel is shown (aria-pressed). data-split-opener is where focus returns
// when the split thread closes (bot-home/splitFocus.ts).
import type { ReactNode } from "react";
import { HintTooltip } from "../HintTooltip.tsx";
import { withShortcut } from "../split/paneChords.ts";

const GLYPH = { width: 16, height: 16, viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", strokeWidth: 1.75, "aria-hidden": true } as const;

export function BotTopActions({ stamp, splitLabel, splitShortcut, onSplit, panelLabel, panelShortcut, panelOpen, onTogglePanel, management }: {
  readonly stamp: ReactNode;
  readonly splitLabel: string;
  readonly splitShortcut: string;
  readonly onSplit: () => void;
  readonly panelLabel: string;
  /** null once the person bound the panel to another key. */
  readonly panelShortcut: string | null;
  readonly panelOpen: boolean;
  readonly onTogglePanel: () => void;
  readonly management?: ReactNode;
}) {
  return (
    <div style={{ alignItems: "center", display: "flex", gap: "var(--chrome-gap-topbar)" }}>
      {stamp}
      {management}
      <HintTooltip label={withShortcut(splitLabel, splitShortcut)} side="bottom">
        <button type="button" className="goat2-chrome-btn" aria-label={splitLabel} data-split-opener="" onClick={onSplit}>
          <svg {...GLYPH}><rect width="18" height="16" x="3" y="4" rx="3" /><path d="M12 4.5V19.5" /></svg>
        </button>
      </HintTooltip>
      <HintTooltip label={withShortcut(panelLabel, panelShortcut)} side="bottom">
        <button type="button" className="goat2-chrome-btn" aria-label={panelLabel} aria-pressed={panelOpen} onClick={onTogglePanel}>
          <svg {...GLYPH}><rect width="18" height="16" x="3" y="4" rx="3" /><path d="M15 4.5V19.5" /></svg>
        </button>
      </HintTooltip>
    </div>
  );
}
