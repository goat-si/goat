// Auto-scroll that yields (Live transcript): follow the end while the person is at the end, stop the moment they
// scroll away, and come back only when they ask or return. One write per content resize while
// following; nothing moves the viewport otherwise.
import { observeResize } from "../lib/observeResize.ts";

export const STICK_THRESHOLD_PX = 24;
export const RETURN_ON_SPEECH_IDLE_MS = 3_000;
const OWN_ACTION_MS = 400;
const MAX_SMOOTH_FRAMES = 40;

/** Whether a scroll position counts as "at the end". */
export function isAtEnd(scrollTop: number, clientHeight: number, scrollHeight: number): boolean {
  return scrollHeight - clientHeight - scrollTop <= STICK_THRESHOLD_PX;
}

export interface StickToBottom {
  readonly following: boolean;
  /** Pins to the end and follows again. */
  jumpToLatest(smooth: boolean): void;
  /** The person started a new utterance: follow again unless they touched the scroller in the last 3 s. */
  notifySpeechStart(nowMs: number): void;
  destroy(): void;
}

export function createStickToBottom(
  scroller: HTMLElement,
  content: HTMLElement,
  onChange: (state: { readonly following: boolean; readonly missed: boolean }) => void,
): StickToBottom {
  let following = true;
  let missed = false;
  let programmatic = false;
  let lastTouchMs = 0;
  let lastHeight = content.scrollHeight;
  let clearFlag: number | null = null;

  const emit = () => onChange({ following, missed });
  const pin = (smooth: boolean) => {
    programmatic = true;
    if (smooth && typeof scroller.scrollTo === "function") {
      scroller.scrollTo({ top: scroller.scrollHeight, behavior: "smooth" });
    } else {
      scroller.scrollTop = scroller.scrollHeight;
    }
    if (clearFlag !== null) cancelAnimationFrame(clearFlag);
    // A smooth pin fires scroll events for a few frames; they must not read as the person scrolling. The wait
    // is bounded, and any input of the person ends it at once (onAction).
    let frames = 0;
    const release = () => {
      clearFlag = null;
      frames += 1;
      if (smooth && programmatic && frames < MAX_SMOOTH_FRAMES && !isAtEnd(scroller.scrollTop, scroller.clientHeight, scroller.scrollHeight) && following) {
        clearFlag = requestAnimationFrame(release);
        return;
      }
      programmatic = false;
    };
    clearFlag = requestAnimationFrame(release);
  };

  const onScroll = () => {
    if (programmatic) return;
    lastTouchMs = performance.now();
    const atEnd = isAtEnd(scroller.scrollTop, scroller.clientHeight, scroller.scrollHeight);
    if (atEnd === following && !(atEnd && missed)) return;
    following = atEnd;
    if (atEnd) missed = false;
    emit();
  };
  scroller.addEventListener("scroll", onScroll, { passive: true });
  // Growth the person caused (opening a card) is theirs to look at: it never yanks the viewport to the end.
  let lastActionMs = Number.NEGATIVE_INFINITY;
  const onAction = () => {
    lastActionMs = performance.now();
    // The person took over: a smooth pin still on its way no longer hides their scrolling.
    programmatic = false;
  };
  scroller.addEventListener("pointerdown", onAction, { passive: true });
  scroller.addEventListener("keydown", onAction, { passive: true });
  scroller.addEventListener("wheel", onAction, { passive: true });
  scroller.addEventListener("touchstart", onAction, { passive: true });

  const stopObserving = observeResize(content, () => {
    const height = content.scrollHeight;
    const grew = height > lastHeight;
    lastHeight = height;
    if (following && performance.now() - lastActionMs < OWN_ACTION_MS) {
      if (!isAtEnd(scroller.scrollTop, scroller.clientHeight, scroller.scrollHeight)) {
        following = false;
        emit();
      }
    } else if (following) {
      pin(false);
    } else if (grew && !missed) {
      missed = true;
      emit();
    }
  });
  pin(false);

  return {
    get following() {
      return following;
    },
    jumpToLatest(smooth) {
      following = true;
      missed = false;
      pin(smooth);
      emit();
    },
    notifySpeechStart(nowMs) {
      if (following || nowMs - lastTouchMs < RETURN_ON_SPEECH_IDLE_MS) return;
      following = true;
      missed = false;
      pin(false);
      emit();
    },
    destroy() {
      scroller.removeEventListener("scroll", onScroll);
    scroller.removeEventListener("pointerdown", onAction);
    scroller.removeEventListener("keydown", onAction);
    scroller.removeEventListener("wheel", onAction);
    scroller.removeEventListener("touchstart", onAction);
      stopObserving();
      if (clearFlag !== null) cancelAnimationFrame(clearFlag);
    },
  };
}
