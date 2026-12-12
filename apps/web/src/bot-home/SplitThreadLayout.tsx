import { useEffect, useRef, useState, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { observeResize } from "../uiHelpersEntry.ts";

const STORAGE_KEY = "goat2.botHome.splitThreadPane.width";
const MIN = 400;
const DEFAULT = 560;
const MAX = 960;
const clamp = (width: number, max: number) => Math.min(Math.max(MIN, width), Math.max(MIN, max));

function initialWidth() {
  try {
    const stored = Number(localStorage.getItem(STORAGE_KEY));
    return Number.isFinite(stored) && stored >= MIN ? clamp(stored, MAX) : DEFAULT;
  } catch { return DEFAULT; }
}

/** Keeps the chat mounted while the split pane occupies the main area. rowRef: the row the chat and the panel share
 * (a stable callback, read once), which caps the width of a panel that resizes itself. */
export function SplitThreadLayout({ chat, panel, split, onClose, rowRef }: {
  chat: ReactNode; panel: ReactNode; split: boolean; onClose: () => void; rowRef?: (row: HTMLDivElement | null) => void;
}) {
  const t = useWebT();
  const container = useRef<HTMLDivElement>(null);
  const [attachRow] = useState(() => (row: HTMLDivElement | null) => {
    container.current = row;
    rowRef?.(row);
  });
  const menuButton = useRef<HTMLButtonElement>(null);
  const drag = useRef<{ x: number; width: number; current: number; pointer: number } | null>(null);
  const [containerWidth, setContainerWidth] = useState<number | null>(null);
  const [preferredWidth, setPreferredWidth] = useState(initialWidth);
  const [dragging, setDragging] = useState(false);
  const [menu, setMenu] = useState(false);
  // ratchet-allow react-effect-hooks -- synchronizes layout with the actual available container size.
  useEffect(() => {
    const node = container.current;
    if (!node) return;
    const update = () => setContainerWidth(node.getBoundingClientRect().width);
    update();
    return observeResize(node, update);
  }, []);
  const narrow = split && containerWidth !== null && containerWidth < 880;
  const max = Math.max(MIN, Math.min(MAX, (containerWidth ?? MAX + 480) - 480));
  const width = clamp(preferredWidth, max);
  const commit = (next: number) => {
    const value = Math.round(clamp(next, max));
    setPreferredWidth(value);
    try { localStorage.setItem(STORAGE_KEY, String(value)); } catch { /* storage can be unavailable */ }
  };
  return <div ref={attachRow} data-split-layout="" style={{ display: "flex", flex: 1, minWidth: 0, minHeight: 0, position: "relative" }}>
    <div data-split-main="" inert={narrow || undefined} aria-hidden={narrow || undefined} style={{ display: "flex", flex: 1, minWidth: 0, minHeight: 0, visibility: narrow ? "hidden" : undefined }}>{chat}</div>
    {split ? <div data-split-panel="" style={{ display: "flex", flexDirection: "column", flex: "none", minHeight: 0, width: narrow ? "100%" : width, position: narrow ? "absolute" : "relative", inset: narrow ? 0 : undefined, background: "var(--goat2-canvas)" }} onKeyDown={(event) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
      if (drag.current) { const start = drag.current.width; drag.current = null; setDragging(false); setPreferredWidth(start); event.preventDefault(); event.stopPropagation(); return; }
      if (menu) { setMenu(false); menuButton.current?.focus(); event.preventDefault(); event.stopPropagation(); return; }
      if ((event.target as Element).closest('[role="dialog"], [role="menu"], [data-slot="popover-popup"], [data-slot="select-popup"]')) return;
      event.preventDefault(); event.stopPropagation(); onClose();
    }}>
      {!narrow && <div role="separator" aria-label={t("split.resize")} aria-controls="bot-home-split-thread-pane" aria-orientation="vertical" aria-valuemin={MIN} aria-valuemax={max} aria-valuenow={width} tabIndex={0} data-split-resize="" data-resize-handle="vertical" data-dragging={dragging ? "true" : undefined} onKeyDown={(event) => {
        if (isImeComposingEvent(event)) return;
        const step = event.shiftKey ? 64 : 16;
        const next = event.key === "ArrowLeft" ? width + step : event.key === "ArrowRight" ? width - step : event.key === "Home" ? MIN : event.key === "End" ? max : event.key === "Enter" ? DEFAULT : null;
        if (next !== null) { event.preventDefault(); event.stopPropagation(); commit(next); }
      }} onPointerDown={(event) => { if (event.button !== 0) return; event.currentTarget.focus(); drag.current = { x: event.clientX, width, current: width, pointer: event.pointerId }; setDragging(true); event.currentTarget.setPointerCapture(event.pointerId); }} onPointerMove={(event) => { if (drag.current?.pointer === event.pointerId) { drag.current.current = clamp(drag.current.width + drag.current.x - event.clientX, max); setPreferredWidth(drag.current.current); } }} onPointerUp={(event) => { if (drag.current?.pointer === event.pointerId) { const value = drag.current.current; drag.current = null; setDragging(false); commit(value); } }} onPointerCancel={() => { if (drag.current) setPreferredWidth(drag.current.width); drag.current = null; setDragging(false); }} onDoubleClick={() => commit(DEFAULT)} style={{ position: "absolute", left: -5, top: 0, bottom: 0, width: 10, cursor: "col-resize", touchAction: "none", zIndex: 2, outline: "none" }}><span aria-hidden="true" style={{ position: "absolute", left: 4.5, top: 0, bottom: 0, width: 1, background: "var(--goat2-border)", pointerEvents: "none" }} /><span aria-hidden="true" data-resize-rail="" style={{ position: "absolute", left: 4.25, top: 0, bottom: 0, width: 1.5, pointerEvents: "none" }} /></div>}
      <div style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 6, padding: "6px 10px 0" }}>
        {narrow && <button autoFocus type="button" className="goat2-btn goat2-btn--ghost goat2-btn--sm" onClick={onClose}>{t("split.back")}</button>}
        {!narrow && <div style={{ position: "relative" }}><button ref={menuButton} type="button" className="goat2-btn goat2-btn--ghost goat2-btn--sm" aria-haspopup="menu" aria-expanded={menu} onClick={() => setMenu(!menu)}>{t("split.paneWidth")}</button>{menu && <div role="menu" aria-label={t("split.paneWidth")} className="goat2-menu" onKeyDown={(event) => {
          const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
          const index = items.indexOf(document.activeElement as HTMLButtonElement);
          const next = event.key === "ArrowDown" ? (index + 1) % items.length : event.key === "ArrowUp" ? (index + items.length - 1) % items.length : event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : -1;
          if (next >= 0) { event.preventDefault(); event.stopPropagation(); items[next]?.focus(); }
        }} style={{ position: "absolute", right: 0, top: "calc(100% + 4px)", zIndex: 3 }}>{([["split.narrow", MIN], ["split.default", DEFAULT], ["split.wide", 720]] as const).map(([label, value], index) => <button key={label} autoFocus={index === 0} role="menuitem" type="button" className="goat2-menu-item" onClick={() => { commit(value); setMenu(false); menuButton.current?.focus(); }}>{t(label)}</button>)}</div>}</div>}
      </div>
      {panel}
    </div> : panel}
  </div>;
}
