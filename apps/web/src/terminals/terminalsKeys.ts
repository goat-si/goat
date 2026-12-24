// The Terminals workspace's chords (lane T2), the same keys as the Threads multiplexer (mux/muxShortcuts.ts) so muscle
// memory carries over: Cmd+Option+T new terminal, Cmd+D / Cmd+Shift+D split right / down, Cmd+Shift+Enter zoom,
// Cmd+W close. Matched on KeyboardEvent.code; Cmd is Ctrl off macOS. Kept here (not imported from mux) so the lazy
// Terminals chunk does not pull the multiplexer's helpers out of the Threads chunk; the pane chords both share (focus,
// swap, equalize) are split/paneChords.ts, matched by matchPaneChord. Pure.
export type TerminalsChord = "newTerminal" | "splitRight" | "splitDown" | "zoom" | "closePane";

export interface ChordEventLike {
  readonly code: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly repeat?: boolean;
  readonly isComposing?: boolean;
}

export const isMac = (platform: string) => /mac|iphone|ipad|ipod/i.test(platform);

export function matchTerminalsChord(event: ChordEventLike, platform: string): TerminalsChord | null {
  if (event.repeat || event.isComposing) return null;
  const mod = isMac(platform) ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (!mod) return null;
  const { altKey: alt, shiftKey: shift, code } = event;
  if (code === "KeyT" && alt && !shift) return "newTerminal";
  if ((code === "Enter" || code === "NumpadEnter") && shift && !alt) return "zoom";
  if (code === "KeyW" && !alt && !shift) return "closePane";
  if (code === "KeyD" && !alt) return shift ? "splitDown" : "splitRight";
  return null;
}

export function terminalsChordLabel(chord: TerminalsChord, platform: string): string {
  const mac = isMac(platform);
  const mod = mac ? "\u2318" : "Ctrl+";
  const shift = mac ? "\u21e7" : "Shift+";
  switch (chord) {
    case "newTerminal": return mod + (mac ? "\u2325" : "Alt+") + "T";
    case "splitRight": return mod + "D";
    case "splitDown": return mod + shift + "D";
    case "zoom": return mod + shift + (mac ? "\u21a9" : "Enter");
    case "closePane": return mod + "W";
  }
}

/** "Zoomed (index/total)": the zoomed pane's reading-order slot among the tab's panes. */
export function zoomSlot(paneIds: readonly string[], zoomed: string | null): { readonly index: number; readonly total: number } | null {
  const index = zoomed === null ? -1 : paneIds.indexOf(zoomed);
  return index < 0 || paneIds.length < 2 ? null : { index: index + 1, total: paneIds.length };
}
