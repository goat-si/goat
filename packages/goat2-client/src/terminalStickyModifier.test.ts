import { describe, expect, it } from "vitest";
import {
  consumeStickyModifiers,
  csiModifierParam,
  encodeStickyInput,
  resetStickyModifiers,
  STICKY_DOUBLE_TAP_MS,
  STICKY_MODIFIERS_OFF,
  tapStickyModifier,
} from "./terminalStickyModifier.ts";

describe("sticky Ctrl / Alt (3 states)", () => {
  it("a single tap arms one-shot, a second tap after the window turns it off", () => {
    const armed = tapStickyModifier(STICKY_MODIFIERS_OFF, "ctrl", 1_000);
    expect(armed.ctrl).toBe("one-shot");
    expect(tapStickyModifier(armed, "ctrl", 1_000 + STICKY_DOUBLE_TAP_MS + 1).ctrl).toBe("off");
  });

  it("a double tap within 300ms locks, and a tap on a locked key releases it", () => {
    const locked = tapStickyModifier(tapStickyModifier(STICKY_MODIFIERS_OFF, "alt", 0), "alt", STICKY_DOUBLE_TAP_MS);
    expect(locked.alt).toBe("locked");
    expect(tapStickyModifier(locked, "alt", 5_000).alt).toBe("off");
  });

  it("a tap on the other key does not count as the second tap of a double tap", () => {
    const ctrl = tapStickyModifier(STICKY_MODIFIERS_OFF, "ctrl", 0);
    const both = tapStickyModifier(ctrl, "alt", 50);
    expect(tapStickyModifier(both, "ctrl", 100).ctrl).toBe("off");
  });

  it("a key consumes one-shot modifiers and keeps locked ones", () => {
    const state = { ...STICKY_MODIFIERS_OFF, ctrl: "one-shot" as const, alt: "locked" as const };
    const next = consumeStickyModifiers(state);
    expect(next.ctrl).toBe("off");
    expect(next.alt).toBe("locked");
    expect(next.lastTap).toBeNull();
  });

  it("reset turns every modifier off, locked included", () => {
    const state = { ...STICKY_MODIFIERS_OFF, ctrl: "locked" as const, alt: "one-shot" as const };
    expect(resetStickyModifiers(state)).toEqual(STICKY_MODIFIERS_OFF);
  });

  it("CSI modifier parameters follow the standard encoding: Alt 3, Ctrl 5, Ctrl+Alt 7", () => {
    expect(csiModifierParam({ ctrl: false, alt: false })).toBe(1);
    expect(csiModifierParam({ ctrl: false, alt: true })).toBe(3);
    expect(csiModifierParam({ ctrl: true, alt: false })).toBe(5);
    expect(csiModifierParam({ ctrl: true, alt: true })).toBe(7);
  });
});

describe("encodeStickyInput (typed text through sticky modifiers)", () => {
  it("passes text through unchanged with no modifier", () => {
    expect(encodeStickyInput(STICKY_MODIFIERS_OFF, "ls")).toEqual({ state: STICKY_MODIFIERS_OFF, effect: { kind: "write", data: "ls" } });
  });

  it("Ctrl turns a letter into its control byte and is consumed", () => {
    const state = tapStickyModifier(STICKY_MODIFIERS_OFF, "ctrl", 0);
    const out = encodeStickyInput(state, "r");
    expect(out.effect).toEqual({ kind: "write", data: "\u0012" });
    expect(out.state.ctrl).toBe("off");
  });

  it("Alt prefixes ESC; Ctrl+Alt sends ESC + control byte", () => {
    const alt = { ...STICKY_MODIFIERS_OFF, alt: "one-shot" as const };
    expect(encodeStickyInput(alt, "b").effect).toEqual({ kind: "write", data: "\u001bb" });
    const both = { ...STICKY_MODIFIERS_OFF, alt: "one-shot" as const, ctrl: "one-shot" as const };
    expect(encodeStickyInput(both, "a").effect).toEqual({ kind: "write", data: "\u001b\u0001" });
  });

  it("modifies only the first character of a multi-character insert", () => {
    const state = { ...STICKY_MODIFIERS_OFF, ctrl: "one-shot" as const };
    expect(encodeStickyInput(state, "cd").effect).toEqual({ kind: "write", data: "\u0003d" });
  });

  it("arrow keys carry the CSI modifier parameter, Ctrl+Alt is 7", () => {
    const both = { ...STICKY_MODIFIERS_OFF, alt: "locked" as const, ctrl: "locked" as const };
    const out = encodeStickyInput(both, "\u001b[D");
    expect(out.effect).toEqual({ kind: "write", data: "\u001b[1;7D" });
    expect(out.state.ctrl).toBe("locked");
  });

  it("Ctrl+V pastes the device clipboard only when the host uses Ctrl+V for paste", () => {
    const state = { ...STICKY_MODIFIERS_OFF, ctrl: "one-shot" as const };
    expect(encodeStickyInput(state, "v", { ctrlVPastes: true }).effect).toEqual({ kind: "paste" });
    expect(encodeStickyInput(state, "v", { ctrlVPastes: false }).effect).toEqual({ kind: "write", data: "\u0016" });
  });

  it("Ctrl on Escape resets the modifiers (Esc never stays armed)", () => {
    const state = { ...STICKY_MODIFIERS_OFF, ctrl: "locked" as const };
    const out = encodeStickyInput(state, "\u001b");
    expect(out.state).toEqual(STICKY_MODIFIERS_OFF);
  });
});
