// Cmd+J (terminal.toggle) in the View Multiplexer (Part 7 MUX-3 §3.1/§4.1): seven cases, resolved from what the stage
// shows. Spawning or attaching needs the terminal grant; moving focus between panes already on screen does not. Pure.

export interface ToggleTerminalRef {
  readonly terminalId: string;
  readonly live: boolean;
  /** When the person last focused it (0 when never). */
  readonly lastFocusedAt: number;
}

export interface TogglePaneRef {
  readonly paneId: string;
  readonly kind: "chat" | "terminal";
  readonly threadKey: string;
  readonly lastFocusedAt: number;
}

export type TerminalToggleContext =
  | { readonly view: "new_chat"; readonly canOpenTerminal: boolean }
  | { readonly view: "single"; readonly threadKey: string; readonly canOpenTerminal: boolean; readonly terminals: ReadonlyArray<ToggleTerminalRef> }
  | {
      readonly view: "space";
      readonly canOpenTerminal: boolean;
      readonly zoomed: boolean;
      readonly focused: Omit<TogglePaneRef, "lastFocusedAt">;
      readonly panes: ReadonlyArray<TogglePaneRef>;
    };

export type TerminalToggleAction =
  /** 1: New chat: start the chat and spawn a terminal beside it, [New chat | Terminal]. */
  | { readonly case: "new_chat_spawn" }
  /** 2: one chat without terminals: spawn one beside it, [Chat | Terminal]. */
  | { readonly case: "single_spawn"; readonly threadKey: string }
  /** 3: one chat with terminals: show its most recent one beside it (no duplicate spawn). */
  | { readonly case: "single_attach"; readonly threadKey: string; readonly terminalId: string }
  /** 4: Space, chat focused: focus a terminal pane (its own thread's first), unzooming. */
  | { readonly case: "space_focus_terminal"; readonly paneId: string; readonly unzoom: boolean }
  /** 5: Space, terminal focused: focus a chat pane; the PTY keeps running. */
  | { readonly case: "space_focus_chat"; readonly paneId: string; readonly unzoom: boolean }
  /** 6: Space without a terminal pane: spawn one beside the focused chat. */
  | { readonly case: "space_spawn"; readonly threadKey: string; readonly besidePaneId: string }
  /** 7: no terminal grant: a non-blocking notice, nothing opens. */
  | { readonly case: "denied" }
  | { readonly case: "none" };

function mostRecent<T extends { readonly lastFocusedAt: number }>(items: ReadonlyArray<T>): T | null {
  let best: T | null = null;
  for (const item of items) if (best === null || item.lastFocusedAt > best.lastFocusedAt) best = item;
  return best;
}

function bestPane(panes: ReadonlyArray<TogglePaneRef>, kind: "chat" | "terminal", threadKey: string): TogglePaneRef | null {
  const ofKind = panes.filter((pane) => pane.kind === kind);
  return mostRecent(ofKind.filter((pane) => pane.threadKey === threadKey)) ?? mostRecent(ofKind);
}

export function resolveTerminalToggle(context: TerminalToggleContext): TerminalToggleAction {
  switch (context.view) {
    case "new_chat":
      return context.canOpenTerminal ? { case: "new_chat_spawn" } : { case: "denied" };
    case "single": {
      if (!context.canOpenTerminal) return { case: "denied" };
      const recent = mostRecent(context.terminals.filter((t) => t.live)) ?? mostRecent(context.terminals);
      return recent
        ? { case: "single_attach", threadKey: context.threadKey, terminalId: recent.terminalId }
        : { case: "single_spawn", threadKey: context.threadKey };
    }
    case "space": {
      const { focused } = context;
      if (focused.kind === "terminal") {
        const chat = bestPane(context.panes, "chat", focused.threadKey);
        return chat ? { case: "space_focus_chat", paneId: chat.paneId, unzoom: context.zoomed } : { case: "none" };
      }
      const terminal = bestPane(context.panes, "terminal", focused.threadKey);
      if (terminal) return { case: "space_focus_terminal", paneId: terminal.paneId, unzoom: context.zoomed };
      return context.canOpenTerminal ? { case: "space_spawn", threadKey: focused.threadKey, besidePaneId: focused.paneId } : { case: "denied" };
    }
  }
}
