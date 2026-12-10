import { describe, expect, it } from "vitest";
import {
  isTerminalGestureStart,
  pressKeyBarKey,
  TERMINAL_EDGE_GUARD_PT,
  TERMINAL_KEY_BAR_EXTRA_KEYS,
  TERMINAL_KEY_BAR_FIXED_KEYS,
  terminalKeyBarHeight,
  TERMINAL_KEY_MIN_TARGET_PT,
} from "./terminalKeyBar.ts";
import { STICKY_MODIFIERS_OFF, tapStickyModifier } from "./terminalStickyModifier.ts";

describe("special key bar", () => {
  it("has 8 fixed keys in order and the scrolling extras", () => {
    expect(TERMINAL_KEY_BAR_FIXED_KEYS).toEqual(["esc", "tab", "ctrl", "up", "down", "left", "right", "ctrl-c"]);
    expect(TERMINAL_KEY_BAR_EXTRA_KEYS).toEqual(["alt", "paste", "clear", "attach-output"]);
  });

  it("is 52pt on iOS and 56dp on Android with targets of at least 44pt", () => {
    expect(terminalKeyBarHeight("ios")).toBe(52);
    expect(terminalKeyBarHeight("android")).toBe(56);
    expect(TERMINAL_KEY_MIN_TARGET_PT).toBeGreaterThanOrEqual(44);
    expect(terminalKeyBarHeight("ios")).toBeGreaterThanOrEqual(TERMINAL_KEY_MIN_TARGET_PT);
  });

  it("Esc and ^C send their bytes and reset sticky modifiers", () => {
    const locked = { ...STICKY_MODIFIERS_OFF, ctrl: "locked" as const, alt: "locked" as const };
    expect(pressKeyBarKey(locked, "esc", 0)).toEqual({ state: STICKY_MODIFIERS_OFF, effect: { kind: "write", data: "\u001b" } });
    expect(pressKeyBarKey(locked, "ctrl-c", 0)).toEqual({ state: STICKY_MODIFIERS_OFF, effect: { kind: "write", data: "\u0003" } });
  });

  it("arrows use the armed modifiers and consume one-shot", () => {
    const ctrl = tapStickyModifier(STICKY_MODIFIERS_OFF, "ctrl", 0);
    const out = pressKeyBarKey(ctrl, "right", 10);
    expect(out.effect).toEqual({ kind: "write", data: "\u001b[1;5C" });
    expect(out.state.ctrl).toBe("off");
    expect(pressKeyBarKey(STICKY_MODIFIERS_OFF, "up", 0).effect).toEqual({ kind: "write", data: "\u001b[A" });
  });

  it("Tab with Alt sends ESC Tab", () => {
    const alt = { ...STICKY_MODIFIERS_OFF, alt: "one-shot" as const };
    expect(pressKeyBarKey(alt, "tab", 0).effect).toEqual({ kind: "write", data: "\u001b\t" });
  });

  it("Ctrl and Alt keys tap the sticky state without writing", () => {
    const out = pressKeyBarKey(STICKY_MODIFIERS_OFF, "ctrl", 0);
    expect(out.effect).toEqual({ kind: "none" });
    expect(out.state.ctrl).toBe("one-shot");
    expect(pressKeyBarKey(out.state, "ctrl", 200).state.ctrl).toBe("locked");
    expect(pressKeyBarKey(STICKY_MODIFIERS_OFF, "alt", 0).state.alt).toBe("one-shot");
  });

  it("Paste and Clear consume modifiers; Attach Output leaves them", () => {
    const state = { ...STICKY_MODIFIERS_OFF, ctrl: "one-shot" as const };
    expect(pressKeyBarKey(state, "paste", 0)).toEqual({ state: STICKY_MODIFIERS_OFF, effect: { kind: "paste" } });
    expect(pressKeyBarKey(state, "clear", 0)).toEqual({ state: STICKY_MODIFIERS_OFF, effect: { kind: "clear" } });
    expect(pressKeyBarKey(state, "attach-output", 0)).toEqual({ state, effect: { kind: "attach-output" } });
  });

  it("leaves the left 24pt edge to the back swipe", () => {
    expect(TERMINAL_EDGE_GUARD_PT).toBe(24);
    expect(isTerminalGestureStart(0)).toBe(false);
    expect(isTerminalGestureStart(24)).toBe(false);
    expect(isTerminalGestureStart(24.5)).toBe(true);
  });
});
