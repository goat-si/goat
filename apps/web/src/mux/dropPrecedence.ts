// Composer-First Drop Precedence (Part 7 P1-26, MUX-2, owner rule; Antigravity's uUd() ?? xUd()): while anything is
// dragged over the stage, a visible chat composer under the pointer wins before any split zone is computed. Entering a
// composer clears the split preview in the same step, so the two overlays are never shown together, and a composer drop
// only inserts into that composer (mention or attachment): it never changes a Space or its splits.
import type { MuxDropZone } from "@goat2/client";

export interface ComposerDropTarget {
  readonly kind: "composer";
  readonly paneId: string;
}

export interface SplitDropTarget {
  readonly kind: "split";
  readonly paneId: string;
  readonly zone: MuxDropZone;
  /** False when the split would leave a pane under its minimum size or pass the pane cap: shown as refused. */
  readonly allowed: boolean;
}

export type MuxDropTarget = ComposerDropTarget | SplitDropTarget;

export interface MuxDropResolvers {
  readonly resolveComposerDropTarget: (x: number, y: number) => ComposerDropTarget | null;
  readonly resolveSplitPaneDropTarget: (x: number, y: number) => SplitDropTarget | null;
}

/** Composer first: the split resolver is not even asked while a composer is under the point. */
export function resolveMuxDropTarget(x: number, y: number, resolvers: MuxDropResolvers): MuxDropTarget | null {
  return resolvers.resolveComposerDropTarget(x, y) ?? resolvers.resolveSplitPaneDropTarget(x, y);
}

export interface MuxDragOverlay {
  readonly dragOverComposerPaneId: string | null;
  readonly pendingSplitDrop: SplitDropTarget | null;
}

export const NO_DRAG_OVERLAY: MuxDragOverlay = { dragOverComposerPaneId: null, pendingSplitDrop: null };

/** The overlay for a target: at most one of the two fields is set. Returns previous when nothing changed (no render). */
export function nextDragOverlay(previous: MuxDragOverlay, target: MuxDropTarget | null): MuxDragOverlay {
  const next: MuxDragOverlay = target === null
    ? NO_DRAG_OVERLAY
    : target.kind === "composer"
      ? { dragOverComposerPaneId: target.paneId, pendingSplitDrop: null }
      : { dragOverComposerPaneId: null, pendingSplitDrop: target };
  const a = previous.pendingSplitDrop;
  const b = next.pendingSplitDrop;
  const sameSplit = a === b || (a !== null && b !== null && a.paneId === b.paneId && a.zone === b.zone && a.allowed === b.allowed);
  return previous.dragOverComposerPaneId === next.dragOverComposerPaneId && sameSplit ? previous : next;
}

/** What a drop does: insert into a composer, change the layout, or nothing (outside the stage or a refused split). */
export type MuxDropAction =
  | { readonly kind: "insert"; readonly paneId: string }
  | { readonly kind: "layout"; readonly paneId: string; readonly zone: MuxDropZone }
  | { readonly kind: "none" };

export function dropActionFor(target: MuxDropTarget | null): MuxDropAction {
  if (target === null) return { kind: "none" };
  if (target.kind === "composer") return { kind: "insert", paneId: target.paneId };
  return target.allowed ? { kind: "layout", paneId: target.paneId, zone: target.zone } : { kind: "none" };
}

