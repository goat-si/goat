// Quick terminal (Part 7 P1-26, MUX-2): the sidebar's 32x32 [>_] keycap (Cmd+Option+T) and the New chat composer's quiet
// "Open terminal (Cmd+J)" ghost. No dialog: the terminal opens in the open thread's folder and lands in a pane beside it.
// Terminals are thread-scoped on the host, so on the New chat screen both start that chat and open a terminal beside it
// (newChatTerminal.ts); with neither an open thread nor a New chat they say why they are unavailable.
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { TerminalGlyph } from "./muxIcons.tsx";
import "./mux.css";

export function QuickTerminalButton({ shortcut, disabledReason, hint, onOpen }: {
  readonly shortcut: string;
  readonly disabledReason: string | null;
  /** What a click does when it is more than a terminal in the open chat's folder (the New chat screen). */
  readonly hint?: string;
  readonly onOpen: () => void;
}) {
  const t = useWebT();
  const label = t("mux.quickTerminal.label");
  return (
    <HintTooltip label={disabledReason ?? (hint ?? label) + " (" + shortcut + ")"} side="bottom" describe>
      <button
        type="button"
        className="goat-mux-quick-terminal"
        data-sidebar-quick-terminal=""
        aria-label={label}
        aria-keyshortcuts={shortcut}
        aria-disabled={disabledReason !== null ? "true" : undefined}
        onClick={() => { if (disabledReason === null) onOpen(); }}
      >
        <TerminalGlyph size={14} />
      </button>
    </HintTooltip>
  );
}

export function OpenTerminalGhost({ shortcut, disabledReason, onOpen }: {
  readonly shortcut: string | null;
  readonly disabledReason: string | null;
  readonly onOpen: () => void;
}) {
  const t = useWebT();
  const label = t("mux.openTerminal.label");
  return (
    <div className="goat-mux-open-terminal-host">
      <HintTooltip label={disabledReason ?? (shortcut ? label + " (" + shortcut + ")" : label)} side="top" describe>
        <button
          type="button"
          className="goat-mux-ghost goat-mux-open-terminal"
          data-composer-open-terminal=""
          aria-label={label}
          aria-disabled={disabledReason !== null ? "true" : undefined}
          onClick={() => { if (disabledReason === null) onOpen(); }}
        >
          <TerminalGlyph size={14} />
          <span className="goat-mux-ghost-label">{label}</span>
          {shortcut ? <kbd>{"(" + shortcut + ")"}</kbd> : null}
        </button>
      </HintTooltip>
    </div>
  );
}

