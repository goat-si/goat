import { describe, expect, it } from "vitest";
import { resolveTerminalToggle, type TerminalToggleContext } from "./terminalToggle.ts";

describe("resolveTerminalToggle (Cmd+J)", () => {
  it("case 3: a single chat with terminals attaches the most recent live one, never spawning a duplicate", () => {
    const context: TerminalToggleContext = {
      view: "single", threadKey: "t1", canOpenTerminal: true,
      terminals: [
        { terminalId: "a", live: true, lastFocusedAt: 10 },
        { terminalId: "b", live: true, lastFocusedAt: 30 },
        { terminalId: "c", live: false, lastFocusedAt: 99 },
      ],
    };
    expect(resolveTerminalToggle(context)).toEqual({ case: "single_attach", threadKey: "t1", terminalId: "b" });
    expect(resolveTerminalToggle({ ...context, terminals: [{ terminalId: "c", live: false, lastFocusedAt: 1 }, { terminalId: "d", live: false, lastFocusedAt: 5 }] }))
      .toEqual({ case: "single_attach", threadKey: "t1", terminalId: "d" });
  });

  it("case 5: in a Space a focused terminal hands focus back to a chat without closing the PTY", () => {
    const context: TerminalToggleContext = {
      view: "space", canOpenTerminal: false, zoomed: true,
      focused: { paneId: "p3", kind: "terminal", threadKey: "t1" },
      panes: [
        { paneId: "p1", kind: "chat", threadKey: "t2", lastFocusedAt: 50 },
        { paneId: "p2", kind: "chat", threadKey: "t1", lastFocusedAt: 20 },
        { paneId: "p3", kind: "terminal", threadKey: "t1", lastFocusedAt: 60 },
      ],
    };
    expect(resolveTerminalToggle(context)).toEqual({ case: "space_focus_chat", paneId: "p2", unzoom: true });
  });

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

  it("a terminal-only Space has no chat to return to: nothing happens", () => {
    expect(resolveTerminalToggle({
      view: "space", canOpenTerminal: true, zoomed: false,
      focused: { paneId: "p1", kind: "terminal", threadKey: "t1" },
      panes: [{ paneId: "p1", kind: "terminal", threadKey: "t1", lastFocusedAt: 1 }, { paneId: "p2", kind: "terminal", threadKey: "t1", lastFocusedAt: 2 }],
    })).toEqual({ case: "none" });
  });
});
