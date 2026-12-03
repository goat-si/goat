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
        if (!items.length) return;
        const first = items[0]!, last = items[items.length - 1]!;
        if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
        else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
      }
    }} style={{ background: "var(--goat2-canvas, white)", borderRadius: 12, padding: 20, width: "min(440px, calc(100vw - 32px))", boxSizing: "border-box", boxShadow: "var(--goat2-shadow-dialog)" }}>
      <h2 id="split-dialog-title">{t("split.open")}</h2>
      <input aria-label={t("split.search")} value={query} onChange={(e) => setQuery(e.target.value)} style={{ boxSizing: "border-box", width: "100%", padding: 8 }} />
      <div style={{ maxHeight: "50vh", overflow: "auto", display: "flex", flexDirection: "column", marginTop: 8 }}>
        {matches.length ? matches.map(([id, card]) => <button key={id} type="button" onClick={() => onSelect(id)} style={{ textAlign: "left", padding: 10 }}>{card.title}</button>) : <p>{t("split.empty")}</p>}
      </div>
      <button type="button" onClick={onClose} aria-label={t("split.close")}>×</button>
    </div>
  </div>;
}
