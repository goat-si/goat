// Closing the inspector's face editor from outside it: a press anywhere else, or Escape.
import { useRef, type RefObject } from "react";
import { useDocumentListener, useWindowListener } from "../../hooks/useGlobalListener.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";

/** Spread the returned props on the editor and on its trigger: presses there, or in a portal they open, are inside. */
export function useFaceEditorDismiss({ open, triggerRef, onDismiss }: {
  readonly open: boolean;
  readonly triggerRef: RefObject<HTMLElement | null>;
  readonly onDismiss: () => void;
}): { readonly onPointerDownCapture: () => void } {
  const pressedOutside = useRef(false);
  // Document capture runs before React's root, so a press inside takes this back in onPointerDownCapture below.
  useDocumentListener("pointerdown", () => { pressedOutside.current = true; }, { capture: true, enabled: open });
  // The editor pushes the panel below it down. Closing on pointerdown would move a pressed button away before its click.
  useDocumentListener("click", (event) => {
    // A keyboard click has no press of its own (detail 0).
    if (event.detail === 0 || !pressedOutside.current) return;
    pressedOutside.current = false;
    onDismiss();
  }, { capture: true, enabled: open });
  // A press inside a frame (an HTML card in the chat) reaches this page only as the frame taking focus.
  useWindowListener("blur", () => {
    if (document.activeElement?.matches("iframe, webview")) onDismiss();
  }, { enabled: open });
  // On document: the control just used may be disabled while the face saves, which drops focus to the body.
  useDocumentListener("keydown", (event) => {
    if (event.key !== "Escape" || isImeComposingEvent(event)) return;
    const target = event.target as Node | null;
    if (target !== document.body && !triggerRef.current?.parentElement?.contains(target)) return;
    event.preventDefault();
    event.stopPropagation();
    onDismiss();
    triggerRef.current?.focus();
  }, { capture: true, enabled: open });
  return { onPointerDownCapture: () => { pressedOutside.current = false; } };
}
