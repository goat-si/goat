import { useRef, useState, type MutableRefObject } from "react";
import { consumeEscape } from "../ui-state/escapeStack.ts";

export type ModelChipOpenReason = "click" | "keyboard" | null;

export function isRestorableFocusTarget(el: Element | null): el is HTMLElement {
  return (
    el instanceof HTMLElement &&
    el !== document.body &&
    el !== document.documentElement &&
    el.isConnected &&
    !el.hasAttribute("disabled")
  );
}

function focusPreferredPickerRow(node: HTMLElement): boolean {
  if (!node.isConnected) return false;
  const target =
    node.querySelector<HTMLElement>('button[data-model-row][aria-pressed="true"]:not(:disabled)') ??
    node.querySelector<HTMLElement>("button[data-model-row]:not(:disabled)") ??
    node.querySelector<HTMLElement>("[data-model-rail] button:not(:disabled)");
  if (!target) return false;
  target.focus({ preventScroll: true });
  return true;
}

export function isModelChipArrowSource(
  activeEl: Element | null,
  root: HTMLElement | null,
  popup: HTMLElement | null,
): boolean {
  return activeEl === document.body || Boolean(root?.contains(activeEl)) || activeEl === popup;
}

function syncChipRootFocus(
  rootEl: HTMLDivElement | null,
  rootRef: MutableRefObject<HTMLDivElement | null>,
  popupRef: MutableRefObject<HTMLDivElement | null>,
  open: boolean,
  openReason: ModelChipOpenReason,
  openNonce: number,
  prevRef: MutableRefObject<HTMLElement | null>,
  obsRef: MutableRefObject<MutationObserver | null>,
  nonceRef: MutableRefObject<number>,
): void {
  rootRef.current = rootEl;
  if (!rootEl || !open) {
    obsRef.current?.disconnect();
    obsRef.current = null;
    return;
  }
  const node = popupRef.current;
  if (!node || openReason !== "keyboard" || nonceRef.current === openNonce) return;
  nonceRef.current = openNonce;
  const active = document.activeElement;
  if (isRestorableFocusTarget(active) && !node.contains(active) && !rootEl.contains(active)) {
    prevRef.current = active;
  }
  obsRef.current?.disconnect();
  obsRef.current = null;
  if (focusPreferredPickerRow(node)) return;
  node.tabIndex = -1;
  node.style.outline = "none";
  node.focus({ preventScroll: true });
  const observer = new MutationObserver(() => {
    if (document.activeElement === node && focusPreferredPickerRow(node)) {
      observer.disconnect();
      if (obsRef.current === observer) obsRef.current = null;
    }
  });
  obsRef.current = observer;
  observer.observe(node, { childList: true, subtree: true });
}

function handleChipEscape(
  event: KeyboardEvent,
  effortOpen: boolean,
  applying: boolean,
  effortRef: MutableRefObject<HTMLButtonElement | null>,
  restoreEffortFocus: MutableRefObject<boolean>,
  prevRef: MutableRefObject<HTMLElement | null>,
  triggerRef: MutableRefObject<HTMLButtonElement | null>,
  setEffortOpen: (next: boolean) => void,
  setOpen: (next: boolean) => void,
  setOpenReason: (next: ModelChipOpenReason) => void,
): void {
  consumeEscape(event);
  if (effortOpen) {
    setEffortOpen(false);
    if (effortRef.current?.disabled && applying) restoreEffortFocus.current = true;
    else effortRef.current?.focus();
    return;
  }
  setOpen(false);
  setOpenReason(null);
  const prev = prevRef.current;
  prevRef.current = null;
  const target = isRestorableFocusTarget(prev) ? prev : triggerRef.current;
  if (isRestorableFocusTarget(target)) target.focus();
}

export function useModelChipFocus(
  open: boolean,
  openNonce: number,
  off: boolean,
  setOpen: (next: boolean) => void,
  setEffortOpen: (next: boolean) => void,
) {
  const [openReason, setOpenReason] = useState<ModelChipOpenReason>(null);
  const [seenOpenNonce, setSeenOpenNonce] = useState(openNonce);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const pickerObserverRef = useRef<MutationObserver | null>(null);
  const focusedKeyboardNonceRef = useRef(0);

  if (openNonce !== seenOpenNonce) {
    setSeenOpenNonce(openNonce);
    if (openNonce > 0 && !off) {
      setEffortOpen(false);
      setOpen(true);
      setOpenReason("keyboard");
    }
  }

  return [
    (el: HTMLButtonElement | null) => { triggerRef.current = el; },
    (rootEl: HTMLDivElement | null, rootRef: MutableRefObject<HTMLDivElement | null>, popupRef: MutableRefObject<HTMLDivElement | null>) =>
      syncChipRootFocus(rootEl, rootRef, popupRef, open, openReason, openNonce, previousFocusRef, pickerObserverRef, focusedKeyboardNonceRef),
    () => {
      setEffortOpen(false);
      if (open) { previousFocusRef.current = null; setOpenReason(null); setOpen(false); return; }
      const active = document.activeElement;
      previousFocusRef.current = isRestorableFocusTarget(active) ? active : triggerRef.current;
      setOpenReason("click");
      setOpen(true);
    },
    (alsoCloseEffort = false) => {
      previousFocusRef.current = null;
      setOpenReason(null);
      setOpen(false);
      if (alsoCloseEffort) setEffortOpen(false);
    },
    (e: KeyboardEvent, effortOpen: boolean, applying: boolean, effortRef: MutableRefObject<HTMLButtonElement | null>, restoreEffortFocus: MutableRefObject<boolean>) =>
      handleChipEscape(e, effortOpen, applying, effortRef, restoreEffortFocus, previousFocusRef, triggerRef, setEffortOpen, setOpen, setOpenReason),
  ] as const;
}
