// Foldables and wide phones (Part 7 MUX-4): at 769pt and wider an open terminal sits beside the chat in a 2-pane split
// that snaps to a vertical hinge. Both panes keep the same React keys in every mode, so folding or unfolding never
// remounts the terminal view (or drops its PTY attachment). Also the terminal render tiers and reduced-motion timing.

export const FOLDABLE_MIN_PT = 769;
export const FOLDABLE_PANE_KEYS = { chat: "lens-chat", terminal: "lens-terminal" } as const;
const MIN_CHAT_PT = 320;
const MIN_TERMINAL_PT = 240;
const LENS_TRANSITION_MS = 160;

export interface FoldHinge {
  /** Left edge of a vertical hinge, in points from the window's left edge. */
  readonly x: number;
  readonly width: number;
}

export interface PaneSpan {
  readonly x: number;
  readonly width: number;
}

export type FoldableLayout =
  | { readonly mode: "lens" }
  | { readonly mode: "two-pane"; readonly snapped: boolean; readonly chat: PaneSpan; readonly terminal: PaneSpan };

export function resolveFoldableLayout(input: {
  readonly widthPt: number;
  readonly hinge: FoldHinge | null;
  readonly terminalOpen: boolean;
  /** Chat share in percent when there is no usable hinge. */
  readonly chatWeight?: number;
}): FoldableLayout {
  if (input.widthPt < FOLDABLE_MIN_PT || !input.terminalOpen) return { mode: "lens" };
  const hinge = input.hinge;
  if (hinge !== null && hinge.width >= 0) {
    const chatWidth = hinge.x;
    const terminalX = hinge.x + hinge.width;
    const terminalWidth = input.widthPt - terminalX;
    if (chatWidth >= MIN_CHAT_PT && terminalWidth >= MIN_TERMINAL_PT) {
      return { mode: "two-pane", snapped: true, chat: { x: 0, width: chatWidth }, terminal: { x: terminalX, width: terminalWidth } };
    }
  }
  const weight = Math.min(80, Math.max(20, input.chatWeight ?? 50));
  const chatWidth = Math.round((input.widthPt * weight) / 100);
  return { mode: "two-pane", snapped: false, chat: { x: 0, width: chatWidth }, terminal: { x: chatWidth, width: input.widthPt - chatWidth } };
}

export type TerminalRenderTier = "live" | "throttled" | "paused";

/** live: shown and focused; throttled: shown beside the focused pane; paused (0fps): hidden or the app in background. */
export function terminalRenderTier(input: { readonly visible: boolean; readonly focused: boolean; readonly appActive: boolean }): TerminalRenderTier {
  if (!input.visible || !input.appActive) return "paused";
  return input.focused ? "live" : "throttled";
}

export function lensTransitionMs(reducedMotion: boolean): number {
  return reducedMotion ? 0 : LENS_TRANSITION_MS;
}
