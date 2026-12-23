import "./motion.css";
import {
  MOTION_TOKENS,
  createMotionClock,
  type IdleMotionSnapshot,
  type MotionClock,
  type MotionFrameScheduler,
  type MotionTimerScheduler,
} from "@goat2/motion";
import { windowInUse } from "./motionRest.ts";

const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";
const ACTIVITY_EVENTS = ["pointerdown", "keydown", "wheel", "focusin", "focus"] as const;
/** The streamed word fade: one-shot and by far the most frequent animationstart, so it skips the style read. */
const WORD_REVEAL_ANIMATION = "goat-word-reveal";
/** Elements whose started loops one frame aligns one by one; past this a single document scan is cheaper. */
const MAX_PHASE_SYNC_TARGETS = 32;

export interface MotionController {
  readonly clock: MotionClock;
  readonly markActivity: () => void;
  /** Something changed on screen: puts off the rest, unless another window has the focus. */
  readonly markDelta: () => void;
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

/** Puts each running infinite CSS animation of `source` on the clock's startTime 0, so ambient loops share one phase. */
function syncAmbientAnimationPhase(source: Pick<Document, "getAnimations"> | Element): void {
  if (typeof source.getAnimations !== "function" || typeof CSSAnimation === "undefined") return;
  for (const animation of source.getAnimations()) {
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

/** The event's element, checked by node type so an element of another window (an iframe document) counts too. */
function eventElement(event: Event): Element | null {
  const target = event.target as Node | null;
  return target !== null && target.nodeType === 1 ? (target as Element) : null;
}

/**
 * Whether the animation that just started loops forever (a spinner, a pulsing status dot). Reads the computed
 * animation-name and animation-iteration-count lists of the element (or its pseudo-element), which the browser has
 * just resolved to start the animation.
 */
function isInfiniteAnimation(event: AnimationEvent, win: Window | undefined): boolean {
  const target = eventElement(event);
  if (!win || typeof win.getComputedStyle !== "function" || target === null) return false;
  const style = win.getComputedStyle(target, event.pseudoElement || null);
  const names = style.animationName.split(",").map((name) => name.trim());
  const counts = style.animationIterationCount.split(",").map((count) => count.trim());
  const index = names.indexOf(event.animationName);
  if (index < 0 || counts.length === 0) return false;
  // CSS repeats a shorter iteration-count list to the length of animation-name.
  return counts[index % counts.length] === "infinite";
}

/**
 * Binds the shared @goat2/motion clock to the document: the 20s rest (html[data-motion-rest="true"] pauses every
 * ambient animation) counts from the last motion delta (a one-shot animation starting, streamed markdown arriving
 * through markMotionDelta) or user input. An infinite loop starting (a running bot's spinner or status dot mounting)
 * is no delta: it would keep the page awake for as long as the bot runs. Nor is anything a delta while another window
 * has the focus: an answer streaming in the background would keep every loop drawing for as long as it runs.
 * reduced motion (OS media query + html[data-reduced-motion="true"]) and page visibility pause it, and phase alignment
 * of infinite CSS animations runs as one task in the clock's shared frame: it reads only the elements whose loops
 * started since the last frame, and the whole document once when motion resumes after a rest or a hidden page. A
 * resting, hidden or reduced-motion document asks for no display frames.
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

  // Loop elements to align in the next shared frame; a document scan replaces them when there are too many or motion
  // has just resumed (loops paused by the rest or a hidden page resume off phase and fire no animationstart).
  const phaseTargets = new Set<Element>();
  let phaseScanDocument = false;
  const syncPhase = () => {
    const scanDocument = phaseScanDocument;
    const targets = [...phaseTargets];
    phaseTargets.clear();
    phaseScanDocument = false;
    if (!doc || clock.getSnapshot().paused) return;
    if (scanDocument) {
      syncAmbientAnimationPhase(doc);
      return;
    }
    for (const target of targets) {
      if (target.isConnected) syncAmbientAnimationPhase(target);
    }
  };

  let wasPaused = clock.getSnapshot().paused;
  const onClockState = () => {
    applyRestAttribute();
    const paused = clock.getSnapshot().paused;
    if (wasPaused && !paused) {
      phaseScanDocument = true;
      phaseTargets.clear();
      clock.schedule(syncPhase);
    }
    wasPaused = paused;
  };

  applyRestAttribute();
  const unsubClock = clock.subscribeState(onClockState);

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

  const markDelta = () => {
    if (!doc || windowInUse(doc)) clock.markDelta();
  };

  const onAnimationStart = (event: AnimationEvent) => {
    if (event.animationName === WORD_REVEAL_ANIMATION || !isInfiniteAnimation(event, win)) {
      // One-shot motion (a word fading in, a dialog opening) is a delta: ambient motion stays awake 20s past it.
      markDelta();
      return;
    }
    // A loop keeps its own phase while at rest; the wake after the rest aligns it with a document scan.
    if (clock.getSnapshot().paused) return;
    if (!phaseScanDocument) {
      const target = eventElement(event);
      if (phaseTargets.size < MAX_PHASE_SYNC_TARGETS && target !== null && !event.pseudoElement) {
        phaseTargets.add(target);
      } else {
        phaseScanDocument = true;
        phaseTargets.clear();
      }
    }
    clock.schedule(syncPhase);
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
    markDelta,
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
  activeController?.markDelta();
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
