import { describe, expect, it } from "vitest";
import {
  MOBILE_LENS_MAX_PT,
  lensPicker,
  nextMountedTerminals,
  reconcileLens,
  resolveLensToggle,
  usesMobileLens,
  type LensTerminal,
} from "./mobileTerminalLens.ts";

const running = (terminalId: string, lastActiveAt = 0): LensTerminal => ({ terminalId, status: "running", lastActiveAt });

describe("mobile lens toggle", () => {
  it("applies at 768pt and below", () => {
    expect(MOBILE_LENS_MAX_PT).toBe(768);
    expect(usesMobileLens(768)).toBe(true);
    expect(usesMobileLens(769)).toBe(false);
  });

  it("0 terminals: spawns one with no dialog when the person may operate", () => {
    expect(resolveLensToggle("chat", { terminals: [], lastActiveTerminalId: null, canOperate: true })).toEqual({ kind: "spawn" });
  });

  it("0 terminals without operate scope: a read-only notice, never a spawn", () => {
    expect(resolveLensToggle("chat", { terminals: [], lastActiveTerminalId: null, canOperate: false })).toEqual({ kind: "read-only-notice" });
  });

  it("1 terminal: switches to it, no picker", () => {
    expect(resolveLensToggle("chat", { terminals: [running("a")], lastActiveTerminalId: null, canOperate: true }))
      .toEqual({ kind: "show", terminalId: "a", restart: false, picker: false, count: 1 });
  });

  it("1 exited terminal: shows it with output kept and a Restart offer", () => {
    const exited: LensTerminal = { terminalId: "a", status: "exited", lastActiveAt: 1 };
    expect(resolveLensToggle("chat", { terminals: [exited], lastActiveTerminalId: "a", canOperate: true }))
      .toEqual({ kind: "show", terminalId: "a", restart: true, picker: false, count: 1 });
    expect(resolveLensToggle("chat", { terminals: [exited], lastActiveTerminalId: "a", canOperate: false }))
      .toEqual({ kind: "show", terminalId: "a", restart: false, picker: false, count: 1 });
  });

  it("2+ terminals: the last active one, with the picker and a count", () => {
    const ctx = { terminals: [running("a", 5), running("b", 9), running("c", 1)], lastActiveTerminalId: "c", canOperate: true };
    expect(resolveLensToggle("chat", ctx)).toEqual({ kind: "show", terminalId: "c", restart: false, picker: true, count: 3 });
    expect(resolveLensToggle("chat", { ...ctx, lastActiveTerminalId: "gone" })).toMatchObject({ terminalId: "b" });
  });

  it("terminal -> chat only shows chat; it never asks for a close", () => {
    const action = resolveLensToggle("terminal", { terminals: [running("a")], lastActiveTerminalId: "a", canOperate: true });
    expect(action).toEqual({ kind: "show-chat" });
  });
});

describe("lens picker and mounting", () => {
  it("shows the picker pill from two terminals on", () => {
    expect(lensPicker([running("a")], "a")).toEqual({ visible: false, count: 1, activeIndex: 0 });
    expect(lensPicker([running("a"), running("b")], "b")).toEqual({ visible: true, count: 2, activeIndex: 1 });
  });

  it("keeps visited terminals mounted, the active one always, up to the cap", () => {
    expect(nextMountedTerminals([], "a", ["a"])).toEqual(["a"]);
    expect(nextMountedTerminals(["a"], "b", ["a", "b"])).toEqual(["a", "b"]);
    expect(nextMountedTerminals(["a", "b", "c"], "d", ["a", "b", "c", "d"], 3)).toEqual(["b", "c", "d"]);
    // A terminal the host no longer lists is unmounted; the active one stays even before the list catches up.
    expect(nextMountedTerminals(["a", "b"], "c", ["b"])).toEqual(["b", "c"]);
  });

  it("reconcile: a closed active terminal moves to the most recent other one, or back to chat", () => {
    expect(reconcileLens({ lens: "terminal", activeTerminalId: "a" }, [running("b", 3), running("c", 7)]))
      .toEqual({ lens: "terminal", activeTerminalId: "c" });
    expect(reconcileLens({ lens: "terminal", activeTerminalId: "a" }, [])).toEqual({ lens: "chat", activeTerminalId: null });
    const same = { lens: "terminal" as const, activeTerminalId: "b" };
    expect(reconcileLens(same, [running("b")])).toBe(same);
  });
});
