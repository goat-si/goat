// Keeps the keyboard inside a dialog that is built without the dialog component.
const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "a[href]",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

/**
 * Moves keyboard focus into a modal/drawer container, traps Tab navigation inside it,
 * and restores focus to the previously focused element on cleanup, unless it has gone somewhere else since,
 * such as to a dialog that outlives this one.
 */
export function attachModalFocusTrap(container: HTMLElement): () => void {
  const previousFocus =
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;

  const getFocusables = (): HTMLElement[] =>
    Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
      (el) => el.tabIndex >= 0,
    );

  const initialTarget = getFocusables()[0] ?? container;
  initialTarget.focus();

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Tab") return;
    const focusables = getFocusables();
    if (focusables.length === 0) {
      event.preventDefault();
      container.focus();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (!first || !last) return;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || active === container || !container.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || !container.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  };

  container.addEventListener("keydown", onKeyDown);
  return () => {
    container.removeEventListener("keydown", onKeyDown);
    const active = document.activeElement;
    const moved = active !== null && active !== document.body && !container.contains(active);
    if (previousFocus && previousFocus.isConnected && !moved) {
      previousFocus.focus();
    }
  };
}
