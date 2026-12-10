import { describe, expect, it, vi } from "vitest";
import { dropActionFor, nextDragOverlay, NO_DRAG_OVERLAY, resolveMuxDropTarget, type MuxDragOverlay, type SplitDropTarget } from "./dropPrecedence.ts";

const split = (paneId: string, zone: SplitDropTarget["zone"] = "right", allowed = true): SplitDropTarget => ({ kind: "split", paneId, zone, allowed });

describe("Composer-First Drop Precedence", () => {
  it("asks the composer first and never computes a split while a composer is under the pointer", () => {
    const resolveSplitPaneDropTarget = vi.fn(() => split("p1"));
    const target = resolveMuxDropTarget(10, 10, {
      resolveComposerDropTarget: () => ({ kind: "composer", paneId: "p2" }),
      resolveSplitPaneDropTarget,
    });
    expect(target).toEqual({ kind: "composer", paneId: "p2" });
    expect(resolveSplitPaneDropTarget).not.toHaveBeenCalled();
  });

  it("falls back to the split zones outside every composer", () => {
    const target = resolveMuxDropTarget(10, 10, { resolveComposerDropTarget: () => null, resolveSplitPaneDropTarget: () => split("p1", "left") });
    expect(target).toEqual(split("p1", "left"));
  });

  it("keeps dragOverComposerPaneId and pendingSplitDrop mutually exclusive across a drag", () => {
    const path = [split("p1"), { kind: "composer" as const, paneId: "p1" }, split("p1", "bottom"), { kind: "composer" as const, paneId: "p2" }, null];
    let overlay: MuxDragOverlay = NO_DRAG_OVERLAY;
    const seen: MuxDragOverlay[] = [];
    for (const target of path) {
      overlay = nextDragOverlay(overlay, target);
      seen.push(overlay);
      expect(overlay.dragOverComposerPaneId === null || overlay.pendingSplitDrop === null).toBe(true);
    }
    expect(seen[1]).toEqual({ dragOverComposerPaneId: "p1", pendingSplitDrop: null });
    expect(seen[2]).toEqual({ dragOverComposerPaneId: null, pendingSplitDrop: split("p1", "bottom") });
    expect(seen[4]).toBe(NO_DRAG_OVERLAY);
  });

  it("returns the same overlay object when the target did not change (no re-render)", () => {
    const first = nextDragOverlay(NO_DRAG_OVERLAY, split("p1"));
    expect(nextDragOverlay(first, split("p1"))).toBe(first);
    expect(nextDragOverlay(first, split("p1", "left"))).not.toBe(first);
  });

  it("a composer drop inserts and never changes the layout; a refused split does nothing", () => {
    expect(dropActionFor({ kind: "composer", paneId: "p1" })).toEqual({ kind: "insert", paneId: "p1" });
    expect(dropActionFor(split("p1", "top"))).toEqual({ kind: "layout", paneId: "p1", zone: "top" });
    expect(dropActionFor(split("p1", "top", false))).toEqual({ kind: "none" });
    expect(dropActionFor(null)).toEqual({ kind: "none" });
  });
});

