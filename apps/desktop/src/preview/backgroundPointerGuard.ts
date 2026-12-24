// Presses that reach an embedded page (a browser guest, its popups, a document or artifact viewer) while its window is not the
// key window were not meant for that page: macOS gives the first click on a window behind another to the window alone. Electron
// hands over every mouse event before the page sees it, so the guard drops those presses there. Scrolling and moving stay, as
// macOS scrolls a window behind another on purpose.

/** The parts of Electron's MouseInputEvent the guard reads. */
export interface GuardedMouseEvent {
  readonly type: string;
  readonly button?: string;
}

export interface BackgroundPointerGuard {
  /**
   * Whether the page must not get this event. exempt marks input that is not a person at this machine (the agent, a person
   * on another machine): it always passes.
   */
  swallows(mouse: GuardedMouseEvent, exempt: boolean): boolean;
}

export function createBackgroundPointerGuard(deps: {
  readonly platform: NodeJS.Platform;
  readonly inBackground: () => boolean;
}): BackgroundPointerGuard {
  /** Buttons whose press was dropped: their release is dropped too, even when the window came forward in between. */
  const dropped = new Set<string>();
  return {
    swallows(mouse, exempt) {
      if (deps.platform !== "darwin") return false;
      const button = mouse.button ?? "left";
      if (mouse.type === "mouseDown") {
        if (exempt || !deps.inBackground()) {
          dropped.delete(button);
          return false;
        }
        dropped.add(button);
        return true;
      }
      if (exempt) return false;
      // A release whose press was delivered always passes, or the page would keep the button down.
      if (mouse.type === "mouseUp") return dropped.delete(button);
      return mouse.type === "contextMenu" && deps.inBackground();
    },
  };
}

interface GuardedContents {
  on(event: "before-mouse-event", listener: (event: { preventDefault(): void }, mouse: GuardedMouseEvent) => void): unknown;
}

/** Guards an embedded page that takes no agent or remote input (security/docViewerIsolation.ts). */
export function guardBackgroundPointer(contents: GuardedContents, deps: Parameters<typeof createBackgroundPointerGuard>[0]): void {
  const guard = createBackgroundPointerGuard(deps);
  contents.on("before-mouse-event", (event, mouse) => {
    if (guard.swallows(mouse, false)) event.preventDefault();
  });
}

interface OwnerWindow {
  isDestroyed(): boolean;
  isFocusable(): boolean;
  isFocused(): boolean;
}

/** Whether a page's window is one a person could have in front but has not. A window that never takes focus is not. */
export function isBackgroundWindow(owner: OwnerWindow | null | undefined): boolean {
  return owner !== null && owner !== undefined && !owner.isDestroyed() && owner.isFocusable() && !owner.isFocused();
}
