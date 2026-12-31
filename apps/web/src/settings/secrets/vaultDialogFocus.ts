import { ESCAPE_OWNER_SELECTOR, isNonBlockingOverlay, MODAL_SELECTOR } from "../../ui-state/escapeStack.ts";
import { attachModalFocusTrap } from "../../ui-state/modalFocusTrap.ts";

/** Keeps the focus inside an open dialog, starting in its first field. The returned function gives it back, or to the list of
 * entries when the button that opened the dialog went away with the change. */
export function holdDialogFocus(frame: HTMLElement | null): () => void {
  if (!frame) return () => {};
  const release = attachModalFocusTrap(frame);
  frame.querySelector("input")?.focus();
  return () => {
    release();
    queueMicrotask(() => {
      if (document.activeElement === document.body) document.getElementById("vault-credentials")?.focus();
    });
  };
}

/** Whether an Escape belongs to a layer other than this form: one around the pressed element, an open dialog, or one inside the form. */
export function isEscapeForAnother(event: KeyboardEvent, root: HTMLElement | null): boolean {
  if (!root) return false;
  const others = (selector: string) =>
    [...document.querySelectorAll(selector)].filter((el) => !isNonBlockingOverlay(el) && el !== root && !root.contains(el));
  const target = event.target instanceof Node ? event.target : null;
  if (target && !root.contains(target)) {
    if (others(ESCAPE_OWNER_SELECTOR).some((el) => el.contains(target))) return true;
    if (others(MODAL_SELECTOR).some((el) => el.getAttribute("aria-modal") === "true")) return true;
  }
  return [...root.querySelectorAll(ESCAPE_OWNER_SELECTOR)].some((el) => !isNonBlockingOverlay(el));
}
