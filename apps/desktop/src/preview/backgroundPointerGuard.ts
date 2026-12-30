// On macOS the first click activates a background window, but scrolling can reach its page immediately.

export interface GuardedMouseEvent {
  readonly type: string;
  readonly button?: string;
}

export interface BackgroundPointerGuard {
  // Agent and remote input bypass the local focus guard.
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

export function isBackgroundWindow(owner: OwnerWindow | null | undefined): boolean {
  return owner !== null && owner !== undefined && !owner.isDestroyed() && owner.isFocusable() && !owner.isFocused();
}
