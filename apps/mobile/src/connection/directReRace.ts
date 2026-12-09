// The phone's direct-versus-relay re-race after a network change (Part 8 TS-4). The path's signature joins expo-network's
// connection type, the native path monitor's summary (iOS NWPathMonitor, Android network callbacks with VPN networks)
// and whether this phone holds a Tailscale address. It is read again on every native event, every expo-network event
// and every return to the foreground (a VPN toggled while the app was away may send no event). @goat2/client's
// createDirectReRace debounces it, runs one at a time and keeps to its budget. A run forgets the relay winners and the
// resolved MagicDNS names (every later dial gives direct candidates their head start) and then sends the wakeup a
// connection-type change sends. It never closes a live session.
import { createDirectReRace, type DirectReRaceTimers } from "@goat2/client";

type Subscription = { remove(): void };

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

export function startMobileDirectReRace(deps: MobileDirectReRaceDeps): { dispose(): void } {
  let disposed = false;
  let nativeSummary: string | null = null;
  let nativeSatisfied: boolean | null = null;
  let seq = 0;
  const race = createDirectReRace({
    timers: deps.timers,
    now: deps.now,
    run: async (_signature, signal) => {
      if (signal.aborted) return;
      await deps.pen.forgetRelayWinners().catch(() => undefined);
      if (signal.aborted) return;
      deps.onRun();
    },
  });
  const refresh = () => {
    if (disposed) return;
    const mine = ++seq;
    void (async () => {
      const [network, tailnet, summary] = await Promise.all([
        deps.network.current().catch(() => null),
        deps.pen.localTailnet().catch(() => null),
        nativeSummary === null ? deps.pen.networkPathSummary().catch(() => null) : Promise.resolve(nativeSummary),
      ]);
      // Only the latest read counts: an older one answering late must not stand for the current path.
      if (disposed || mine !== seq) return;
      const offline = network?.isConnected === false || nativeSatisfied === false;
      const signature = [network?.type ?? "unknown", String(network?.isConnected ?? "unknown"), summary ?? "", `tailnet:${String(tailnet)}`].join("|");
      race.observe(signature, { offline });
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
    dispose() {
      disposed = true;
      race.dispose();
      for (const subscription of subscriptions.splice(0)) subscription.remove();
    },
  };
}
