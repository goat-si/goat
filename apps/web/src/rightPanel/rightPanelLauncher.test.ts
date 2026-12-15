// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { openThreadBoard, toggleThreadBoard, withBoardSurface } from "../board/boardPanel.ts";
import { rightPanelThreadRef } from "./rightPanelControls.ts";
import {
  OFFERED_SURFACES,
  OFFERED_SURFACES_WITH_FORGE,
  OFFERED_SURFACES_WITH_LINKED_PR,
  offeredRightPanelSurfaces,
} from "./V1ThreadRightPanel.tsx";

describe("rightPanel launcher offered surfaces", () => {
  it("offers the live device surface in every mode", () => {
    expect(OFFERED_SURFACES.has("device")).toBe(true);
    expect(OFFERED_SURFACES_WITH_FORGE.has("device")).toBe(true);
    expect(OFFERED_SURFACES_WITH_LINKED_PR.has("device")).toBe(true);

    for (const forgeEnabled of [false, true]) {
      for (const hasLinkedPr of [false, true]) {
        const offered = offeredRightPanelSurfaces({ forgeEnabled, hasLinkedPr });
        expect(offered.has("device")).toBe(true);
      }
    }
  });

  it("returns the exact live launcher surfaces for each forge / linked-PR state", () => {
    expect([...offeredRightPanelSurfaces({ forgeEnabled: false, hasLinkedPr: false })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
      "device",
    ]);
    expect([...offeredRightPanelSurfaces({ forgeEnabled: false, hasLinkedPr: true })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
      "device",
    ]);
    expect([...offeredRightPanelSurfaces({ forgeEnabled: true, hasLinkedPr: false })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
      "pullRequests",
      "device",
    ]);
    expect([...offeredRightPanelSurfaces({ forgeEnabled: true, hasLinkedPr: true })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
      "pullRequest",
      "pullRequests",
      "device",
    ]);
  });

  it("offers Board only for a thread whose board this host serves", () => {
    expect(offeredRightPanelSurfaces({ forgeEnabled: false, hasLinkedPr: false }).has("board")).toBe(false);
    expect(withBoardSurface(offeredRightPanelSurfaces({ forgeEnabled: true, hasLinkedPr: true }), false).has("board")).toBe(false);
    expect([...withBoardSurface(offeredRightPanelSurfaces({ forgeEnabled: false, hasLinkedPr: false }), true)]).toEqual([
      "browser", "terminal", "files", "diff", "device", "board",
    ]);
  });

  it("/board shows the Board tab, a second /board closes the panel, and Open board reopens it", () => {
    const threadId = "t-board-launcher";
    const state = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef(threadId));
    useRightPanelStore.getState().open(rightPanelThreadRef(threadId), "files");
    toggleThreadBoard(threadId);
    expect(state().isOpen).toBe(true); expect(state().activeSurfaceId).toBe("board");
    expect(state().surfaces.map((surface) => surface.id)).toEqual(["files", "board"]);
    toggleThreadBoard(threadId);
    expect(state().isOpen).toBe(false);
    openThreadBoard(threadId);
    expect(state().isOpen).toBe(true); expect(state().activeSurfaceId).toBe("board");
    expect(state().surfaces.filter((surface) => surface.kind === "board")).toHaveLength(1);
  });
});
