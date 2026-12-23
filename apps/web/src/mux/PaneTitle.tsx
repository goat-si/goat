import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { PencilGlyph } from "./muxIcons.tsx";

/** A pane's title and its rename field. `editing` hands the field to the caller (the pane menu's Rename); without it the
 * pencil opens it. */
export function PaneTitle({ title, inputLabel, onRename, editing }: {
  readonly title: string;
  readonly inputLabel?: string | undefined;
  readonly onRename?: ((value: string | null) => void) | undefined;
  readonly editing?: { readonly on: boolean; readonly set: (on: boolean) => void; readonly pencil: boolean } | undefined;
}) {
  const t = useWebT();
  const [own, setOwn] = useState(false);
  const renaming = editing?.on ?? own;
  const setRenaming = editing?.set ?? setOwn;
  return (
    <>
      {renaming && onRename ? (
        <input
          className="goat-mux-term-rename"
          aria-label={inputLabel ?? t("mux.terminal.renameInput")}
          defaultValue={title}
          autoFocus
          onFocus={(event) => event.currentTarget.select()}
          data-terminal-rename=""
          onKeyDown={(event) => {
            if (isImeComposingEvent(event)) return;
            if (event.key === "Enter") { onRename(event.currentTarget.value.trim() || null); setRenaming(false); }
            else if (event.key === "Escape") { event.stopPropagation(); setRenaming(false); }
          }}
          onBlur={(event) => { onRename(event.currentTarget.value.trim() || null); setRenaming(false); }}
        />
      ) : <span className="goat-mux-pane-title">{title}</span>}
      {!renaming && onRename && editing?.pencil !== false ? (
        <button type="button" className="goat2-pane-btn" aria-label={t("mux.terminal.rename")} data-terminal-rename-button="" onClick={() => setRenaming(true)}>
          <PencilGlyph />
        </button>
      ) : null}
    </>
  );
}
