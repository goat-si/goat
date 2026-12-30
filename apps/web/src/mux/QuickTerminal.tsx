// Terminals belong to threads, so both shortcuts need an open thread or a New chat they can start silently.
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

