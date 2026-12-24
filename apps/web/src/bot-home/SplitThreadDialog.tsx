import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { XIcon } from "../components/solar/index.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

/** Picks the thread shown beside the bot chat. Focus stays in the search field: the arrows move the highlighted row
 * (aria-activedescendant), Enter opens it, Escape closes and gives focus back to where it was. */
export function SplitThreadDialog({ cards, currentThreadId, onClose, onSelect }: {
  cards: Readonly<Record<string, ThreadCard>>; currentThreadId: string | null;
  onClose: () => void; onSelect: (id: string) => void;
}) {
  const t = useWebT();
  const titleId = useId();
  const listId = useId();
  const [query, setQuery] = useState("");
  const [highlighted, setHighlighted] = useState(0);
  const dialog = useRef<HTMLDivElement>(null);
  // ratchet-allow react-effect-hooks -- modal entry owns initial focus and restores the prior element on close.
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    dialog.current?.querySelector<HTMLInputElement>("input")?.focus();
    return () => previous?.focus();
  }, []);
  const matches = Object.entries(cards)
    .filter(([id, card]) => id !== currentThreadId && !card.archivedAt && card.title.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()))
    .sort(([, a], [, b]) => b.updatedAt.localeCompare(a.updatedAt));
  // The list can shrink under the highlight (a filter, a thread archived elsewhere).
  const active = Math.min(highlighted, matches.length - 1);
  const optionId = (index: number) => listId + "-" + index;
  const highlight = (index: number) => {
    setHighlighted(index);
    const row = document.getElementById(optionId(index));
    if (typeof row?.scrollIntoView === "function") row.scrollIntoView({ block: "nearest" });
  };
  const onSearchKey = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event) || matches.length === 0) return;
    if (event.key === "ArrowDown") highlight((active + 1) % matches.length);
    else if (event.key === "ArrowUp") highlight((active + matches.length - 1) % matches.length);
    else if (event.key === "Enter") onSelect((matches[active] as [string, ThreadCard])[0]);
    else return;
    event.preventDefault();
  };
  return <div data-split-dialog-backdrop="" className="goat2-modal-backdrop" onClick={(e) => { if (e.target === e.currentTarget) onClose(); }} style={{ zIndex: 100 }}>
    <div ref={dialog} role="dialog" aria-modal="true" aria-labelledby={titleId} className="goat2-modal-dialog" onKeyDown={(e) => {
      if (isImeComposingEvent(e)) return;
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); }
      if (e.key === "Tab") {
        const items = Array.from(dialog.current?.querySelectorAll<HTMLElement>('input, button:not([tabindex="-1"])') ?? []);
        const first = items[0], last = items.at(-1);
        if (first === undefined || last === undefined) return;
        if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
        else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
      }
    }} style={{ maxWidth: 440 }}>
      <div className="goat2-modal-header">
        <h2 id={titleId} className="goat2-modal-title">{t("split.open")}</h2>
        <button type="button" className="goat2-modal-close" onClick={onClose} aria-label={t("split.dismiss")}>
          <XIcon aria-hidden="true" style={{ width: 16, height: 16 }} />
        </button>
      </div>
      <div className="goat2-modal-body" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <input aria-label={t("split.search")} placeholder={t("split.search")} className="goat2-modal-input" role="combobox" aria-expanded={matches.length > 0} aria-controls={listId} aria-autocomplete="list"
          aria-activedescendant={active >= 0 ? optionId(active) : undefined} value={query} onChange={(e) => { setQuery(e.target.value); setHighlighted(0); }} onKeyDown={onSearchKey} />
        <div id={listId} role="listbox" aria-label={t("split.open")} style={{ maxHeight: "50vh", overflow: "auto", display: "flex", flexDirection: "column", gap: 2 }}>
          {matches.map(([id, card], index) => <button key={id} id={optionId(index)} role="option" aria-selected={index === active} tabIndex={-1} type="button" className="goat2-menu-item goat2-modal-row" onClick={() => onSelect(id)}
            style={{ flexShrink: 0, padding: "8px 10px", textAlign: "left", ...(index === active ? { backgroundColor: "var(--goat2-overlay-item-hover)" } : {}) }}>{card.title}</button>)}
        </div>
        {matches.length === 0 ? <p role="status" style={{ margin: "2px 4px 12px", fontSize: 12.5, color: "var(--fg-muted, var(--goat2-muted))" }}>{t("split.empty")}</p> : null}
      </div>
    </div>
  </div>;
}
