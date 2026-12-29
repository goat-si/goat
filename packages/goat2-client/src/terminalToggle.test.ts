import { describe, expect, it } from "vitest";
import { resolveTerminalToggle } from "./terminalToggle.ts";

describe("resolveTerminalToggle (Cmd+J)", () => {
  it("case 7: without permission any spawn or attach becomes a non-blocking refusal", () => {
    expect(resolveTerminalToggle({ view: "new_chat", canOpenTerminal: false })).toEqual({ case: "denied" });
    expect(resolveTerminalToggle({ view: "single", threadKey: "t1", canOpenTerminal: false, terminals: [] })).toEqual({ case: "denied" });
    expect(resolveTerminalToggle({ view: "single", threadKey: "t1", canOpenTerminal: false, terminals: [{ terminalId: "a", live: true, lastFocusedAt: 1 }] })).toEqual({ case: "denied" });
    expect(resolveTerminalToggle({
      view: "space", canOpenTerminal: false, zoomed: false,
      focused: { paneId: "p1", kind: "chat", threadKey: "t1" },
      panes: [{ paneId: "p1", kind: "chat", threadKey: "t1", lastFocusedAt: 1 }],
    })).toEqual({ case: "denied" });
  });
});
