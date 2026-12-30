// Cmd+J on a New chat (MUX-3 case 1): the New chat composer registers how it starts an empty chat (its model, folder,
// project and machine), so the multiplexer can start it and show only the terminal. One starter at a time.
export type NewChatStarter = () => Promise<string | null>;

let starter: NewChatStarter | null = null;

export function registerNewChatStarter(next: NewChatStarter): () => void {
  starter = next;
  notify();
  return () => {
    if (starter !== next) return;
    starter = null;
    notify();
  };
}

export function newChatStarter(): NewChatStarter | null {
  return starter;
}

let runner: (() => void) | null = null;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) listener();
}

export function registerNewChatTerminalRunner(next: () => void): () => void {
  runner = next;
  notify();
  return () => {
    if (runner !== next) return;
    runner = null;
    notify();
  };
}

export function runNewChatTerminal(): boolean {
  if (runner === null || starter === null) return false;
  runner();
  return true;
}

export function subscribeNewChatTerminalRunner(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function hasNewChatTerminalRunner(): boolean {
  return runner !== null;
}

export function newChatTerminalReady(): boolean {
  return runner !== null && starter !== null;
}

export type QuickTerminalTarget = "thread" | "new_chat" | "unavailable";

/**
 * What the sidebar's [>_] New terminal keycap (and Cmd+Option+T) does: a terminal in the open chat's folder; on the New
 * chat screen, start that chat and show only the terminal; otherwise it says why it is unavailable.
 */
export function resolveQuickTerminal(input: { readonly threadReady: boolean; readonly newChatReady: boolean }): QuickTerminalTarget {
  if (input.threadReady) return "thread";
  return input.newChatReady ? "new_chat" : "unavailable";
}
