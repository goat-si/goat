// Dialogs a screen keeps mounted while closed (P14-4a entry diet): each is its own chunk. Until the chunk is there a closed
// dialog draws nothing and fetches nothing; once it is there (the idle preload after the first frame, surfaces.shell.ts
// preloadDeferredSurfaces, or a first open) every instance mounts closed as before, so an open plays its enter animation
// and a close its exit animation and focus return. A dialog opened before its chunk arrived opens as the chunk lands. A
// chunk that did not load says so in an error toast whose Try again fetches it again and whose dismissal closes the
// dialog's owner (DeferredLoadFailed.tsx); opening it again later fetches it again.
import { createElement, useState, useSyncExternalStore, type ComponentType } from "react";
import { DeferredLoadFailedToast } from "./DeferredLoadFailed.tsx";
import { deferredSurface, type DeferredSurface } from "./deferredSurface.ts";

/** For overlays mounted only while open. Dismissing a failed load also closes its owner. */
export function deferredOverlay<P extends object>(
  load: () => Promise<ComponentType<P>>,
  close: (props: P) => void,
) {
  return deferredSurface<P>(load, {
    failed: (props) => createElement(DeferredLoadFailedToast, { retry: props.retry, onCancel: () => close(props) }),
  });
}

export function deferredDialog<P extends object>(
  load: () => Promise<ComponentType<P>>,
  isOpen: (props: P) => boolean,
  close: (props: P) => void,
): ComponentType<P> & DeferredSurface {
  let ready = false;
  const listeners = new Set<() => void>();
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };
  const isReady = () => ready;
  const Dialog = deferredSurface<P>(
    () => load().then((component) => {
      ready = true;
      for (const listener of listeners) listener();
      return component;
    }),
    {
      failed: (props) => (isOpen(props) ? createElement(DeferredLoadFailedToast, { retry: props.retry, onCancel: () => close(props) }) : null),
    },
  );
  function DeferredDialog(props: P) {
    const open = isOpen(props);
    const loaded = useSyncExternalStore(subscribe, isReady, isReady);
    // Each open while the chunk is still missing mounts a fresh surface, so opening again after a failed load fetches it
    // again instead of showing the old failure.
    const [opens, setOpens] = useState({ count: open ? 1 : 0, open });
    if (open !== opens.open) setOpens({ count: opens.count + (open ? 1 : 0), open });
    if (!loaded && opens.count === 0) return null;
    return createElement(Dialog, { ...props, key: loaded ? "loaded" : "open-" + opens.count });
  }
  return Object.assign(DeferredDialog, { preload: Dialog.preload });
}

