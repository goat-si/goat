import { useSyncExternalStore } from "react";

interface CaptionOverlay extends EventTarget {
  readonly visible: boolean;
  getTitlebarAreaRect(): DOMRect;
}

function overlay(): CaptionOverlay | undefined {
  return (window.navigator as Navigator & { windowControlsOverlay?: CaptionOverlay }).windowControlsOverlay;
}

function subscribe(listener: () => void) {
  const caption = overlay();
  caption?.addEventListener("geometrychange", listener);
  window.addEventListener("resize", listener);
  return () => {
    caption?.removeEventListener("geometrychange", listener);
    window.removeEventListener("resize", listener);
  };
}

function availableRect() {
  const caption = overlay();
  const rect = caption?.visible ? caption.getTitlebarAreaRect() : undefined;
  return rect && rect.width > 0 ? rect : undefined;
}

// Browser previews draw traffic lights. A macOS shell without the overlay API
// also needs their original space, e.g. when previewing the UI in an older build.
const previewControlsLeft = () => 91;
// In a 44px rail a 28px control has an 8px gutter on both sides.
export const CHROME_EDGE_INSET = 8;

function controlsLeft() {
  const platform = window.goat2Desktop?.platform;
  if (!platform || (platform === "darwin" && !overlay())) return previewControlsLeft();
  return CHROME_EDGE_INSET + (availableRect()?.x ?? 0);
}

function rightInset() {
  if (!window.goat2Desktop) return 0;
  const rect = availableRect();
  return rect ? Math.max(0, window.innerWidth - rect.right) : 0;
}

export function useTitlebarControlsLeft() {
  return useSyncExternalStore(subscribe, controlsLeft, previewControlsLeft);
}

export function useTitlebarRightInset() {
  return useSyncExternalStore(subscribe, rightInset, () => 0);
}
