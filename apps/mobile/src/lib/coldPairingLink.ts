/**
 * Links that open the Pair a machine form sheet (`<scheme>://pair?pen=`, the Pen invite, and `connections/new`),
 * anchored after the scheme like the other link filters in appLinking.ts (Expo Go's `/--/` prefix included).
 */
const PAIRING_SHEET_LINK_PATH = /^[a-z][\w+.-]*:\/*(?:[^/?#]*\/--\/)?(?:pair|connections\/new)\/*(?:[?#]|$)/i;

export function isPairingSheetLink(url: string): boolean {
  return PAIRING_SHEET_LINK_PATH.test(url.trim());
}

export interface ColdLinkDeferral {
  /** React Navigation's `linking.getInitialURL`. */
  readonly getInitialURL: () => Promise<string | null>;
  /** React Navigation's `linking.subscribe`: every later link, plus a held cold link once the navigator is ready. */
  readonly subscribe: (listener: (url: string) => void) => () => void;
  /** The navigation container's `onReady`: delivers a held link if there is one. */
  readonly markReady: () => void;
}

/**
 * Android cold pairing links (#5634). A pairing link that starts the app became the initial navigation state, so the
 * Pair form sheet mounted in the first frame, and Android's native sheet then sat below the screen with only its top
 * edge showing (react-navigation/react-navigation#12911; the documented workaround is to navigate after mount). On
 * Android the launch screen opens first and the link waits until the navigator is ready and a frame has drawn, then
 * goes to React Navigation's own link listener: the path a link takes while the app runs, where the sheet shows
 * correctly. The link is delivered once; a newer pairing link replaces it. iOS and every other link are unchanged.
 */
export function createColdLinkDeferral(options: {
  readonly platform: string;
  /** The live container's readiness (`navigationRef.isReady()`), so a remounted container is waited for again. */
  readonly isNavigationReady: () => boolean;
  readonly readInitialURL: () => Promise<string | null>;
  readonly fallbackURL: () => Promise<string | null>;
  readonly addUrlListener: (listener: (url: string) => void) => () => void;
  /** Runs `run` after the next frame has drawn and the JS thread is idle; returns a cancel. */
  readonly afterFirstFrame: (run: () => void) => () => void;
}): ColdLinkDeferral {
  const defers = (url: string) => options.platform === "android" && isPairingSheetLink(url);
  let held: string | null = null;
  let heldInitialURL: string | null = null;
  let listener: ((url: string) => void) | null = null;
  let cancelDelivery: (() => void) | null = null;

  const cancelPendingDelivery = () => {
    cancelDelivery?.();
    cancelDelivery = null;
  };
  const scheduleDelivery = () => {
    if (held === null || listener === null || cancelDelivery !== null) return;
    if (!options.isNavigationReady()) return;
    cancelDelivery = options.afterFirstFrame(() => {
      cancelDelivery = null;
      const url = held;
      const deliver = listener;
      // A container that went away in the meantime gets the link once its replacement is ready (markReady).
      if (url === null || deliver === null || !options.isNavigationReady()) return;
      held = null;
      deliver(url);
    });
  };

  return {
    async getInitialURL() {
      const url = await options.readInitialURL();
      if (url === null || !defers(url)) return url ?? (await options.fallbackURL());
      // Reading the initial URL again (a remounted container) must not start a second pairing.
      if (heldInitialURL !== url) {
        heldInitialURL = url;
        held = url;
        scheduleDelivery();
      }
      return await options.fallbackURL();
    },
    subscribe(next) {
      listener = next;
      scheduleDelivery();
      const remove = options.addUrlListener((url) => {
        if (defers(url) && !options.isNavigationReady()) {
          // A newer pairing link than the held one, before the navigator can show a sheet: it waits instead.
          held = url;
          return;
        }
        if (defers(url)) {
          held = null;
          cancelPendingDelivery();
        }
        next(url);
      });
      return () => {
        remove();
        if (listener === next) {
          listener = null;
          cancelPendingDelivery();
        }
      };
    },
    markReady() {
      scheduleDelivery();
    },
  };
}

/** `afterFirstFrame` for the app: the next animation frame, then the JS thread's next idle moment. */
export function afterFirstFrameAndIdle(run: () => void): () => void {
  let cancelled = false;
  const go = () => {
    if (!cancelled) run();
  };
  requestAnimationFrame(() => {
    if (cancelled) return;
    if (typeof requestIdleCallback === "function") requestIdleCallback(go, { timeout: 500 });
    else setTimeout(go, 0);
  });
  return () => {
    cancelled = true;
  };
}
