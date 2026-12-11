// GOAT 2 only (P3-T large paste adaptation, owner decision 2026-11-29); no v1 counterpart. Listed in docs/PROVENANCE.md.
// v1 encodes a paste synchronously, so a shortcut the drawer writes from the surface's beforeKey callback reaches the
// shell after the paste. The adapted surface encodes a large paste across tasks. While it runs beforeKey it publishes
// its input order here, and the terminal write command (seam/state/terminal.ts) sends through that order. The order
// runs the send at once when no paste is pending, otherwise behind the paste.
export type TerminalInputOrder = (send: () => void | Promise<void>) => void | Promise<void>;

let current: TerminalInputOrder | null = null;

export function withTerminalInputOrder<T>(order: TerminalInputOrder, run: () => T): T {
  const previous = current;
  current = order;
  try {
    return run();
  } finally {
    current = previous;
  }
}

/** Sends now, or through the order of the surface whose key handler is running. */
export function orderTerminalInput(send: () => void | Promise<void>): void | Promise<void> {
  return current === null ? send() : current(send);
}
