// The phone's network signals for Pen direct paths, from the Go-free native shell (goat-native-controls GoatPenShell):
// LAN discovery's candidates and status, the OS network path (VPN and Tailscale included), whether an interface holds a
// Tailscale address, and Android's background marks (mobile Pen L1-E). Mobile Pen L3-A: a native build without the
// shell has no other source (the Go-linked GoatPen module is never loaded), so loadPenShell rejects there.
import type {
  BackgroundQuiesceEvent,
  LanCandidateEvent,
  LanDiscoveryStatus,
  NetworkPathEvent,
} from "./penNativeTypes";
import { loadExpo } from "../native/lazyNativeModules";

type Subscription = { remove(): void };

/** GoatPenShell as Expo exposes it. */
interface PenShellNative {
  addListener(name: string, listener: (event: unknown) => void): Subscription;
  lanCandidates(nodeId: string): string;
  lanDiscoveryStatus(nodeId: string): Promise<Record<string, unknown>>;
  networkPathSummary(): Promise<string | null>;
  localTailnet(): Promise<boolean>;
  goNativeEntries?(): string[];
  /** The identity-bound addresses and relays a node told this phone earlier (the Rust hint store, read only); absent before L3-A. */
  cachedNodeHints?(nodeId: string, noisePub: string): Promise<{ direct?: unknown; relays?: unknown }>;
}

// The shell's own event names: iOS sendEvent reaches every module that declares a name, and GoatPen keeps declaring
// its legacy onNetworkPathChanged / onLanCandidateResolved / onBackgroundQuiesce for older JS.
export const PEN_SHELL_EVENTS = {
  networkPath: "onPenShellNetworkPath",
  lanCandidate: "onPenShellLanCandidate",
  backgroundQuiesce: "onPenShellBackgroundQuiesce",
} as const;

export interface PenShell {
  /** LAN discovery's live candidates for a node (the first call starts discovery). */
  lanCandidates(nodeId: string): string[];
  /** LAN discovery's view of one node; null when the native build cannot tell. */
  lanDiscoveryStatus(nodeId: string): Promise<LanDiscoveryStatus | null>;
  /** The latest native path summary, or null before the first path. */
  networkPathSummary(): Promise<string | null>;
  /** Whether an interface of this phone holds a Tailscale address; null when unknown. A hint only. */
  localTailnet(): Promise<boolean | null>;
  addNetworkPathListener(listener: (event: NetworkPathEvent) => void): Subscription;
  addLanCandidateListener(listener: (event: LanCandidateEvent) => void): Subscription;
  /** Android's background marks (elapsedMs at the 10 s and 30 s deadlines); nothing on iOS. */
  addBackgroundQuiesceListener(listener: (event: BackgroundQuiesceEvent) => void): Subscription;
  /**
   * The Go entries the native side made in this process (startup preload, hint-owner install, dials; goat-native-controls
   * PenGoUse), which should stay empty since L3-A; null when the native record cannot be read: unknown, never "none".
   */
  goNativeEntries(): string[] | null;
}

const SHELL_FUNCTIONS = [
  "addListener", "lanCandidates", "lanDiscoveryStatus", "networkPathSummary", "localTailnet",
] as const;

function isPenShellNative(value: unknown): value is PenShellNative {
  return typeof value === "object" && value !== null &&
    SHELL_FUNCTIONS.every((name) => typeof (value as Record<string, unknown>)[name] === "function");
}

const LAN_PERMISSIONS = new Set(["unknown", "granted", "denied"]);
const LAN_RESULTS = new Set(["", "resolved", "timeout", "unusable", "denied"]);

/** The same reading of a native status as goat-pen's lanDiscoveryStatus. */
export function parseLanDiscoveryStatus(raw: Record<string, unknown>): LanDiscoveryStatus {
  return {
    permission: LAN_PERMISSIONS.has(String(raw.permission)) ? (raw.permission as LanDiscoveryStatus["permission"]) : "unknown",
    browsing: raw.browsing === true,
    advertised: raw.advertised === true,
    resolved: raw.resolved === true,
    lastResult: LAN_RESULTS.has(String(raw.lastResult ?? "")) ? ((raw.lastResult ?? "") as LanDiscoveryStatus["lastResult"]) : "",
  };
}

function shellOf(native: PenShellNative): PenShell {
  return {
    lanCandidates: (nodeId) => native.lanCandidates(nodeId).split("\n").filter(Boolean),
    lanDiscoveryStatus: async (nodeId) => parseLanDiscoveryStatus(await native.lanDiscoveryStatus(nodeId)),
    networkPathSummary: async () => (await native.networkPathSummary()) ?? null,
    localTailnet: () => native.localTailnet(),
    addNetworkPathListener: (listener) => native.addListener(PEN_SHELL_EVENTS.networkPath, (event) => {
      const path = event as Partial<NetworkPathEvent> | null;
      if (typeof path?.summary === "string" && typeof path.satisfied === "boolean") {
        listener({ summary: path.summary, satisfied: path.satisfied });
      }
    }),
    addLanCandidateListener: (listener) => native.addListener(PEN_SHELL_EVENTS.lanCandidate, (event) => {
      const nodeId = (event as Partial<LanCandidateEvent> | null)?.nodeId;
      if (typeof nodeId === "string" && nodeId) listener({ nodeId });
    }),
    addBackgroundQuiesceListener: (listener) => native.addListener(PEN_SHELL_EVENTS.backgroundQuiesce, (event) => {
      const elapsedMs = (event as Partial<BackgroundQuiesceEvent> | null)?.elapsedMs;
      if (typeof elapsedMs === "number" && Number.isFinite(elapsedMs) && elapsedMs >= 0) listener({ elapsedMs });
    }),
    goNativeEntries: () => {
      try {
        const entries = native.goNativeEntries?.();
        return Array.isArray(entries) && entries.every((entry) => typeof entry === "string") ? [...entries] : null;
      } catch {
        return null;
      }
    },
  };
}

let shellPromise: Promise<PenShell> | undefined;

/** The shell, resolved once per JS runtime; rejects where the native build has no GoatPenShell (Expo Go, web, Node). */
export function loadPenShell(): Promise<PenShell> {
  shellPromise ??= (async () => {
    const { requireOptionalNativeModule } = await loadExpo();
    const native = requireOptionalNativeModule<unknown>("GoatPenShell");
    if (!isPenShellNative(native)) throw new Error("this build has no GoatPenShell");
    return shellOf(native);
  })().catch((error: unknown) => {
    shellPromise = undefined;
    throw error;
  });
  return shellPromise;
}

/** LAN discovery's candidates for a node from the shell: an empty list where the shell is missing or its call fails. */
export async function goFreeLanCandidates(nodeId: string): Promise<string[]> {
  try {
    const { requireOptionalNativeModule } = await loadExpo();
    const native = requireOptionalNativeModule<unknown>("GoatPenShell");
    return isPenShellNative(native) ? shellOf(native).lanCandidates(nodeId) : [];
  } catch {
    return [];
  }
}

/**
 * A node's dial candidates from the shell: LAN discovery's live addresses, and the addresses and relays the node told
 * this phone on earlier sessions under this noise key, both from one snapshot (the Rust hint store, read only: it never
 * claims or starts a load, and waits at most 300 ms for one under way). Hints only, so a shell that is missing or fails
 * gives none, and a build from before L3-A gives LAN discovery's alone.
 */
export async function goFreeDirectCandidates(
  nodeId: string,
  noisePub: string,
): Promise<{ lan: string[]; cached: string[]; cachedRelays: string[] }> {
  const none = { lan: [], cached: [], cachedRelays: [] };
  try {
    const { requireOptionalNativeModule } = await loadExpo();
    const native = requireOptionalNativeModule<unknown>("GoatPenShell");
    if (!isPenShellNative(native)) return none;
    const lan = shellOf(native).lanCandidates(nodeId);
    const strings = (value: unknown) =>
      Array.isArray(value) ? value.filter((entry): entry is string => typeof entry === "string" && entry !== "") : [];
    try {
      const raw = await native.cachedNodeHints?.(nodeId, noisePub);
      return { lan, cached: strings(raw?.direct), cachedRelays: strings(raw?.relays) };
    } catch {
      return { lan, cached: [], cachedRelays: [] };
    }
  } catch {
    return none;
  }
}

export function resetPenShellForTests(): void {
  shellPromise = undefined;
}
