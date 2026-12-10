// Mobile thread lens (Part 7 MUX-4): at 768pt and below a thread shows either its chat or one of its terminals, switched
// by a one-tap [chat | terminal] segment. Switching to chat never closes a terminal: its view stays mounted (hidden,
// paused) until the person leaves the thread. Pure decisions; the app owns the views.

export const MOBILE_LENS_MAX_PT = 768;
/** Terminal views kept mounted per thread at once; the least recently shown one past the cap unmounts (its PTY lives on). */
export const LENS_MOUNTED_TERMINAL_CAP = 4;

export type MobileLens = "chat" | "terminal";
export type LensTerminalStatus = "starting" | "running" | "exited" | "error" | "unknown";

export interface LensTerminal {
  readonly terminalId: string;
  readonly status: LensTerminalStatus;
  /** When the person last showed this terminal (or the host last touched it): larger is more recent. */
  readonly lastActiveAt: number;
}

export interface LensToggleContext {
  readonly terminals: readonly LensTerminal[];
  readonly lastActiveTerminalId: string | null;
  readonly canOperate: boolean;
}

export type LensAction =
  | { readonly kind: "spawn" }
  | { readonly kind: "read-only-notice" }
  | { readonly kind: "show"; readonly terminalId: string; readonly restart: boolean; readonly picker: boolean; readonly count: number }
  | { readonly kind: "show-chat" };

export interface LensState {
  readonly lens: MobileLens;
  readonly activeTerminalId: string | null;
}

export function usesMobileLens(widthPt: number): boolean {
  return widthPt <= MOBILE_LENS_MAX_PT;
}

function mostRecent(terminals: readonly LensTerminal[]): LensTerminal | null {
  let best: LensTerminal | null = null;
  for (const terminal of terminals) if (best === null || terminal.lastActiveAt > best.lastActiveAt) best = terminal;
  return best;
}

export function resolveLensToggle(lens: MobileLens, context: LensToggleContext): LensAction {
  if (lens === "terminal") return { kind: "show-chat" };
  const count = context.terminals.length;
  if (count === 0) return context.canOperate ? { kind: "spawn" } : { kind: "read-only-notice" };
  const target = context.terminals.find((terminal) => terminal.terminalId === context.lastActiveTerminalId) ?? mostRecent(context.terminals);
  const chosen = target ?? context.terminals[0];
  if (chosen === undefined) return { kind: "show-chat" };
  const ended = chosen.status === "exited" || chosen.status === "error";
  return { kind: "show", terminalId: chosen.terminalId, restart: ended && context.canOperate, picker: count >= 2, count };
}

export function lensPicker(terminals: readonly LensTerminal[], activeTerminalId: string | null) {
  const index = terminals.findIndex((terminal) => terminal.terminalId === activeTerminalId);
  return { visible: terminals.length >= 2, count: terminals.length, activeIndex: Math.max(0, index) };
}

/**
 * The terminal views to keep mounted: previously mounted ones still listed by the host, plus the active one (kept even
 * before the host's list names it), least recent first, trimmed from the front to the cap.
 */
export function nextMountedTerminals(
  mounted: readonly string[],
  activeTerminalId: string | null,
  listedTerminalIds: readonly string[],
  cap = LENS_MOUNTED_TERMINAL_CAP,
): string[] {
  const listed = new Set(listedTerminalIds);
  const kept = mounted.filter((id) => id !== activeTerminalId && listed.has(id));
  const next = activeTerminalId === null ? kept : [...kept, activeTerminalId];
  return next.slice(Math.max(0, next.length - Math.max(1, cap)));
}

/** The host's terminal list changed: a closed active terminal moves to the most recent remaining one, or back to chat. */
export function reconcileLens(state: LensState, terminals: readonly LensTerminal[]): LensState {
  if (state.activeTerminalId === null || terminals.some((terminal) => terminal.terminalId === state.activeTerminalId)) return state;
  const fallback = mostRecent(terminals);
  if (fallback === null) return { lens: "chat", activeTerminalId: null };
  return { lens: state.lens, activeTerminalId: fallback.terminalId };
}
