import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Rail } from "../paper/parts.tsx";
import { ACCOUNT_RAIL_DOCK, ACCOUNT_RAIL_ICON } from "../ui-state/workspaceRailOrder.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const DRAG_TYPE = "application/x-goat2-workspace-rail-icon";

export function SortableWorkspaceRail({ icons, order, topCount, bottom, onMove }: {
  icons: ReadonlyMap<string, ReactNode>;
  order: readonly string[];
  topCount: number;
  bottom: ReactNode;
  onMove: (from: string, to: string) => void;
}) {
  const docked = !order.includes(ACCOUNT_RAIL_ICON);
  const visible = order.filter((id) => icons.has(id));
  if (docked) visible.push(ACCOUNT_RAIL_ICON);
  const [dragging, setDragging] = useState<string | null>(null);
  const [over, setOver] = useState<string | null>(null);
  const navRef = useRef<HTMLDivElement>(null);
  const refocus = useRef<string | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Crossing the Paper separator remounts a button in the other section.
  useLayoutEffect(() => {
    const id = refocus.current;
    if (id === null) return;
    refocus.current = null;
    const wrappers = navRef.current?.parentElement?.querySelectorAll<HTMLElement>("[data-rail-icon]");
    const moved = Array.from(wrappers ?? []).find((el) => el.dataset.railIcon === id);
    moved?.querySelector<HTMLElement>("[data-rail-hover-target], button")?.focus();
  }, [order]);

  const finish = () => { setDragging(null); setOver(null); };
  const movingDown = dragging !== null && over !== null && visible.indexOf(dragging) < visible.indexOf(over);
  const insertAfter = movingDown && !(docked && over === ACCOUNT_RAIL_ICON);
  const items = visible.map((id, index) => (
    <div key={id} draggable data-rail-icon={id}
      data-rail-insert={over === id && dragging && dragging !== id ? (insertAfter ? "after" : "before") : undefined}
      onDragStart={(event) => {
        if (!event.currentTarget.contains(event.target as Node)) return;
        setDragging(id);
        event.dataTransfer.effectAllowed = "move";
        event.dataTransfer.setData(DRAG_TYPE, id);
      }}
      onDragOver={(event) => {
        if (!dragging || !event.currentTarget.contains(event.target as Node)) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = "move";
        setOver(id);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(null);
      }}
      onDrop={(event) => {
        const source = dragging;
        if (!source || !event.currentTarget.contains(event.target as Node) || event.dataTransfer.getData(DRAG_TYPE) !== source) return;
        event.preventDefault();
        event.stopPropagation();
        finish();
        if (source !== id && visible.includes(source)) onMove(source, id);
      }}
      onDragEnd={finish}
      onKeyDownCapture={(event) => {
        // More and the tooltips use portals: their keys must never reorder the anchor.
        if (!event.currentTarget.contains(event.target as Node) || isImeComposingEvent(event)) return;
        if (!event.altKey || !event.shiftKey || event.ctrlKey || event.metaKey) return;
        if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
        event.preventDefault();
        event.stopPropagation();
        const step = event.key === "ArrowUp" ? -1 : 1;
        const next = visible[index + step] ?? (step === 1 && id === ACCOUNT_RAIL_ICON && !docked ? ACCOUNT_RAIL_DOCK : null);
        if (!next || (docked && next === ACCOUNT_RAIL_ICON)) return;
        refocus.current = id;
        onMove(id, next);
      }}
    >{icons.get(id)}</div>
  ));
  const account = docked ? items.pop() : null;
  const dock = !docked && dragging === ACCOUNT_RAIL_ICON ? (
    <div data-rail-account-dock="" data-rail-dock-over={over === ACCOUNT_RAIL_DOCK || undefined}
      onDragOver={(event) => { event.preventDefault(); event.dataTransfer.dropEffect = "move"; setOver(ACCOUNT_RAIL_DOCK); }}
      onDragLeave={() => setOver(null)}
      onDrop={(event) => {
        if (event.dataTransfer.getData(DRAG_TYPE) !== ACCOUNT_RAIL_ICON) return;
        event.preventDefault();
        finish();
        onMove(ACCOUNT_RAIL_ICON, ACCOUNT_RAIL_DOCK);
      }}
    />
  ) : null;
  return <Rail main={items.slice(0, topCount)} extra={null} home={null} more={null}
    nav={<div ref={navRef} data-rail-nav-scroll="">{items.slice(topCount)}</div>}
    bottom={<div data-rail-footer="">{bottom}{account}{dock}</div>} />;
}
