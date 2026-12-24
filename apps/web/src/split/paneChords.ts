// The chords every split surface shares (the thread multiplexer, the Terminals workspace, the bot home's split thread):
// Cmd+Option+arrow moves to the pane on that side, Cmd+Option+Shift+arrow swaps with it, Cmd+Shift+= evens the panes out,
// and Cmd+Option+Backslash opens the bot home's thread picker. Cmd is Ctrl off macOS. Matched on KeyboardEvent.code, so
// Shift and Option never change the key. Pure, and small enough to live in the entry chunk.
import type { MuxPaneDirection } from "@goat2/client";

export type PaneChord =
  | { readonly kind: "focus" | "swap"; readonly direction: MuxPaneDirection }
  | { readonly kind: "equalize" };

export interface PaneChordEventLike {
  readonly code?: string | undefined;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly repeat?: boolean | undefined;
  readonly isComposing?: boolean | undefined;
  readonly getModifierState?: ((key: "AltGraph") => boolean) | undefined;
}

const ARROWS: Readonly<Record<string, MuxPaneDirection>> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };
const isMac = (platform: string) => /mac|iphone|ipad|ipod/i.test(platform);

/** Cmd held (Ctrl off macOS), and not the AltGr that Windows and Linux report as Ctrl+Alt while a character is typed. */
function modHeld(event: PaneChordEventLike, platform: string): boolean {
  if (isMac(platform)) return event.metaKey && !event.ctrlKey;
  return event.ctrlKey && !event.metaKey && event.getModifierState?.("AltGraph") !== true;
}

export function matchPaneChord(event: PaneChordEventLike, platform: string): PaneChord | null {
  if (event.repeat || event.isComposing || !modHeld(event, platform)) return null;
  const code = event.code ?? "";
  if (code === "Equal" && event.shiftKey && !event.altKey) return { kind: "equalize" };
  const direction = event.altKey ? ARROWS[code] : undefined;
  return direction === undefined ? null : { kind: event.shiftKey ? "swap" : "focus", direction };
}

export function matchSplitPickerChord(event: PaneChordEventLike, platform: string): boolean {
  return event.code === "Backslash" && event.altKey && !event.shiftKey && !event.repeat && modHeld(event, platform);
}

/** A chord as this platform writes it, from its keys after Cmd or Ctrl ("alt", "shift", then the key itself). */
export function paneChordLabel(keys: readonly string[], platform: string): string {
  const mac = isMac(platform);
  const names: Readonly<Record<string, string>> = mac ? { alt: "\u2325", shift: "\u21e7" } : { alt: "Alt+", shift: "Shift+" };
  return (mac ? "\u2318" : "Ctrl+") + keys.map((key) => names[key] ?? key).join("");
}

export const EQUALIZE_KEYS = ["shift", "="] as const;
export const SPLIT_PICKER_KEYS = ["alt", "\\"] as const;
const ARROW_LABELS: Readonly<Record<MuxPaneDirection, string>> = { left: "\u2190", right: "\u2192", up: "\u2191", down: "\u2193" };

export function swapPaneKeys(direction: MuxPaneDirection): readonly string[] {
  return ["alt", "shift", ARROW_LABELS[direction]];
}

/** "Split thread (Cmd+Option+Backslash)": a control's name with its chord, or the name alone when it has none. */
export function withShortcut(label: string, shortcut: string | null | undefined): string {
  return shortcut ? label + " (" + shortcut + ")" : label;
}
