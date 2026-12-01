// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import {
  OFFERED_SURFACES,
  OFFERED_SURFACES_WITH_FORGE,
  OFFERED_SURFACES_WITH_LINKED_PR,
  offeredRightPanelSurfaces,
} from "./V1ThreadRightPanel.tsx";

describe("rightPanel launcher offered surfaces", () => {
  it("never offers the unimplemented device stub in any mode", () => {
    expect(OFFERED_SURFACES.has("device")).toBe(false);
    expect(OFFERED_SURFACES_WITH_FORGE.has("device")).toBe(false);
    expect(OFFERED_SURFACES_WITH_LINKED_PR.has("device")).toBe(false);

    for (const forgeEnabled of [false, true]) {
      for (const hasLinkedPr of [false, true]) {
        const offered = offeredRightPanelSurfaces({ forgeEnabled, hasLinkedPr });
        expect(offered.has("device")).toBe(false);
      }
    }
  });

  it("returns the exact live launcher surfaces for each forge / linked-PR state", () => {
    expect([...offeredRightPanelSurfaces({ forgeEnabled: false, hasLinkedPr: false })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
    ]);
    expect([...offeredRightPanelSurfaces({ forgeEnabled: false, hasLinkedPr: true })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
    ]);
    expect([...offeredRightPanelSurfaces({ forgeEnabled: true, hasLinkedPr: false })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
      "pullRequests",
    ]);
    expect([...offeredRightPanelSurfaces({ forgeEnabled: true, hasLinkedPr: true })]).toEqual([
      "browser",
      "terminal",
      "files",
      "diff",
      "pullRequest",
      "pullRequests",
    ]);
  });
});
