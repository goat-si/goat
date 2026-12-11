// The phone's direct-versus-relay re-race after a network change (Part 8 TS-4). The path's signature joins expo-network's
// connection type, the native path monitor's summary (iOS NWPathMonitor, Android network callbacks with VPN networks)
// and whether this phone holds a Tailscale address. It is read again on every native event, every expo-network event
// and every return to the foreground (a VPN toggled while the app was away may send no event). @goat2/client's
// createDirectReRace debounces it, runs one at a time and keeps to its budget. A run forgets the relay winners and the
// resolved MagicDNS names (every later dial gives direct candidates their head start) and then sends the wakeup a
// connection-type change sends. It never closes a live session.
import { createDirectReRace, type DirectReRaceTimers } from "@goat2/client";

type Subscription = { remove(): void };

/**
 * How long a run waits for forgetRelayWinners before it sends the wakeup anyway. The forget itself is
 * in memory, but it is a GoatPen native call: it waits behind whatever holds that module's serial queue
 * (a dead tunnel's WebSocket close took seconds), and a call that never answered ended every later re-race.
 */
export const FORGET_RELAY_WINNERS_WAIT_MS = 3_000;

/**
 * How long a path read (expo-network's state, localTailnet, networkPathSummary) may take before the last value it
 * answered stands in for it. They are native calls on shared serial queues too; the path the native monitor reports
 * in its event still counts at once.
 */
export const PATH_READ_WAIT_MS = 3_000;

export interface MobileDirectReRaceDeps {
  readonly pen: {
    addNetworkPathListener(listener: (event: { summary: string; satisfied: boolean }) => void): Subscription;
    networkPathSummary(): Promise<string | null>;
    localTailnet(): Promise<boolean | null>;
    forgetRelayWinners(): Promise<void>;
  };
  readonly network: {
    current(): Promise<{ readonly type: string; readonly isConnected: boolean | null | undefined }>;
    listen(listener: (state: { readonly type: string; readonly isConnected: boolean | null | undefined }) => void): Subscription;
  };
  /** Calls listener when the app returns to the foreground. */
  readonly onForeground: (listener: () => void) => Subscription;
  /** The existing network-change work: backoff reset, tunnel retire, the network-changed wakeup. */
  readonly onRun: () => void;
  readonly timers: DirectReRaceTimers;
  readonly now: () => number;
}

export interface MobileDirectReRace {
  /**
   * The connection type changed, or the phone came back from offline: run now, without the debounce, folding the
   * debounced run the same change armed. The run still forgets the relay winners before it sends the wakeup.
   */
  urgent(): void;
  dispose(): void;
}

export function startMobileDirectReRace(deps: MobileDirectReRaceDeps): MobileDirectReRace {
  let disposed = false;
  let nativeSummary: string | null = null;
  let nativeSatisfied: boolean | null = null;
  let lastNetwork: { readonly type: string; readonly isConnected: boolean | null | undefined } | null = null;
  let lastTailnet: boolean | null = null;
  let lastSummary: string | null = null;
  let seq = 0;
  /** An urgent change waits for the latest path read: whichever read answers last carries it (only the latest counts). */
  let urgentPending = false;
  const race = createDirectReRace({
    timers: deps.timers,
    now: deps.now,
    run: async (_signature, signal) => {
      if (signal.aborted) return;
      await within(deps, () => deps.pen.forgetRelayWinners(), FORGET_RELAY_WINNERS_WAIT_MS, undefined);
      if (signal.aborted) return;
      deps.onRun();
    },
  });
  const refresh = () => {
    if (disposed) return;
    const mine = ++seq;
    void (async () => {
      const [networkRead, tailnetRead, summaryRead] = await Promise.all([
        within(deps, () => deps.network.current(), PATH_READ_WAIT_MS, timedOut),
        within(deps, () => deps.pen.localTailnet(), PATH_READ_WAIT_MS, timedOut),
        nativeSummary === null
          ? within(deps, () => deps.pen.networkPathSummary(), PATH_READ_WAIT_MS, timedOut)
          : Promise.resolve(nativeSummary),
      ]);
      // Only the latest read counts: an older one answering late must not stand for the current path.
      if (disposed || mine !== seq) return;
      // A read that timed out keeps the last answer; only the latest refresh records new ones.
      const networkFresh = networkRead !== timedOut;
      const network = networkFresh ? (lastNetwork = networkRead) : lastNetwork;
      const tailnet = tailnetRead !== timedOut ? (lastTailnet = tailnetRead) : lastTailnet;
      const summary = summaryRead !== timedOut ? (lastSummary = summaryRead) : lastSummary;
      // A stale network answer must not outvote the native monitor's newer event about connectivity.
      const connected = networkFresh || nativeSatisfied === null ? network?.isConnected : nativeSatisfied;
      const offline = connected === false || nativeSatisfied === false;
      const signature = [network?.type ?? "unknown", String(connected ?? "unknown"), summary ?? "", `tailnet:${String(tailnet)}`].join("|");
      const urgent = urgentPending;
      urgentPending = false;
      race.observe(signature, { offline, urgent });
    })();
  };
  const subscriptions: Subscription[] = [];
  try {
    subscriptions.push(
      deps.pen.addNetworkPathListener((event) => {
        nativeSummary = event.summary;
        nativeSatisfied = event.satisfied;
        refresh();
      }),
    );
  } catch {
    // A native build without the monitor: expo-network and the foreground still cover type and Tailscale changes.
  }
  subscriptions.push(deps.network.listen(() => refresh()));
  subscriptions.push(deps.onForeground(() => refresh()));
  refresh();
  return {
    urgent() {
      if (disposed) return;
      urgentPending = true;
      refresh();
    },
    dispose() {
      disposed = true;
      race.dispose();
      for (const subscription of subscriptions.splice(0)) subscription.remove();
    },
  };
}

const timedOut: unique symbol = Symbol("timed out");

/**
 * The call's answer, or null when it fails, or onTimeout when it has not answered within ms. A native call queued
 * behind a blocked queue may never answer; nothing here waits for it past the bound.
 */
function within<T, D>(
  deps: Pick<MobileDirectReRaceDeps, "timers">,
  call: () => Promise<T>,
  ms: number,
  onTimeout: D,
): Promise<T | D | null> {
  return new Promise((resolve) => {
    const timer = deps.timers.setTimeout(() => resolve(onTimeout), ms);
    const settle = (value: T | null) => {
      deps.timers.clearTimeout(timer);
      resolve(value);
    };
    try {
      call().then(settle, () => settle(null));
    } catch {
      settle(null);
    }
  });
}
