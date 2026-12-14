// The phone's direct-versus-relay re-race after a network change (Part 8 TS-4). The path's signature joins expo-network's
// connection type, the canonicalized native path monitor's summary (iOS NWPathMonitor, Android network callbacks with VPN
// networks) and whether this phone holds a Tailscale address. It is read again on every native event, every expo-network
// event and every return to the foreground (a VPN toggled while the app was away may send no event). @goat2/client's
// createDirectReRace debounces it, runs one at a time and keeps to its budget. A run forgets the relay winners and the
// resolved MagicDNS names (every later dial gives direct candidates their head start) and then sends the wakeup a
// connection-type change sends. It never closes a live session.
import { createDirectReRace, DIRECT_RE_RACE_DEBOUNCE_MS, type DirectReRace, type DirectReRaceTimers } from "@goat2/client";
import {
  canonicalizeNetworkPathSummary,
  extractPhysicalTransportSummary,
  hasOverlayInterfaceInSummary,
} from "./app-state-wakeups";

type Subscription = { remove(): void };

export interface MobileDirectReRaceNetworkState {
  readonly type: string;
  readonly isConnected: boolean | null | undefined;
}

export interface MobileDirectReRaceRunInfo {
  /**
   * True when the physical transport changed, the device came back from offline, or a VPN/Tailscale
   * overlay disconnected (pooled HTTP/relay tunnels may be dead and must be retired).
   * False only for additive Tailscale (`tailnet: false -> true`) on the same healthy online physical transport.
   */
  readonly transportChanged: boolean;
}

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

/**
 * Minimum spacing between immediate (un-debounced) urgent re-races. Clean transitions wake at once (0 ms);
 * rapid Wi-Fi <-> cellular flaps inside this cooldown fold into createDirectReRace's debounce and 3/60 s budget.
 */
export const URGENT_RE_RACE_COOLDOWN_MS = 10_000;

/** Maximum urgent (immediate) re-races permitted within URGENT_RE_RACE_WINDOW_MS before falling back to debounce + budget. */
export const MAX_URGENT_RE_RACES_PER_WINDOW = 2;
export const URGENT_RE_RACE_WINDOW_MS = 60_000;

export interface MobileDirectReRaceDeps {
  readonly pen: {
    addNetworkPathListener(listener: (event: { summary: string; satisfied: boolean }) => void): Subscription;
    networkPathSummary(): Promise<string | null>;
    localTailnet(): Promise<boolean | null>;
    forgetRelayWinners(): Promise<void>;
  };
  readonly network: {
    current(): Promise<MobileDirectReRaceNetworkState>;
    listen(listener: (state: MobileDirectReRaceNetworkState) => void): Subscription;
  };
  /** Calls listener when the app returns to the foreground. */
  readonly onForeground: (listener: () => void) => Subscription;
  /** The existing network-change work: backoff reset, tunnel retire (when transportChanged), the network-changed wakeup. */
  readonly onRun: (info?: MobileDirectReRaceRunInfo) => void;
  /** Optional predicate; while true, network/path changes are recorded in memory with zero native IPC or wakeups. */
  readonly isBackground?: () => boolean;
  /** Optional initial live network state already observed before native init finished. */
  readonly initialNetwork?: MobileDirectReRaceNetworkState | null;
  readonly timers: DirectReRaceTimers;
  readonly now: () => number;
}

export interface MobileDirectReRace {
  /**
   * The connection type changed, or the phone came back from offline: run now if outside urgent cooldown/window,
   * otherwise fold through debounce + budget without dropping recovery.
   */
  urgent(state?: MobileDirectReRaceNetworkState): void;
  /** Feed a non-urgent network state directly (used when the platform shares one expo-network listener). */
  onNetworkState(state: MobileDirectReRaceNetworkState): void;
  /**
   * Re-seed the baseline signature after a foreground resume already ran forgetRelayWinners + tunnel eviction +
   * application-active-*, so a background roam does not fire a duplicate network-changed 1.5 s later.
   */
  syncBaseline(state?: MobileDirectReRaceNetworkState): void;
  dispose(): void;
}

interface ExecutedRunSnapshot {
  readonly physicalKey: string;
  readonly tailnet: boolean | null;
  readonly hasOverlay: boolean;
}

export function startMobileDirectReRace(deps: MobileDirectReRaceDeps): MobileDirectReRace {
  let disposed = false;
  let nativeSummary: string | null = null;
  let nativeSatisfied: boolean | null = null;
  let lastNetwork: MobileDirectReRaceNetworkState | null = deps.initialNetwork ?? null;
  let lastTailnet: boolean | null = null;
  let lastSummary: string | null = null;
  let seq = 0;
  let networkEventSeq = 0;
  let nativePathSeq = 0;
  /** An urgent change waits for the latest path read: whichever read answers last carries it (only the latest counts). */
  let urgentPending = false;
  let urgentTransportPending = false;
  let sawOfflineSinceLastRun = false;
  let pendingTransportChange = false;
  let seeded = false;
  let lastRunSnapshot: ExecutedRunSnapshot | null = null;
  let lastObservedBaseSignature: string | null = null;
  let cooledRecoverySeq = 0;
  const urgentRunTimes: number[] = [];
  let lastUrgentRequestAt: number | undefined;
  const activeTimers = new Set<unknown>();
  const isBackground = deps.isBackground ?? (() => false);

  const trackedTimers: DirectReRaceTimers = {
    setTimeout(callback, ms) {
      let handle: unknown = null;
      handle = deps.timers.setTimeout(() => {
        activeTimers.delete(handle);
        callback();
      }, ms);
      activeTimers.add(handle);
      return handle;
    },
    clearTimeout(handle) {
      activeTimers.delete(handle);
      deps.timers.clearTimeout(handle);
    },
  };

  let latestSnapshot: ExecutedRunSnapshot | null = null;

  const makeRace = (): DirectReRace =>
    createDirectReRace({
      timers: trackedTimers,
      now: deps.now,
      run: async (_signature, signal) => {
        if (signal.aborted || isBackground()) return;
        const transportChanged = pendingTransportChange || sawOfflineSinceLastRun;
        pendingTransportChange = false;
        sawOfflineSinceLastRun = false;
        if (latestSnapshot !== null) {
          lastRunSnapshot = latestSnapshot;
        }
        await within(trackedTimers, () => deps.pen.forgetRelayWinners(), FORGET_RELAY_WINNERS_WAIT_MS, undefined);
        if (signal.aborted || isBackground()) return;
        deps.onRun({ transportChanged });
      },
    });

  let race = makeRace();

  const canRunUrgent = (nowMs: number): boolean => {
    const previous = lastUrgentRequestAt;
    lastUrgentRequestAt = nowMs;
    while (urgentRunTimes.length > 0 && nowMs - (urgentRunTimes[0] ?? 0) >= URGENT_RE_RACE_WINDOW_MS) {
      urgentRunTimes.shift();
    }
    if (urgentRunTimes.length >= MAX_URGENT_RE_RACES_PER_WINDOW) return false;
    const last = urgentRunTimes[urgentRunTimes.length - 1];
    if (last !== undefined && nowMs - last < URGENT_RE_RACE_COOLDOWN_MS) return false;
    // A continuous flap is still the first move even when it outlasts the cooldown.
    // Let its trailing debounce settle it. Spending the second urgent run mid-burst
    // would leave the next distinct move waiting behind a full minute of budget.
    if (last !== undefined && previous !== undefined && nowMs - previous < DIRECT_RE_RACE_DEBOUNCE_MS) return false;
    return true;
  };

  const withRecoveryEpoch = (baseSignature: string): string =>
    cooledRecoverySeq > 0 ? `${baseSignature}|r:${cooledRecoverySeq}` : baseSignature;

  const satisfiedFromSummary = (summary: string | null): boolean | null => {
    if (summary === null) return null;
    if (summary.startsWith("satisfied|")) return true;
    if (summary.startsWith("unsatisfied|")) return false;
    return null;
  };

  const recordOfflineFast = () => {
    seq += 1;
    sawOfflineSinceLastRun = true;
    pendingTransportChange = true;
    urgentPending = false;
    urgentTransportPending = false;
    const canonicalSummary = canonicalizeNetworkPathSummary(nativeSummary ?? lastSummary);
    const offlineBaseSignature = [
      lastNetwork?.type ?? "unknown",
      "false",
      canonicalSummary ?? "",
      `tailnet:${String(lastTailnet)}`,
    ].join("|");
    lastObservedBaseSignature = offlineBaseSignature;
    race.observe(withRecoveryEpoch(offlineBaseSignature), { offline: true });
  };

  const refresh = (options?: {
    readonly liveNetworkState?: MobileDirectReRaceNetworkState;
    readonly forceSummaryRead?: boolean;
    readonly silentSeed?: boolean;
  }) => {
    if (disposed) return;
    if (options?.liveNetworkState !== undefined) {
      lastNetwork = options.liveNetworkState;
      networkEventSeq += 1;
    }
    if (isBackground()) {
      seq += 1;
      return;
    }
    // Offline fast-path: zero native IPC calls while an event directly reports offline.
    // On foreground/syncBaseline (`forceSummaryRead: true`) or live online state, always re-read
    // so a stale nativeSatisfied=false from before/during background can never block recovery.
    const forceSummaryRead =
      options?.forceSummaryRead === true ||
      (options?.liveNetworkState?.isConnected === true && nativeSatisfied === false);
    if (options?.liveNetworkState?.isConnected === true && nativeSatisfied === false) {
      nativeSatisfied = null;
    }
    if (
      options?.liveNetworkState?.isConnected === false ||
      (options?.liveNetworkState === undefined && !forceSummaryRead && nativeSatisfied === false)
    ) {
      recordOfflineFast();
      return;
    }
    const mine = ++seq;
    const myNetworkSeq = networkEventSeq;
    const myNativePathSeq = nativePathSeq;
    const suppliedLiveNetwork = options?.liveNetworkState !== undefined;
    const readSummaryFromNative = forceSummaryRead || nativeSummary === null;
    void (async () => {
      const [networkRead, tailnetRead, summaryRead] = await Promise.all([
        suppliedLiveNetwork
          ? Promise.resolve(lastNetwork)
          : within(trackedTimers, () => deps.network.current(), PATH_READ_WAIT_MS, timedOut),
        within(trackedTimers, () => deps.pen.localTailnet(), PATH_READ_WAIT_MS, timedOut),
        readSummaryFromNative
          ? within(trackedTimers, () => deps.pen.networkPathSummary(), PATH_READ_WAIT_MS, timedOut)
          : Promise.resolve(nativeSummary),
      ]);
      // Only the latest read counts: an older one answering late must not stand for the current path.
      if (disposed || mine !== seq || isBackground()) return;
      // A read that timed out or transiently failed keeps the last answer; only a fresh read updates it.
      const networkFresh =
        suppliedLiveNetwork || (networkRead !== timedOut && networkRead !== readFailed && myNetworkSeq === networkEventSeq);
      const network = networkFresh ? (lastNetwork = networkRead as MobileDirectReRaceNetworkState | null) : lastNetwork;
      const tailnet =
        tailnetRead !== timedOut && tailnetRead !== readFailed
          ? (lastTailnet = tailnetRead as boolean | null)
          : lastTailnet;
      const summaryUpdated =
        summaryRead !== timedOut &&
        summaryRead !== readFailed &&
        (!readSummaryFromNative || myNativePathSeq === nativePathSeq);
      const rawSummary = summaryUpdated
        ? (lastSummary = summaryRead as string | null)
        : (nativeSummary ?? lastSummary);
      if (summaryUpdated && readSummaryFromNative) {
        // Keep nativeSummary and nativeSatisfied in sync with the fresh forced read so later non-forced
        // events do not revert to stale pre-foreground values or stay stuck on stale nativeSatisfied=false.
        nativeSummary = rawSummary;
        const derivedSatisfied = satisfiedFromSummary(rawSummary);
        if (derivedSatisfied !== null) {
          nativeSatisfied = derivedSatisfied;
        } else if (networkFresh && network?.isConnected === true && nativeSatisfied === false) {
          nativeSatisfied = null;
        }
      }
      const canonicalSummary = canonicalizeNetworkPathSummary(rawSummary);
      // A stale network answer must not outvote the native monitor's newer event about connectivity.
      const connected = networkFresh || nativeSatisfied === null ? network?.isConnected : nativeSatisfied;
      const offline = connected === false || nativeSatisfied === false;
      const physicalKey = [
        network?.type ?? "unknown",
        String(connected ?? "unknown"),
        extractPhysicalTransportSummary(canonicalSummary),
      ].join("|");
      const hasOverlay = hasOverlayInterfaceInSummary(canonicalSummary);
      const currentSnapshot: ExecutedRunSnapshot = { physicalKey, tailnet, hasOverlay };
      latestSnapshot = currentSnapshot;

      const baseSignature = [
        network?.type ?? "unknown",
        String(connected ?? "unknown"),
        canonicalSummary ?? "",
        `tailnet:${String(tailnet)}`,
      ].join("|");

      if (offline) {
        sawOfflineSinceLastRun = true;
        pendingTransportChange = true;
        urgentPending = false;
        urgentTransportPending = false;
        lastObservedBaseSignature = baseSignature;
        race.observe(withRecoveryEpoch(baseSignature), { offline: true });
        return;
      }

      if (options?.silentSeed === true) {
        seeded = true;
        lastRunSnapshot = currentSnapshot;
        pendingTransportChange = false;
        sawOfflineSinceLastRun = false;
        urgentPending = false;
        urgentTransportPending = false;
        lastObservedBaseSignature = baseSignature;
        race.observe(withRecoveryEpoch(baseSignature), { offline: false, urgent: false });
        return;
      }

      const urgentRequested = urgentPending;
      const urgentTransport = urgentTransportPending;
      urgentPending = false;
      urgentTransportPending = false;

      if (!seeded && !urgentRequested) {
        seeded = true;
        lastRunSnapshot = currentSnapshot;
        lastObservedBaseSignature = baseSignature;
        race.observe(withRecoveryEpoch(baseSignature), { offline: false, urgent: false });
        return;
      }
      seeded = true;

      // Latch transportChanged against the last EXECUTED run + offline state so an overlay event during debounce
      // can never clear a pending eviction. Only additive Tailscale (false -> true) on the same healthy online
      // physical transport keeps live tunnels intact; VPN/Tailscale disconnect or physical move evicts tunnels.
      const isAdditiveTailscaleOnly =
        !urgentTransport &&
        !sawOfflineSinceLastRun &&
        lastRunSnapshot !== null &&
        physicalKey === lastRunSnapshot.physicalKey &&
        lastRunSnapshot.tailnet === false &&
        tailnet === true &&
        !(lastRunSnapshot.hasOverlay && !hasOverlay);
      if (!isAdditiveTailscaleOnly && (urgentTransport || sawOfflineSinceLastRun || baseSignature !== lastObservedBaseSignature)) {
        pendingTransportChange = true;
      }

      let observeUrgent = false;
      if (urgentRequested) {
        const nowMs = deps.now();
        if (canRunUrgent(nowMs)) {
          urgentRunTimes.push(nowMs);
          observeUrgent = true;
        } else if (baseSignature === lastObservedBaseSignature) {
          // Cooled down into debounce + budget: bump the sticky recovery epoch so createDirectReRace
          // never silently drops recovery at `!changed && !wasOffline`, and subsequent benign reads keep
          // matching the same epoch instead of triggering a spurious re-race.
          cooledRecoverySeq += 1;
        }
      }

      lastObservedBaseSignature = baseSignature;
      race.observe(withRecoveryEpoch(baseSignature), { offline: false, urgent: observeUrgent });
    })();
  };

  const handleNetworkState = (state: MobileDirectReRaceNetworkState) => {
    if (disposed) return;
    if (state.isConnected === false) {
      lastNetwork = state;
      networkEventSeq += 1;
      recordOfflineFast();
      return;
    }
    refresh({ liveNetworkState: state });
  };

  const subscriptions: Subscription[] = [];
  try {
    subscriptions.push(
      deps.pen.addNetworkPathListener((event) => {
        if (disposed) return;
        nativeSummary = event.summary;
        nativeSatisfied = event.satisfied;
        nativePathSeq += 1;
        if (!event.satisfied) {
          recordOfflineFast();
          return;
        }
        refresh();
      }),
    );
  } catch {
    // A native build without the monitor: expo-network and the foreground still cover type and Tailscale changes.
  }
  subscriptions.push(deps.network.listen((state) => handleNetworkState(state)));
  subscriptions.push(deps.onForeground(() => refresh({ forceSummaryRead: true })));
  refresh();

  return {
    urgent(state) {
      if (disposed) return;
      if (state?.isConnected === false) {
        handleNetworkState(state);
        return;
      }
      if (isBackground()) {
        if (state !== undefined) {
          lastNetwork = state;
          networkEventSeq += 1;
        }
        pendingTransportChange = true;
        seq += 1;
        return;
      }
      urgentPending = true;
      urgentTransportPending = true;
      pendingTransportChange = true;
      refresh(state !== undefined ? { liveNetworkState: state, forceSummaryRead: true } : { forceSummaryRead: true });
    },
    onNetworkState(state) {
      handleNetworkState(state);
    },
    syncBaseline(state) {
      if (disposed) return;
      seq += 1;
      if (state !== undefined) {
        lastNetwork = state;
        networkEventSeq += 1;
      }
      pendingTransportChange = false;
      sawOfflineSinceLastRun = false;
      urgentPending = false;
      urgentTransportPending = false;
      race.dispose();
      race = makeRace();
      seeded = false;
      lastObservedBaseSignature = null;
      refresh({
        ...(state !== undefined ? { liveNetworkState: state } : {}),
        forceSummaryRead: true,
        silentSeed: true,
      });
    },
    dispose() {
      disposed = true;
      race.dispose();
      for (const handle of [...activeTimers]) {
        deps.timers.clearTimeout(handle);
      }
      activeTimers.clear();
      for (const subscription of subscriptions.splice(0)) subscription.remove();
    },
  };
}

const timedOut: unique symbol = Symbol("timed out");
const readFailed: unique symbol = Symbol("read failed");

/**
 * The call's answer, or readFailed when it fails, or onTimeout when it has not answered within ms. A native call queued
 * behind a blocked queue may never answer; nothing here waits for it past the bound.
 */
function within<T, D>(
  timers: DirectReRaceTimers,
  call: () => Promise<T>,
  ms: number,
  onTimeout: D,
): Promise<T | D | typeof readFailed> {
  return new Promise((resolve) => {
    let settled = false;
    const timer = timers.setTimeout(() => {
      if (settled) return;
      settled = true;
      resolve(onTimeout);
    }, ms);
    const settle = (value: T | typeof readFailed) => {
      if (settled) return;
      settled = true;
      timers.clearTimeout(timer);
      resolve(value);
    };
    try {
      call().then(settle, () => settle(readFailed));
    } catch {
      settle(readFailed);
    }
  });
}
