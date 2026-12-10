// The touch terminal's Special Key Bar (Part 7 MUX-4): 8 fixed keys, scrolling extras, sticky Ctrl / Alt, the left-edge
// back-swipe guard and the resize debounce. Pure; the mobile app draws the bar and runs the timers.
import {
  consumeStickyModifiers,
  modifiedArrow,
  resetStickyModifiers,
  stickyActive,
  tapStickyModifier,
  type StickyModifiers,
} from "./terminalStickyModifier.ts";

export type TerminalKeyBarFixedKey = "esc" | "tab" | "ctrl" | "up" | "down" | "left" | "right" | "ctrl-c";
export type TerminalKeyBarExtraKey = "alt" | "paste" | "clear" | "attach-output";
export type TerminalKeyBarKey = TerminalKeyBarFixedKey | TerminalKeyBarExtraKey;

export const TERMINAL_KEY_BAR_FIXED_KEYS: readonly TerminalKeyBarFixedKey[] = ["esc", "tab", "ctrl", "up", "down", "left", "right", "ctrl-c"];
export const TERMINAL_KEY_BAR_EXTRA_KEYS: readonly TerminalKeyBarExtraKey[] = ["alt", "paste", "clear", "attach-output"];

/** Smallest touch target of a key (Apple HIG 44pt; Android's 48dp keys sit inside the 56dp bar). */
export const TERMINAL_KEY_MIN_TARGET_PT = 44;
/** The left edge belongs to the system back swipe; terminal horizontal gestures start right of it. */
export const TERMINAL_EDGE_GUARD_PT = 24;
/** Trailing debounce of terminal.resize while the keyboard animates or the device rotates. */
export const TERMINAL_RESIZE_DEBOUNCE_MS = 120;

export function terminalKeyBarHeight(platform: "ios" | "android"): number {
  return platform === "android" ? 56 : 52;
}

export function isTerminalGestureStart(x: number): boolean {
  return x > TERMINAL_EDGE_GUARD_PT;
}

export type KeyBarEffect =
  | { readonly kind: "none" }
  | { readonly kind: "write"; readonly data: string }
  | { readonly kind: "paste" }
  | { readonly kind: "clear" }
  | { readonly kind: "attach-output" };

export interface KeyBarResult {
  readonly state: StickyModifiers;
  readonly effect: KeyBarEffect;
}

const ARROW_FINAL = { up: "A", down: "B", right: "C", left: "D" } as const;

export function pressKeyBarKey(state: StickyModifiers, key: TerminalKeyBarKey, now: number): KeyBarResult {
  switch (key) {
    case "ctrl":
    case "alt":
      return { state: tapStickyModifier(state, key, now), effect: { kind: "none" } };
    case "esc":
      return { state: resetStickyModifiers(state), effect: { kind: "write", data: "\u001b" } };
    case "ctrl-c":
      return { state: resetStickyModifiers(state), effect: { kind: "write", data: "\u0003" } };
    case "tab":
      return { state: consumeStickyModifiers(state), effect: { kind: "write", data: (stickyActive(state).alt ? "\u001b" : "") + "\t" } };
    case "up":
    case "down":
    case "left":
    case "right":
      return { state: consumeStickyModifiers(state), effect: { kind: "write", data: modifiedArrow(ARROW_FINAL[key], stickyActive(state)) } };
    case "paste":
      return { state: consumeStickyModifiers(state), effect: { kind: "paste" } };
    case "clear":
      return { state: resetStickyModifiers(state), effect: { kind: "clear" } };
    case "attach-output":
      return { state, effect: { kind: "attach-output" } };
  }
}
