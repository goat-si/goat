// Sticky Ctrl / Alt for touch terminals (Part 7 MUX-4). A modifier key has three states: off, one-shot (applies to the
// next key, then turns off) and locked (applies until tapped again). A second tap within STICKY_DOUBLE_TAP_MS of the tap
// that armed one-shot locks it. Escape and Ctrl+C reset every modifier. Platform-neutral and pure.

export type StickyLevel = "off" | "one-shot" | "locked";
export type StickyKey = "ctrl" | "alt";

export interface StickyModifiers {
  readonly ctrl: StickyLevel;
  readonly alt: StickyLevel;
  /** The tap that armed one-shot, for the double-tap lock; null once a key consumed it. */
  readonly lastTap: { readonly key: StickyKey; readonly at: number } | null;
}

export type StickyInputEffect =
  | { readonly kind: "write"; readonly data: string }
  | { readonly kind: "paste" };

export interface StickyInputResult {
  readonly state: StickyModifiers;
  readonly effect: StickyInputEffect;
}

export const STICKY_DOUBLE_TAP_MS = 300;
export const STICKY_MODIFIERS_OFF: StickyModifiers = { ctrl: "off", alt: "off", lastTap: null };

export function tapStickyModifier(state: StickyModifiers, key: StickyKey, now: number): StickyModifiers {
  const current = state[key];
  const doubleTap = state.lastTap !== null && state.lastTap.key === key && now - state.lastTap.at <= STICKY_DOUBLE_TAP_MS;
  const next: StickyLevel = current === "off" ? "one-shot" : current === "one-shot" && doubleTap ? "locked" : "off";
  return { ...state, [key]: next, lastTap: next === "one-shot" ? { key, at: now } : null };
}

/** After a key used the modifiers: one-shot turns off, locked stays. */
export function consumeStickyModifiers(state: StickyModifiers): StickyModifiers {
  const ctrl = state.ctrl === "one-shot" ? "off" : state.ctrl;
  const alt = state.alt === "one-shot" ? "off" : state.alt;
  if (ctrl === state.ctrl && alt === state.alt && state.lastTap === null) return state;
  return { ctrl, alt, lastTap: null };
}

export function resetStickyModifiers(_state: StickyModifiers): StickyModifiers {
  return STICKY_MODIFIERS_OFF;
}

export function stickyActive(state: StickyModifiers): { readonly ctrl: boolean; readonly alt: boolean } {
  return { ctrl: state.ctrl !== "off", alt: state.alt !== "off" };
}

/** The standard modifier parameter of CSI key sequences: 1 + Shift(1) + Alt(2) + Ctrl(4). */
export function csiModifierParam(mods: { readonly ctrl: boolean; readonly alt: boolean; readonly shift?: boolean }): number {
  return 1 + (mods.shift ? 1 : 0) + (mods.alt ? 2 : 0) + (mods.ctrl ? 4 : 0);
}

const CTRL_SYMBOLS: Readonly<Record<string, string>> = {
  "@": "\u0000", " ": "\u0000", "[": "\u001b", "\\": "\u001c", "]": "\u001d", "^": "\u001e", "_": "\u001f", "?": "\u007f",
};

/** The control byte for Ctrl plus one character; characters without one pass through. */
export function ctrlByte(char: string): string {
  const lower = char.toLowerCase();
  if (lower.length === 1 && lower >= "a" && lower <= "z") return String.fromCharCode(lower.charCodeAt(0) - 96);
  return CTRL_SYMBOLS[char] ?? char;
}

const ARROW_SEQUENCE = /^\u001b(?:\[|O)([ABCD])$/;

/** A plain arrow key with the given modifiers, e.g. Ctrl+Left as ESC [1;5D. */
export function modifiedArrow(final: "A" | "B" | "C" | "D", mods: { readonly ctrl: boolean; readonly alt: boolean }): string {
  return mods.ctrl || mods.alt ? `\u001b[1;${csiModifierParam(mods)}${final}` : `\u001b[${final}`;
}

/**
 * Applies the armed modifiers to input typed on the soft or hardware keyboard. Only the first character is modified (a
 * soft keyboard may insert a word at once). Escape resets the modifiers; others are consumed.
 */
export function encodeStickyInput(
  state: StickyModifiers,
  data: string,
  options: { readonly ctrlVPastes?: boolean } = {},
): StickyInputResult {
  const mods = stickyActive(state);
  if (data === "\u001b") return { state: resetStickyModifiers(state), effect: { kind: "write", data } };
  if (data.length === 0 || (!mods.ctrl && !mods.alt)) return { state, effect: { kind: "write", data } };
  const next = consumeStickyModifiers(state);
  const arrow = ARROW_SEQUENCE.exec(data);
  if (arrow) return { state: next, effect: { kind: "write", data: modifiedArrow(arrow[1] as "A" | "B" | "C" | "D", mods) } };
  const first = String.fromCodePoint(data.codePointAt(0) ?? 0);
  const rest = data.slice(first.length);
  if (mods.ctrl && !mods.alt && options.ctrlVPastes === true && first.toLowerCase() === "v") {
    return { state: next, effect: { kind: "paste" } };
  }
  const base = mods.ctrl ? ctrlByte(first) : first;
  return { state: next, effect: { kind: "write", data: (mods.alt ? "\u001b" : "") + base + rest } };
}
