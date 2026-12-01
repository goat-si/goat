import { EnvironmentId, ThreadId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";

import { selectActiveRightPanelSurface, useRightPanelStore } from "./rightPanelStore";

describe("rightPanelStore split pane neighbour activation", () => {
  it("closing the active split pane activates its neighbouring pane, as the drawer does", () => {
    const refA = { environmentId: EnvironmentId.make("env-1"), threadId: ThreadId.make("t-1") };
    const store = useRightPanelStore.getState();
    store.openTerminal(refA, "term-1");
    store.splitTerminal(refA, "terminal:term-1", "term-2");
    store.splitTerminal(refA, "terminal:term-1", "term-3");
    store.activateTerminal(refA, "terminal:term-1", "term-1");

    store.closeTerminal(refA, "terminal:term-1", "term-1");

    const surface = selectActiveRightPanelSurface(useRightPanelStore.getState().byThreadKey, refA);
    expect(surface?.kind === "terminal" ? surface.activeTerminalId : null).toBe("term-2");
  });
});
