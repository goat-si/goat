import {
  createContext,
  use,
  useEffect,
  useLayoutEffect,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";

type Subscribe = (onChange: () => void) => () => void;

/**
 * How a store subscription behaves while its pane is hidden:
 * - "drop" unsubscribes, so timers stop and lazy atoms stop recomputing; on show it subscribes
 *   again and checks the store once.
 * - "hold" stays subscribed (the atom keeps its state) but tells React nothing; on show it reports
 *   once if anything changed while hidden.
 */
export type PaneGateMode = "drop" | "hold";

/**
 * Whether a pane is on screen, and the means to make store subscriptions follow it without
 * re-rendering. Workspace tab containers keep every visited tab mounted, and on iOS each tab slot
 * renders the same routes, so navigation focus reads true inside a hidden tab: the container that
 * knows which pane is shown provides this instead.
 */
export interface PaneGate {
  readonly isVisible: () => boolean;
  readonly subscribeVisibility: Subscribe;
  /** The same subscription, gated by this pane. Stable for the same `subscribe` and mode. */
  readonly gate: (subscribe: Subscribe, mode?: PaneGateMode) => Subscribe;
}

/** Outside any pane (root overlays, previews, tests) everything is visible and nothing is gated. */
const ALWAYS_VISIBLE: PaneGate = {
  isVisible: () => true,
  subscribeVisibility: () => () => undefined,
  gate: (subscribe) => subscribe,
};

interface GatedSubscription {
  readonly show: () => void;
  readonly hide: () => void;
}

/** One pane's visibility and the subscriptions its components made through it. */
export class Pane implements PaneGate {
  private visible: boolean;
  private readonly subscriptions = new Set<GatedSubscription>();
  private readonly listeners = new Set<() => void>();
  private readonly gated = {
    drop: new WeakMap<Subscribe, Subscribe>(),
    hold: new WeakMap<Subscribe, Subscribe>(),
  };

  constructor(visible: boolean) {
    this.visible = visible;
  }

  readonly isVisible = () => this.visible;

  readonly subscribeVisibility = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly gate = (subscribe: Subscribe, mode: PaneGateMode = "drop"): Subscribe => {
    const cache = this.gated[mode];
    let gated = cache.get(subscribe);
    if (gated === undefined) {
      gated = mode === "drop" ? this.dropWhileHidden(subscribe) : this.holdWhileHidden(subscribe);
      cache.set(subscribe, gated);
    }
    return gated;
  };

  /** Hides or shows the pane. Showing reports to each subscription that may have missed a change. */
  setVisible(next: boolean): void {
    if (next === this.visible) return;
    this.visible = next;
    // A subscriber that throws must not keep the others stale: run them all, then raise the first error.
    let failure: { readonly error: unknown } | undefined;
    for (const subscription of Array.from(this.subscriptions)) {
      if (this.visible !== next) break;
      // An earlier subscriber's update can unmount a later one; never revive a removed subscription.
      if (!this.subscriptions.has(subscription)) continue;
      try {
        if (next) subscription.show();
        else subscription.hide();
      } catch (error) {
        failure ??= { error };
      }
    }
    for (const listener of Array.from(this.listeners)) listener();
    if (failure !== undefined) throw failure.error;
  }

  private dropWhileHidden(subscribe: Subscribe): Subscribe {
    return (onChange) => {
      let stop = this.visible ? subscribe(onChange) : undefined;
      const subscription: GatedSubscription = {
        show: () => {
          stop ??= subscribe(onChange);
          onChange();
        },
        hide: () => {
          stop?.();
          stop = undefined;
        },
      };
      this.subscriptions.add(subscription);
      return () => {
        this.subscriptions.delete(subscription);
        stop?.();
        stop = undefined;
      };
    };
  }

  private holdWhileHidden(subscribe: Subscribe): Subscribe {
    return (onChange) => {
      let missed = false;
      const stop = subscribe(() => {
        if (this.visible) onChange();
        else missed = true;
      });
      const subscription: GatedSubscription = {
        show: () => {
          if (!missed) return;
          missed = false;
          onChange();
        },
        hide: () => undefined,
      };
      this.subscriptions.add(subscription);
      return () => {
        this.subscriptions.delete(subscription);
        stop();
      };
    };
  }
}

const PaneGateContext = createContext<PaneGate>(ALWAYS_VISIBLE);

/** The enclosing pane's gate, for wrapping store subscriptions (`usePaneGate().gate(subscribe)`). */
export function usePaneGate(): PaneGate {
  return use(PaneGateContext);
}

/**
 * True unless an enclosing pane container reports this pane hidden. A component that reads it
 * re-renders when the pane hides or shows; store reads should gate their subscription instead.
 */
export function usePaneVisible(): boolean {
  const pane = use(PaneGateContext);
  return useSyncExternalStore(pane.subscribeVisibility, pane.isVisible, pane.isVisible);
}

/**
 * Marks a retained subtree shown or hidden. A pane nested in a hidden pane is hidden too. It hides
 * in the commit that hides it and shows in the passive effects of the commit that shows it, so the
 * switch commit itself is not held up and the returning pane then renders what changed while
 * hidden, once.
 */
export function PaneVisibilityProvider(props: {
  readonly visible: boolean;
  readonly children: ReactNode;
}) {
  const shown = usePaneVisible() && props.visible;
  const [pane] = useState(() => new Pane(shown));
  // oxlint-disable-next-line goat/react-effect-budget -- stops the pane's clocks and store updates in the commit that hides it
  useLayoutEffect(() => {
    if (!shown) pane.setVisible(false);
  }, [pane, shown]);
  // oxlint-disable-next-line goat/react-effect-budget -- resumes them after the returning pane's commit, with one catch-up read
  useEffect(() => {
    if (shown) pane.setVisible(true);
  }, [pane, shown]);
  return <PaneGateContext value={pane}>{props.children}</PaneGateContext>;
}
