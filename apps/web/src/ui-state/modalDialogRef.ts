// The ref of a dialog that is built without the dialog component: the keyboard stays in it, and Escape presses its
// button with the action "cancel" (providers/ui.tsx Button actionId), which does nothing while that is disabled.
import { isImeComposingEvent } from "./ime.ts";
import { attachModalFocusTrap } from "./modalFocusTrap.ts";

export function modalDialogRef(dialog: HTMLElement | null): (() => void) | undefined {
  if (dialog === null) return undefined;
  const release = attachModalFocusTrap(dialog);
  const onKey = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || isImeComposingEvent(event)) return;
    // The Settings page closes on an Escape nobody took.
    event.preventDefault();
    event.stopPropagation();
    dialog.querySelector<HTMLButtonElement>('[data-provider-action="cancel"]')?.click();
  };
  window.addEventListener("keydown", onKey, true);
  return () => {
    window.removeEventListener("keydown", onKey, true);
    release();
  };
}
