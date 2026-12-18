import "./motion.css";
import {
  MOTION_TOKENS,
  createMotionClock,
  type IdleMotionSnapshot,
  type MotionClock,
  type MotionFrameScheduler,
  type MotionTimerScheduler,
} from "@goat2/motion";

const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";
const ACTIVITY_EVENTS = ["pointerdown", "keydown", "wheel", "focusin"] as const;

export interface MotionController {
  readonly clock: MotionClock;
  readonly markActivity: () => void;
  readonly getSnapshot: () => IdleMotionSnapshot;
  readonly subscribe: (listener: () => void) => () => void;
  readonly dispose: () => void;
}

export interface MotionControllerOptions {
  readonly doc?: Document;
  readonly win?: Window;
  /** Timers, plus a frame source when it has one (else the window's requestAnimationFrame). */
  readonly scheduler?: MotionTimerScheduler | MotionFrameScheduler;
  readonly idleFreezeMs?: number;
}

export function isDocumentReducedMotion(
  doc: Document | undefined = typeof document === "undefined" ? undefined : document,
  win: Window | undefined = typeof window === "undefined" ? undefined : window,
): boolean {
  if (doc?.documentElement?.getAttribute("data-reduced-motion") === "true") {
    return true;
  }
  if (win && typeof win.matchMedia === "function") {
    return win.matchMedia(REDUCED_MOTION_QUERY).matches;
  }
  return false;
}

function hasFrames(scheduler: MotionTimerScheduler | MotionFrameScheduler): scheduler is MotionFrameScheduler {
  return "requestFrame" in scheduler && "cancelFrame" in scheduler;
}

/** The injected timers (tests), else the window's; display frames from the injected scheduler or requestAnimationFrame. */
function frameScheduler(
  win: Window | undefined,
  timers: MotionTimerScheduler | MotionFrameScheduler | undefined,
): MotionFrameScheduler {
  const base: MotionTimerScheduler | MotionFrameScheduler =
    timers ??
    (win
      ? {
          now: () => win.performance?.now() ?? 0,
          setTimeout: (callback, delayMs) => win.setTimeout(callback, delayMs),
          clearTimeout: (handle) => {
            if (typeof handle === "number") win.clearTimeout(handle);
          },
        }
      : { now: () => 0, setTimeout: () => 0, clearTimeout: () => undefined });
  if (hasFrames(base)) return base;
  return {
    ...base,
    requestFrame: (callback) => (win ? win.requestAnimationFrame(callback) : 0),
    cancelFrame: (handle) => {
      if (win && typeof handle === "number") win.cancelAnimationFrame(handle);
    },
  };
}

/** Puts every running infinite CSS animation on the clock's startTime 0, so ambient loops share one phase. */
function syncAmbientAnimationPhase(doc: Document): void {
  if (typeof doc.getAnimations !== "function" || typeof CSSAnimation === "undefined") return;
  for (const animation of doc.getAnimations()) {
    if (
      animation instanceof CSSAnimation &&
      animation.effect?.getTiming().iterations === Infinity &&
      animation.playState === "running" &&
      animation.startTime !== 0
    ) {
      animation.startTime = 0;
    }
  }
}

/**
 * Binds the shared @goat2/motion clock to the document: the 20s rest (html[data-motion-rest="true"] pauses every
 * ambient animation) counts from the last motion delta (an animation starting, streamed markdown arriving through
 * markMotionDelta) or user input,
 * reduced motion (OS media query + html[data-reduced-motion="true"]) and page visibility pause it, and phase alignment
 * of infinite CSS animations runs as one task in the clock's shared frame. A resting, hidden or reduced-motion
 * document asks for no display frames.
 */
export function createMotionController(options: MotionControllerOptions = {}): MotionController {
  const doc = options.doc ?? (typeof document === "undefined" ? undefined : document);
  const win = options.win ?? (typeof window === "undefined" ? undefined : window);
  const clock = createMotionClock({
    scheduler: frameScheduler(win, options.scheduler),
    idleFreezeMs: options.idleFreezeMs ?? MOTION_TOKENS.governance.idleFreezeMs,
    pageVisible: doc ? doc.visibilityState !== "hidden" : true,
    reducedMotion: isDocumentReducedMotion(doc, win),
  });

  const applyRestAttribute = () => {
    const root = doc?.documentElement;
    if (!root) return;
    const snapshot = clock.getSnapshot();
    if (snapshot.resting || !snapshot.pageVisible) {
      root.setAttribute("data-motion-rest", "true");
    } else {
      root.removeAttribute("data-motion-rest");
    }
  };

  applyRestAttribute();
  const unsubClock = clock.subscribeState(applyRestAttribute);

  const mediaQuery =
    win && typeof win.matchMedia === "function" ? win.matchMedia(REDUCED_MOTION_QUERY) : null;
  const syncReducedMotion = () => {
    clock.setReducedMotion(isDocumentReducedMotion(doc, win));
  };
  mediaQuery?.addEventListener("change", syncReducedMotion);

  const onVisibilityChange = () => {
    if (!doc) return;
    clock.setPageVisible(doc.visibilityState !== "hidden");
    if (doc.visibilityState !== "hidden") clock.markActivity();
  };
  doc?.addEventListener("visibilitychange", onVisibilityChange);

  const onActivity = () => {
    clock.markActivity();
  };
  if (win) {
    for (const eventName of ACTIVITY_EVENTS) {
      win.addEventListener(eventName, onActivity, { passive: true, capture: true });
    }
  }

  const syncPhase = () => {
    if (doc && !clock.getSnapshot().paused) syncAmbientAnimationPhase(doc);
  };
  const onAnimationStart = (event: AnimationEvent) => {
    clock.markDelta();
    // Word fades are one-shot; only infinite ambient loops need a shared phase.
    if (event.animationName !== "goat-word-reveal") clock.schedule(syncPhase);
  };
  doc?.addEventListener("animationstart", onAnimationStart, true);

  let attrObserver: MutationObserver | null = null;
  if (doc?.documentElement && typeof MutationObserver !== "undefined") {
    attrObserver = new MutationObserver(syncReducedMotion);
    attrObserver.observe(doc.documentElement, {
      attributes: true,
      attributeFilter: ["data-reduced-motion"],
    });
  }

  return {
    clock,
    markActivity: () => clock.markActivity(),
    getSnapshot: () => clock.getSnapshot(),
    subscribe: (listener) => clock.subscribeState(listener),
    dispose: () => {
      unsubClock();
      mediaQuery?.removeEventListener("change", syncReducedMotion);
      doc?.removeEventListener("visibilitychange", onVisibilityChange);
      doc?.removeEventListener("animationstart", onAnimationStart, true);
      if (win) {
        for (const eventName of ACTIVITY_EVENTS) {
          win.removeEventListener(eventName, onActivity, true);
        }
      }
      attrObserver?.disconnect();
      attrObserver = null;
      doc?.documentElement?.removeAttribute("data-motion-rest");
      clock.dispose();
    },
  };
}

let activeController: MotionController | null = null;

/** Streamed content changed on screen (a markdown tail grew): keeps ambient motion awake like an animation starting. */
export function markMotionDelta(): void {
  activeController?.clock.markDelta();
}

/** Installs the document-level motion controller once at app bootstrap. */
export function installMotionController(): () => void {
  if (typeof document === "undefined" || typeof window === "undefined") {
    return () => undefined;
  }
  if (activeController === null) {
    activeController = createMotionController({ doc: document, win: window });
  }
  const installed = activeController;
  return () => {
    if (activeController === installed) {
      installed.dispose();
      activeController = null;
    }
  };
}
