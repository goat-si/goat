/**
 * A list opened from rows already on the phone can show as soon as it stops moving. LegendList
 * reports onLoad once its first layout and initial end scroll are done, but on Android (and on iOS
 * without automatic insets) rows may still settle from estimated to measured sizes after that. The
 * feed stays hidden until it lands at its end, or until its size and scroll offset hold still for
 * FEED_STEADY_REVEAL_FRAMES frames in a row with the native scroll view at the offset LegendList
 * set. LegendList writes its offset before UIKit or Android moves, so only a native scroll event
 * proves the list is where it says (@legendapp/list react-native.js "state.scroll is
 * optimistic"); without one the feed keeps its timed fallback.
 */
export interface FeedGeometry {
  readonly contentLength: number;
  readonly scrollLength: number;
  /** LegendList's offset (getState().scroll). */
  readonly scroll: number;
  /** The last offset a native scroll event reported for this list, null before one. */
  readonly nativeScroll: number | null;
}

/** As many still frames as LegendList's own end-landing reveal hold waits for. */
export const FEED_STEADY_REVEAL_FRAMES = 3;
/** How far the native offset may be from LegendList's and still count as the same place. */
const NATIVE_OFFSET_TOLERANCE_PX = 2;
/** Past this the feed's 500 ms reveal fallback has fired; stop watching. */
export const MAX_WATCHED_FRAMES = 60;

export function watchFeedSettle(options: {
  /** Runs first on every frame (the feed's own landing check); may stop the watch. */
  readonly onFrame: () => void;
  readonly read: () => FeedGeometry | null;
  readonly onSettled: () => void;
  readonly requestFrame?: (run: () => void) => number;
  readonly cancelFrame?: (frame: number) => void;
}): () => void {
  const requestFrame = options.requestFrame ?? requestAnimationFrame;
  const cancelFrame = options.cancelFrame ?? cancelAnimationFrame;
  let stopped = false;
  let frame: number | null = null;
  let frames = 0;
  let still = 0;
  let previous: FeedGeometry | null = null;
  const stop = () => {
    stopped = true;
    if (frame !== null) cancelFrame(frame);
    frame = null;
  };
  const tick = () => {
    frame = null;
    options.onFrame();
    if (stopped) return;
    const next = options.read();
    const placed =
      next !== null &&
      next.contentLength > 0 &&
      next.scrollLength > 0 &&
      next.nativeScroll !== null &&
      Math.abs(next.nativeScroll - next.scroll) <= NATIVE_OFFSET_TOLERANCE_PX;
    still =
      placed &&
      previous !== null &&
      previous.contentLength === next.contentLength &&
      previous.scrollLength === next.scrollLength &&
      previous.scroll === next.scroll &&
      previous.nativeScroll === next.nativeScroll
        ? still + 1
        : 0;
    previous = placed ? next : null;
    if (still >= FEED_STEADY_REVEAL_FRAMES) {
      stop();
      options.onSettled();
      return;
    }
    frames += 1;
    if (frames < MAX_WATCHED_FRAMES) frame = requestFrame(tick);
  };
  frame = requestFrame(tick);
  return stop;
}
