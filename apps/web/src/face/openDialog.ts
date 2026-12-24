// Which dialog covers the page. The stage (faceStage.ts) lives outside React and dialogs come from many places, so it is
// read from the document. Popovers, menus and panels beside the page cover nothing and do not count.

const DIALOG =
  '[aria-modal="true"], dialog[open], [data-code-join-overlay], [data-slot="dialog-popup"], [data-slot="alert-dialog-popup"], [data-slot="command-dialog-popup"], [data-slot="sheet-popup"]';
/** On its way out, or only prepared. */
const CLOSED = "[data-closed], [hidden], [inert]";

/** A dialog over the page is fixed to the window. A card in a panel may call itself modal too, and covers nothing. */
function covers(dialog: Element): boolean {
  if (dialog.matches(CLOSED)) return false;
  for (let part: Element | null = dialog; part !== null; part = part.parentElement) if (getComputedStyle(part).position === "fixed") return true;
  return false;
}

/** Open dialogs, the last one opened at the end. */
let open: readonly Element[] = [];
let observer: MutationObserver | null = null;

/** Whether an open dialog lies over this element. */
export function behindDialog(element: Element): boolean {
  const top = open.at(-1);
  return top !== undefined && !top.contains(element);
}

/** Tells the listener each time another dialog is on top, or none. */
export function watchDialogs(listener: () => void): void {
  if (observer !== null || typeof MutationObserver === "undefined") return;
  const read = () => {
    const now = [...document.querySelectorAll(DIALOG)].filter(covers);
    const top = open.at(-1);
    open = [...open.filter((dialog) => now.includes(dialog)), ...now.filter((dialog) => !open.includes(dialog))];
    if (open.at(-1) !== top) listener();
  };
  // An answer that streams in changes the page many times a second, so only what came or went is looked at.
  const matters = ({ type, addedNodes, removedNodes }: MutationRecord) =>
    type === "attributes" ||
    (removedNodes.length > 0 && open.some((dialog) => !dialog.isConnected)) ||
    [...addedNodes].some((node) => node instanceof Element && (node.matches(DIALOG) || node.querySelector(DIALOG) !== null));
  observer = new MutationObserver((changes) => {
    if (changes.some(matters)) read();
  });
  observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["aria-modal", "data-closed", "open"] });
  read();
}
