// Dialogs a screen keeps mounted while closed (P14-4a entry diet): each is its own chunk. It mounts from its first open
// on (closed, it draws nothing) and stays mounted after, so its close animation and focus return run as before. Its
// chunk loads after the first frame (surfaces.ts preloadDeferredSurfaces) or on the first open; one that did not load
// says so in an error toast whose Try again fetches it again and whose dismissal closes the dialog's owner
// (DeferredLoadFailed).
import { createElement, useState, type ComponentType } from "react";
import { DeferredLoadFailedToast } from "./DeferredLoadFailed.tsx";
import { deferredSurface, type DeferredSurface } from "./deferredSurface.ts";

export function deferredDialog<P extends object>(
  load: () => Promise<ComponentType<P>>,
  isOpen: (props: P) => boolean,
  close: (props: P) => void,
): ComponentType<P> & DeferredSurface {
  const Dialog = deferredSurface<P>(load, {
    failed: (props) => (isOpen(props) ? createElement(DeferredLoadFailedToast, { retry: props.retry, onCancel: () => close(props) }) : null),
  });
  function DeferredDialog(props: P) {
    const open = isOpen(props);
    const [mounted, setMounted] = useState(open);
    if (open && !mounted) setMounted(true);
    return mounted || open ? createElement(Dialog, props) : null;
  }
  return Object.assign(DeferredDialog, { preload: Dialog.preload });
}

