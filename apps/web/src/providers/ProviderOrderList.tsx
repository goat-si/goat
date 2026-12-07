// Portions of this file are derived from Orca (github.com/stablyai/orca, MIT, Copyright (c) 2026 Lovecast Inc.):
// src/renderer/src/components/native-chat/NativeChatQueuedMessageRows.tsx @ 1c4d4a03bc812e63a23fd1e6adb8a349029546ec
// (PR #34026: a sortable row with a reorder grip that also moves it with the Up and Down arrow keys), on GOAT v1's
// dnd-kit list setup (apps/web/src/components/RightPanelTab.tsx:309-328, LegacySidebar.tsx:3139-3140 @916b5ccc1b2).
// See docs/PROVENANCE.md and LICENSES/Orca-MIT.txt.
//
// Settings > Providers reorder (goat-si/goat#4257): each provider row gets a grip; drag it, or focus it and press Up or
// Down, to move the provider. The list says where it went in a polite live region.
import { Fragment, useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { closestCenter, DndContext, PointerSensor, useSensor, useSensors, type Announcements, type DragEndEvent } from "@dnd-kit/core";
import { restrictToFirstScrollableAncestor, restrictToVerticalAxis } from "@dnd-kit/modifiers";
import { SortableContext, useSortable, verticalListSortingStrategy } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { useWebT } from "../i18n/index.ts";
import { FAINT } from "./ui.tsx";

// v1 RightPanelTab.tsx:309 / LegacySidebar.tsx:3139: a press becomes a drag after 6px, so a click still selects the row.
const POINTER_OPTIONS = { activationConstraint: { distance: 6 } };
const MODIFIERS = [restrictToVerticalAxis, restrictToFirstScrollableAncestor];
// The list announces moves itself (keyboard and pointer alike), in the person's language.
const SILENT: Announcements = { onDragStart: () => undefined, onDragOver: () => undefined, onDragEnd: () => undefined, onDragCancel: () => undefined };
const HIDDEN = { border: 0, clipPath: "inset(50%)", height: 1, margin: -1, overflow: "hidden", padding: 0, position: "absolute", whiteSpace: "nowrap", width: 1 } as const;

export interface ProviderOrderRow {
  readonly id: string;
  readonly name: string;
  readonly row: ReactNode;
}

/** The provider rows, reorderable when `onMove` is given (null while searching or before the host's order is known). */
export function ProviderOrderList({ rows, onMove, status }: {
  rows: ReadonlyArray<ProviderOrderRow>;
  onMove: ((id: string, toIndex: number) => void) | null;
  /** The last move, read out by the live region. */
  status: string;
}) {
  const tr = useWebT();
  const hintId = useId();
  const sensors = useSensors(useSensor(PointerSensor, POINTER_OPTIONS));
  const ids = rows.map((r) => r.id);
  // A keyboard move re-renders the list in its new order; the grip that moved keeps the focus.
  const refocus = useRef<string | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- keeps keyboard focus on the moved row's grip after it moves
  useLayoutEffect(() => {
    const id = refocus.current;
    if (id === null) return;
    refocus.current = null;
    const grip = [...(listRef.current?.querySelectorAll<HTMLElement>("[data-provider-grip]") ?? [])].find((el) => el.dataset.providerGrip === id);
    if (grip && document.activeElement !== grip) grip.focus();
  });
  const live = <div role="status" aria-live="polite" data-providers-order-status="" style={HIDDEN}>{status}</div>;
  if (onMove === null || rows.length < 2) {
    return <>{rows.map((r) => <Fragment key={r.id}>{r.row}</Fragment>)}</>;
  }
  const onDragEnd = ({ active, over }: DragEndEvent) => {
    if (!over || active.id === over.id) return;
    const to = ids.indexOf(String(over.id));
    if (to >= 0) onMove(String(active.id), to);
  };
  const moveByKey = (id: string, step: -1 | 1) => {
    const to = ids.indexOf(id) + step;
    if (to < 0 || to >= ids.length) return;
    refocus.current = id;
    onMove(id, to);
  };
  return (
    <div ref={listRef} style={{ display: "contents" }}>
      <span id={hintId} style={HIDDEN}>{tr("providers.order.hint")}</span>
      <DndContext sensors={sensors} collisionDetection={closestCenter} modifiers={MODIFIERS} onDragEnd={onDragEnd} accessibility={{ announcements: SILENT }}>
        <SortableContext items={ids} strategy={verticalListSortingStrategy}>
          {rows.map((r) => <SortableProviderRow key={r.id} row={r} hintId={hintId} onKey={moveByKey} />)}
        </SortableContext>
      </DndContext>
      {live}
    </div>
  );
}

function SortableProviderRow({ row, hintId, onKey }: { row: ProviderOrderRow; hintId: string; onKey: (id: string, step: -1 | 1) => void }) {
  const tr = useWebT();
  const sortable = useSortable({ id: row.id });
  return (
    <div ref={sortable.setNodeRef} data-provider-row-wrap="" data-dragging={sortable.isDragging ? "" : undefined}
      style={{ flexShrink: 0, position: "relative", transform: CSS.Transform.toString(sortable.transform), transition: sortable.transition, zIndex: sortable.isDragging ? 1 : undefined }}>
      {row.row}
      <button type="button" ref={sortable.setActivatorNodeRef} {...sortable.listeners} data-provider-grip={row.id}
        aria-label={tr("providers.order.reorder", { name: row.name })} aria-describedby={hintId} aria-keyshortcuts="ArrowUp ArrowDown" title={tr("providers.order.hint")}
        onKeyDown={(event) => {
          if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
          if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
          event.preventDefault();
          onKey(row.id, event.key === "ArrowUp" ? -1 : 1);
        }}
        style={{ all: "unset", alignItems: "center", borderRadius: 6, cursor: sortable.isDragging ? "grabbing" : "grab", display: "flex", height: 28, justifyContent: "center", position: "absolute", right: 4, top: "50%", touchAction: "none", transform: "translateY(-50%)", width: 20 }}>
        <svg width="10" height="14" viewBox="0 0 10 14" aria-hidden="true" fill={FAINT}>
          <circle cx="3" cy="3" r="1.25" /><circle cx="7" cy="3" r="1.25" /><circle cx="3" cy="7" r="1.25" /><circle cx="7" cy="7" r="1.25" /><circle cx="3" cy="11" r="1.25" /><circle cx="7" cy="11" r="1.25" />
        </svg>
      </button>
    </div>
  );
}
