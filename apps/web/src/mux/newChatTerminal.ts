// Cmd+J on a New chat (MUX-3 case 1): the New chat composer registers how it starts an empty chat (its model, folder,
// project and machine), so the multiplexer can start it and open a terminal beside it. One starter at a time.
export type NewChatStarter = () => Promise<string | null>;

let starter: NewChatStarter | null = null;

export function registerNewChatStarter(next: NewChatStarter): () => void {
  starter = next;
  return () => { if (starter === next) starter = null; };
}

export function newChatStarter(): NewChatStarter | null {
  return starter;
}

// The multiplexer's case-1 runner (start the chat, then open a terminal beside it), for the ghost button.
let runner: (() => void) | null = null;
const listeners = new Set<() => void>();

export function registerNewChatTerminalRunner(next: () => void): () => void {
  runner = next;
  for (const listener of listeners) listener();
  return () => {
    if (runner !== next) return;
    runner = null;
    for (const listener of listeners) listener();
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
