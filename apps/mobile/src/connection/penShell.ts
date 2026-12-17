// The phone's network signals for Pen direct paths, from the Go-free native shell (goat-native-controls GoatPenShell):
// LAN discovery's candidates and status, the OS network path (VPN and Tailscale included), whether an interface holds a
// Tailscale address, and Android's background marks. The machine socket path reads them here, so a Rust launch never
// loads the Go-linked GoatPen module for them (mobile Pen L1-E). A native build older than the shell answers through
// GoatPen as it did before.
import type {
  BackgroundQuiesceEvent,
  LanCandidateEvent,
  LanDiscoveryStatus,
  NetworkPathEvent,
} from "@goat/mobile-pen-native";
import { loadExpo, loadPenNative } from "../native/lazyNativeModules";

type Subscription = { remove(): void };

/** GoatPenShell as Expo exposes it. */
interface PenShellNative {
  addListener(name: string, listener: (event: unknown) => void): Subscription;
  lanCandidates(nodeId: string): string;
  lanDiscoveryStatus(nodeId: string): Promise<Record<string, unknown>>;
  networkPathSummary(): Promise<string | null>;
  localTailnet(): Promise<boolean>;
  goTransportUsed(): boolean;
  goNativeEntries(): string[];
}

// The shell's own event names: iOS sendEvent reaches every module that declares a name, and GoatPen keeps declaring
// its legacy onNetworkPathChanged / onLanCandidateResolved / onBackgroundQuiesce for older JS.
export const PEN_SHELL_EVENTS = {
  networkPath: "onPenShellNetworkPath",
  lanCandidate: "onPenShellLanCandidate",
  backgroundQuiesce: "onPenShellBackgroundQuiesce",
} as const;

export interface PenShell {
  /** Whether these come from the Go-free shell (false: an older native build answering through GoatPen). */
  readonly native: "shell" | "goat-pen";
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
   * Whether this process made a Go Pen dial (socket, pairing, HTTP, media): only then can Go hold relay winners,
   * MagicDNS answers or tunnel sessions to forget or evict. Process state, so it survives a JS reload. True on a native
   * build without the shell, where Go housekeeping runs as before.
   */
  goTransportUsed(): boolean;
  /**
   * The Go entries the native side made on its own (startup preload, hint-owner install, dials), for the diagnostic;
   * null when the native record cannot be read (an older native build, a failed call): unknown, never "none".
   */
  goNativeEntries(): string[] | null;
}

const SHELL_FUNCTIONS = [
  "addListener", "lanCandidates", "lanDiscoveryStatus", "networkPathSummary", "localTailnet", "goTransportUsed", "goNativeEntries",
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
    native: "shell",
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
    goTransportUsed: () => {
      try {
        return native.goTransportUsed() !== false;
      } catch {
        return true;
      }
    },
    goNativeEntries: () => {
      try {
        const entries = native.goNativeEntries();
        return Array.isArray(entries) && entries.every((entry) => typeof entry === "string") ? [...entries] : null;
      } catch {
        return null;
      }
    },
  };
}

/** An older native build: the same signals through the Go-linked module, as before L1-E. */
function goatPenShell(Pen: Awaited<ReturnType<typeof loadPenNative>>): PenShell {
  return {
    native: "goat-pen",
    lanCandidates: (nodeId) => Pen.lanCandidates(nodeId),
    lanDiscoveryStatus: (nodeId) => Pen.lanDiscoveryStatus(nodeId),
    networkPathSummary: () => Pen.networkPathSummary(),
    localTailnet: () => Pen.localTailnet(),
    addNetworkPathListener: (listener) => Pen.addNetworkPathListener(listener),
    addLanCandidateListener: (listener) => Pen.addLanCandidateListener(listener),
    addBackgroundQuiesceListener: (listener) => Pen.addBackgroundQuiesceListener(listener),
    goTransportUsed: () => true,
    goNativeEntries: () => null,
  };
}

let shellPromise: Promise<PenShell> | undefined;

/** The shell, resolved once per JS runtime; rejects only where neither module exists (Expo Go, web, Node). */
export function loadPenShell(): Promise<PenShell> {
  shellPromise ??= (async () => {
    const { requireOptionalNativeModule } = await loadExpo();
    const native = requireOptionalNativeModule<unknown>("GoatPenShell");
    return isPenShellNative(native) ? shellOf(native) : goatPenShell(await loadPenNative());
  })().catch((error: unknown) => {
    shellPromise = undefined;
    throw error;
  });
  return shellPromise;
}

/**
 * LAN discovery's candidates for a node from the Go-free shell only (a Rust HTTP request must not load the Go module, which
 * loadPenShell falls back to on an older native build): an empty list where the shell is missing or its call fails.
 */
export async function goFreeLanCandidates(nodeId: string): Promise<string[]> {
  try {
    const { requireOptionalNativeModule } = await loadExpo();
    const native = requireOptionalNativeModule<unknown>("GoatPenShell");
    return isPenShellNative(native) ? shellOf(native).lanCandidates(nodeId) : [];
  } catch {
    return [];
  }
}

export function resetPenShellForTests(): void {
  shellPromise = undefined;
}
