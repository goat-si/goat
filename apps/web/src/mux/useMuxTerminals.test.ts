import { describe, expect, it, vi } from "vitest";

vi.mock("../surfaces.ts", () => ({}));
vi.mock("../threads/mainComposer.ts", () => ({ getMainComposer: () => null }));

import { createMuxLayout, splitPane } from "@goat2/client";
import { contentOf, type MuxEntity, type MuxSpace } from "./spaces.ts";
import { adjacentTerminalPane, chatTargetFor, paneStillHolds } from "./useMuxTerminals.tsx";

const term = (threadKey: string, terminalId: string): Extract<MuxEntity, { kind: "terminal" }> => ({ kind: "terminal", threadKey, terminalId, machineId: "local", cwd: "/" });

function spaceOf(entities: MuxEntity[]): MuxSpace {
  const [first, ...rest] = entities;
  let layoutTree = createMuxLayout(contentOf(first as MuxEntity));
  for (const entity of rest) layoutTree = splitPane(layoutTree, layoutTree.focusedPaneId, "right", contentOf(entity), { maxPanes: 8 }).state;
  return { id: "s1", name: "S", isCustomName: false, layoutTree, activePaneId: layoutTree.focusedPaneId, lastFocusedAt: 0 };
}

describe("terminal targets in a Space", () => {
  it("lets an async close or restart touch a pane only while it still shows the same terminal in the same Space", () => {
    const space = spaceOf([{ kind: "chat", threadKey: "t1" }, term("t1", "a")]);
    const paneId = space.layoutTree.focusedPaneId;
    const spaces = { spaces: [space], activeSpaceId: "s1", nextSpaceNumber: 2 } as never;
    expect(paneStillHolds(spaces, "s1", paneId, term("t1", "a"))).toBe(true);
    expect(paneStillHolds(spaces, "s1", paneId, term("t1", "b"))).toBe(false);
    expect(paneStillHolds(spaces, "s2", paneId, term("t1", "a"))).toBe(false);
    expect(paneStillHolds(spaces, "s1", "gone", term("t1", "a"))).toBe(false);
  });

  it("pastes into the chat's own thread terminal (focused last), else any terminal", () => {
    const space = spaceOf([{ kind: "chat", threadKey: "t1" }, term("t2", "x"), term("t1", "a"), term("t1", "b")]);
    const focusedAt: Record<string, number> = { a: 5, b: 9, x: 99 };
    expect(adjacentTerminalPane(space, "t1", (e) => focusedAt[e.terminalId] ?? 0)?.terminalId).toBe("b");
    expect(adjacentTerminalPane(space, "t9", (e) => focusedAt[e.terminalId] ?? 0)?.terminalId).toBe("x");
    expect(adjacentTerminalPane(spaceOf([{ kind: "chat", threadKey: "t1" }, { kind: "chat", threadKey: "t2" }]), "t1", () => 0)).toBeNull();
  });

  it("sends terminal text to the same thread's chat pane, else the first chat, else the open thread", () => {
    expect(chatTargetFor(spaceOf([{ kind: "chat", threadKey: "t2" }, { kind: "chat", threadKey: "t1" }, term("t1", "a")]), "t1", "t9")).toBe("t1");
    expect(chatTargetFor(spaceOf([{ kind: "chat", threadKey: "t2" }, term("t1", "a")]), "t1", "t9")).toBe("t2");
    expect(chatTargetFor(spaceOf([term("t1", "a"), term("t1", "b")]), "t1", "t9")).toBe("t9");
    expect(chatTargetFor(null, "t1", null)).toBeNull();
  });
});
