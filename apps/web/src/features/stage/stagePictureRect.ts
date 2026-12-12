// Where the stage picture sits inside the stage viewport, for the Glow HUD: the fitted screen box an app or tab picture
// draws ([data-fitted-screen]), a phone's screen ([data-device-screen]), else the frame itself. Followed through viewport resizes, a new frame shape and a picture
// that appears or goes, with the app's shared resize observer; nothing runs between those changes.
import { observeResize } from "../../lib/observeResize";
import type { StageRect } from "./StageGlowHud.tsx";

const PICTURE_SELECTOR = "[data-fitted-screen], [data-device-screen]";
const FRAME_SELECTOR = "[data-live-frame]";

const sameRect = (a: StageRect | null, b: StageRect) =>
  a !== null && a.left === b.left && a.top === b.top && a.width === b.width && a.height === b.height;

/** Calls `onRect` with the picture's box relative to `container` whenever it changes; returns the function that stops. */
export function followStagePictureRect(container: HTMLElement, onRect: (rect: StageRect | null) => void): () => void {
  let target: Element | null = null;
  let stopTarget: (() => void) | null = null;
  let last: StageRect | null = null;
  const measure = () => {
    const next = container.querySelector(PICTURE_SELECTOR) ?? container.querySelector(FRAME_SELECTOR);
    if (next !== target) {
      stopTarget?.();
      stopTarget = null;
      target = next;
      if (target) stopTarget = observeResize(target, measure);
    }
    if (!target) {
      if (last !== null) {
        last = null;
        onRect(null);
      }
      return;
    }
    const outer = container.getBoundingClientRect();
    const inner = target.getBoundingClientRect();
    const rect = { left: inner.left - outer.left, top: inner.top - outer.top, width: inner.width, height: inner.height };
    if (sameRect(last, rect)) return;
    last = rect;
    onRect(rect);
  };
  const stopContainer = observeResize(container, measure);
  const mutations = new MutationObserver(measure);
  mutations.observe(container, { childList: true, subtree: true });
  measure();
  return () => {
    stopContainer();
    stopTarget?.();
    mutations.disconnect();
  };
}
