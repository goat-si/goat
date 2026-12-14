import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { PencilGlyph } from "./muxIcons.tsx";

export function PaneTitle({ title, onRename }: {
  readonly title: string;
  readonly onRename?: ((value: string | null) => void) | undefined;
}) {
  const t = useWebT();
  const [renaming, setRenaming] = useState(false);
  return (
    <>
      {renaming && onRename ? (
        <input
          className="goat-mux-term-rename"
          aria-label={t("mux.terminal.renameInput")}
          defaultValue={title}
          autoFocus
          data-terminal-rename=""
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter") { onRename(event.currentTarget.value.trim() || null); setRenaming(false); }
            else if (event.key === "Escape") { event.stopPropagation(); setRenaming(false); }
          }}
          onBlur={(event) => { onRename(event.currentTarget.value.trim() || null); setRenaming(false); }}
        />
      ) : <span className="goat-mux-pane-title">{title}</span>}
      {!renaming && onRename ? (
        <button type="button" className="goat-mux-icon-button" aria-label={t("mux.terminal.rename")} data-terminal-rename-button="" onClick={() => setRenaming(true)}>
          <PencilGlyph />
        </button>
      ) : null}
    </>
  );
}
