import { useEffect, useId, useRef, useState } from "react";
import { XIcon } from "../components/solar/index.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

export function SplitThreadDialog({ cards, currentThreadId, onClose, onSelect }: {
  cards: Readonly<Record<string, ThreadCard>>; currentThreadId: string | null;
  onClose: () => void; onSelect: (id: string) => void;
}) {
  const t = useWebT();
  const titleId = useId();
  const [query, setQuery] = useState("");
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
  return <div data-split-dialog-backdrop="" className="goat2-modal-backdrop" onClick={(e) => { if (e.target === e.currentTarget) onClose(); }} style={{ zIndex: 100 }}>
    <div ref={dialog} role="dialog" aria-modal="true" aria-labelledby={titleId} className="goat2-modal-dialog" onKeyDown={(e) => {
      if (isImeComposingEvent(e)) return;
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); }
      if (e.key === "Tab") {
        const items = Array.from(dialog.current?.querySelectorAll<HTMLElement>("input, button") ?? []);
        const first = items[0], last = items.at(-1);
        if (first === undefined || last === undefined) return;
        if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
        else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
      }
    }} style={{ maxWidth: 440 }}>
      <div className="goat2-modal-header">
        <h2 id={titleId} className="goat2-modal-title">{t("split.open")}</h2>
        <button type="button" className="goat2-modal-close" onClick={onClose} aria-label={t("split.close")}>
          <XIcon aria-hidden="true" style={{ width: 16, height: 16 }} />
        </button>
      </div>
      <div className="goat2-modal-body" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <input aria-label={t("split.search")} className="goat2-modal-input" value={query} onChange={(e) => setQuery(e.target.value)} />
        <div style={{ maxHeight: "50vh", overflow: "auto", display: "flex", flexDirection: "column", gap: 2 }}>
          {matches.length ? matches.map(([id, card]) => <button key={id} type="button" className="goat2-menu-item goat2-modal-row" onClick={() => onSelect(id)} style={{ padding: "8px 10px", textAlign: "left" }}>{card.title}</button>) : <p style={{ margin: "12px 4px", fontSize: 12.5, color: "var(--fg-muted, var(--goat2-muted))" }}>{t("split.empty")}</p>}
        </div>
      </div>
    </div>
  </div>;
}
