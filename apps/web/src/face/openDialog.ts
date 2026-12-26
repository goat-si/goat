// Which dialog covers the page. The stage (faceStage.ts) lives outside React and dialogs come from many places, so it is
// read from the document. Popovers, menus and panels beside the page cover nothing and do not count.

const DIALOG =
  '[aria-modal="true"], dialog[open], [data-slot="dialog-popup"], [data-slot="alert-dialog-popup"], [data-slot="command-dialog-popup"], [data-slot="sheet-popup"]';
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

function hasDialog(nodes: NodeList): boolean {
  for (let i = 0; i < nodes.length; i += 1) {
    const node = nodes[i];
    if (!(node instanceof Element)) continue;
    if (node.matches(DIALOG)) return true;
    // Skip subtree query on leaf elements (e.g. streamed word <span>s).
    if (node.childElementCount > 0 && node.querySelector(DIALOG) !== null) return true;
  }
  return false;
}

/** Tells the listener each time another dialog is on top, or none. */
export function watchDialogs(listener: () => void): void {
  if (observer !== null || typeof MutationObserver === "undefined") return;
  let scheduled = false;
  const read = () => {
    const now = [...document.querySelectorAll(DIALOG)].filter(covers);
    const top = open.at(-1);
    open = [...open.filter((dialog) => now.includes(dialog)), ...now.filter((dialog) => !open.includes(dialog))];
    if (open.at(-1) !== top) listener();
  };
  const scheduleRead = () => {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => {
      scheduled = false;
      read();
    });
  };
  // An answer that streams in changes the page many times a second, so ignore non-dialog attribute toggles
  // (e.g. <details open>) and leaf insertions without walking the DOM.
  const matters = (record: MutationRecord) => {
    if (record.type === "attributes") {
      return record.target instanceof Element && (record.target.matches(DIALOG) || open.includes(record.target));
    }
    if (record.removedNodes.length > 0 && open.some((dialog) => !dialog.isConnected)) return true;
    return record.addedNodes.length > 0 && hasDialog(record.addedNodes);
  };
  observer = new MutationObserver((changes) => {
    if (!scheduled && changes.some(matters)) scheduleRead();
  });
  observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["aria-modal", "data-closed", "open"] });
  read();
}
