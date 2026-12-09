import { useEffect, useRef, useState } from "react";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

export function SplitThreadDialog({ cards, currentThreadId, onClose, onSelect }: {
  cards: Readonly<Record<string, ThreadCard>>; currentThreadId: string | null;
  onClose: () => void; onSelect: (id: string) => void;
}) {
  const t = useWebT();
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
  return <div data-split-dialog-backdrop="" onClick={(e) => { if (e.target === e.currentTarget) onClose(); }} style={{ position: "fixed", inset: 0, zIndex: 100, background: "rgba(0,0,0,.3)", display: "grid", placeItems: "center" }}>
    <div ref={dialog} role="dialog" aria-modal="true" aria-labelledby="split-dialog-title" onKeyDown={(e) => {
      if (isImeComposingEvent(e)) return;
      if (e.key === "Escape") { e.stopPropagation(); onClose(); }
      if (e.key === "Tab") {
        const items = Array.from(dialog.current?.querySelectorAll<HTMLElement>("input, button") ?? []);
        const first = items[0], last = items.at(-1);
        if (first === undefined || last === undefined) return;
        if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
        else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
      }
    }} style={{ position: "relative", background: "var(--surface-popover, var(--goat2-popover))", border: "1px solid var(--goat2-border)", borderRadius: 12, color: "var(--goat2-ink)", padding: 18, width: "min(440px, calc(100vw - 32px))", boxSizing: "border-box", boxShadow: "var(--goat2-shadow-dialog)" }}>
      <h2 id="split-dialog-title" style={{ margin: "0 32px 12px 0", fontSize: 15, fontWeight: 600, color: "var(--goat2-ink)" }}>{t("split.open")}</h2>
      <input aria-label={t("split.search")} className="goat2-input-field" value={query} onChange={(e) => setQuery(e.target.value)} style={{ width: "100%" }} />
      <div style={{ maxHeight: "50vh", overflow: "auto", display: "flex", flexDirection: "column", gap: 2, marginTop: 10 }}>
        {matches.length ? matches.map(([id, card]) => <button key={id} type="button" className="goat2-menu-item" onClick={() => onSelect(id)} style={{ padding: "8px 10px" }}>{card.title}</button>) : <p style={{ margin: "12px 4px", fontSize: 12.5, color: "var(--goat2-muted)" }}>{t("split.empty")}</p>}
      </div>
      <button type="button" className="goat2-btn goat2-btn--icon" onClick={onClose} aria-label={t("split.close")} style={{ position: "absolute", top: 14, right: 14 }}>×</button>
    </div>
  </div>;
}
