import "./motion.css";
import {
  MOTION_TOKENS,
  createIdleMotionGovernor,
  type IdleMotionSnapshot,
  type MotionTimerScheduler,
} from "@goat2/client/motion";

const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";
const ACTIVITY_EVENTS = ["pointerdown", "keydown", "wheel", "focusin"] as const;

export interface MotionController {
  readonly markActivity: () => void;
  readonly getSnapshot: () => IdleMotionSnapshot;
  readonly subscribe: (listener: () => void) => () => void;
  readonly dispose: () => void;
}

export interface MotionControllerOptions {
  readonly doc?: Document;
  readonly win?: Window;
  readonly scheduler?: MotionTimerScheduler;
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

function defaultScheduler(win: Window): MotionTimerScheduler {
  return {
    now: () => win.performance?.now() ?? 0,
    setTimeout: (callback, delayMs) => win.setTimeout(callback, delayMs),
    clearTimeout: (handle) => {
      if (typeof handle === "number") win.clearTimeout(handle);
    },
  };
}

function syncAmbientAnimationPhase(doc: Document): void {
  if (typeof doc.getAnimations !== "function") return;
  const animations = doc.getAnimations();
  for (const animation of animations) {
    if (
      typeof CSSAnimation !== "undefined" &&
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
 * Coordinates the 20s idle animation freeze (`html[data-motion-rest="true"]`), reduced-motion
 * tracking (OS media query + `html[data-reduced-motion="true"]`), page visibility gating, and
 * single-rAF phase alignment for infinite CSS animations.
 */
export function createMotionController(options: MotionControllerOptions = {}): MotionController {
  const doc = options.doc ?? (typeof document === "undefined" ? undefined : document);
  const win = options.win ?? (typeof window === "undefined" ? undefined : window);
  const scheduler =
    options.scheduler ??
    (win
      ? defaultScheduler(win)
      : {
          now: () => 0,
          setTimeout: () => 0,
          clearTimeout: () => undefined,
        });

  const governor = createIdleMotionGovernor({
    scheduler,
    idleFreezeMs: options.idleFreezeMs ?? MOTION_TOKENS.governance.idleFreezeMs,
    pageVisible: doc ? doc.visibilityState !== "hidden" : true,
    reducedMotion: isDocumentReducedMotion(doc, win),
  });

  const applyRestAttribute = () => {
    const root = doc?.documentElement;
    if (!root) return;
    if (governor.getSnapshot().resting) {
      root.setAttribute("data-motion-rest", "true");
    } else {
      root.removeAttribute("data-motion-rest");
    }
  };

  applyRestAttribute();
  const unsubGovernor = governor.subscribe(applyRestAttribute);

  const mediaQuery =
    win && typeof win.matchMedia === "function" ? win.matchMedia(REDUCED_MOTION_QUERY) : null;
  const syncReducedMotion = () => {
    governor.setReducedMotion(isDocumentReducedMotion(doc, win));
  };
  mediaQuery?.addEventListener("change", syncReducedMotion);

  const onVisibilityChange = () => {
    if (!doc) return;
    governor.setPageVisible(doc.visibilityState !== "hidden");
    if (doc.visibilityState !== "hidden") {
      governor.markActivity();
    }
  };
  doc?.addEventListener("visibilitychange", onVisibilityChange);

  const onActivity = () => {
    governor.markActivity();
  };
  if (win) {
    for (const eventName of ACTIVITY_EVENTS) {
      win.addEventListener(eventName, onActivity, { passive: true, capture: true });
    }
  }

  let phaseFrameId: number | null = null;
  const onAnimationStart = (event: AnimationEvent) => {
    if (event.animationName === "goat-word-reveal") return;
    if (!doc || !win || phaseFrameId !== null || governor.getSnapshot().paused) return;
    phaseFrameId = win.requestAnimationFrame(() => {
      phaseFrameId = null;
      if (!governor.getSnapshot().paused) {
        syncAmbientAnimationPhase(doc);
      }
    });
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
    markActivity: () => governor.markActivity(),
    getSnapshot: () => governor.getSnapshot(),
    subscribe: (listener) => governor.subscribe(listener),
    dispose: () => {
      unsubGovernor();
      mediaQuery?.removeEventListener("change", syncReducedMotion);
      doc?.removeEventListener("visibilitychange", onVisibilityChange);
      doc?.removeEventListener("animationstart", onAnimationStart, true);
      if (win) {
        for (const eventName of ACTIVITY_EVENTS) {
          win.removeEventListener(eventName, onActivity, true);
        }
        if (phaseFrameId !== null) {
          win.cancelAnimationFrame(phaseFrameId);
          phaseFrameId = null;
        }
      }
      attrObserver?.disconnect();
      attrObserver = null;
      doc?.documentElement?.removeAttribute("data-motion-rest");
      governor.dispose();
    },
  };
}

let activeController: MotionController | null = null;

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
