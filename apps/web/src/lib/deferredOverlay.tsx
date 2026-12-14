import type { ComponentType } from "react";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";

/** For overlays mounted only while open. Dismissing a failed load also closes its owner. */
export function deferredOverlay<P extends object>(
  load: () => Promise<ComponentType<P>>,
  close: (props: P) => void,
) {
  return deferredSurface<P>(load, {
    failed: (props) => <DeferredLoadFailedToast retry={props.retry} onCancel={() => close(props)} />,
  });
}
