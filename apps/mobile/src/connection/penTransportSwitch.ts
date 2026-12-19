import {
  defaultHotShellKvStore,
  isDurableHotShellStorageAvailable,
  isRustHotShellBackendActive,
  registerHotShellBackendInstalledHook,
  registerHotShellStoreResetHook,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";

// This key is shared with previous releases. Keep the wire shape readable on downgrade.
// Mobile Pen L3-A: machine sockets run on Rust only. The record now guards one thing, the direct-hint file load
// (penDirectAddrs.ts claimPenDirectHintOwner): a foreground claim arms hintInitPending until the load completes, and two
// launches that die before it does latch the file off, so Rust keeps direct hints in memory only. Older builds read a
// latched record (rolledBackAtMs set) as "use Go"; this build reads it as "do not claim the hint file".
export const PEN_TRANSPORT_STORAGE_KEY = "goat.mobile.pen_transport.v1";
export const PEN_TRANSPORT_CRASH_LIMIT = 2;

interface RecordV1 {
  readonly v: 1;
  readonly configured: "go" | "rust";
  /** Written by builds before L3-A for the first Rust socket; never set again, cleared by every write. */
  readonly pendingActivation: boolean;
  readonly hintInitPending?: boolean;
  readonly crashes: number;
  readonly rolledBackAtMs: number | null;
}

/** Why this launch may or may not claim the direct-hint file. */
export type PenHintFileReason = "claim" | "latched" | "non-durable" | "storage" | "damaged";

export interface PenTransportLaunchState {
  /** Machine sockets always run on Rust (L3-A). */
  readonly backend: "rust";
  /** Whether this launch may claim the direct-hint file; false keeps Rust's direct hints in memory only. */
  readonly hintFile: boolean;
  readonly hintFileReason: PenHintFileReason;
  readonly latchedAtMs: number | null;
  /** Only explicit absence of durable storage permits an unmarked foreground hint claim. */
  readonly nonDurable?: boolean;
}

interface Dependencies {
  readonly kv: HotShellKvStore;
  readonly isDurable: () => boolean;
  readonly now: () => number;
}

interface Launch {
  readonly deps: Dependencies;
  readonly state: PenTransportLaunchState;
  /** The interrupted hint loads counted so far in this streak (written with the next marker). */
  readonly crashes: number;
  readonly customIsDurable: boolean;
  hintClearPending: boolean;
}

// All readers must agree even when JS modules are re-evaluated.
const slot = globalThis as typeof globalThis & { __GOAT_PEN_TRANSPORT_LAUNCH__?: Launch };

const fresh: RecordV1 = {
  v: 1, configured: "rust", pendingActivation: false, crashes: 0, rolledBackAtMs: null,
};

function read(kv: HotShellKvStore): RecordV1 | null {
  try {
    const raw = kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY);
    if (raw === null) return fresh;
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object") return null;
    const { v, configured, pendingActivation, hintInitPending, crashes, rolledBackAtMs } = value as Partial<RecordV1>;
    if (v !== 1 || (configured !== "rust" && configured !== "go") ||
      (hintInitPending !== undefined && typeof hintInitPending !== "boolean") ||
      typeof pendingActivation !== "boolean" || typeof crashes !== "number" ||
      !Number.isSafeInteger(crashes) || crashes < 0 ||
      (rolledBackAtMs !== null && (typeof rolledBackAtMs !== "number" || !Number.isFinite(rolledBackAtMs)))) {
      return null;
    }
    return { v, configured, pendingActivation, hintInitPending, crashes, rolledBackAtMs };
  } catch {
    return null;
  }
}

function write(kv: HotShellKvStore, record: RecordV1): boolean {
  try {
    kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify(record));
    return true;
  } catch {
    return false;
  }
}

const claim: PenTransportLaunchState = { backend: "rust", hintFile: true, hintFileReason: "claim", latchedAtMs: null };

function choose(
  deps: Dependencies,
  allowHydratedRustRead: boolean,
): { readonly state: PenTransportLaunchState; readonly crashes: number } {
  const memoryOnly = (hintFileReason: PenHintFileReason, latchedAtMs: number | null = null) => ({
    state: { backend: "rust" as const, hintFile: false, hintFileReason, latchedAtMs },
    crashes: 0,
  });
  let syncDurable: boolean;
  let stored: RecordV1 | null;
  try {
    syncDurable = deps.isDurable();
    if (!syncDurable) {
      if (!allowHydratedRustRead) {
        return { state: { ...claim, hintFileReason: "non-durable", nonDurable: true }, crashes: 0 };
      }
      // Async Rust KV keeps `isDurableHotShellStorageAvailable() === false` honestly, but any
      // migrated/persisted crash latch or damaged record hydrated into pinned L0 MUST be honored.
      stored = read(deps.kv);
    } else {
      stored = read(deps.kv);
    }
  } catch {
    return memoryOnly("storage");
  }
  // A record this build cannot read cannot count crashes: leave it untouched and the file unclaimed.
  if (!stored) return memoryOnly("damaged");
  if (stored.rolledBackAtMs !== null) return memoryOnly("latched", stored.rolledBackAtMs);
  // Only an interrupted hint load counts. An older build's socket marker (pendingActivation) is not this guard's crash.
  if (!stored.hintInitPending) {
    return syncDurable
      ? { state: claim, crashes: 0 }
      : { state: { ...claim, hintFileReason: "non-durable", nonDurable: true }, crashes: 0 };
  }
  const crashes = Math.min(stored.crashes + 1, Number.MAX_SAFE_INTEGER);
  if (crashes >= PEN_TRANSPORT_CRASH_LIMIT) {
    const latchedAtMs = deps.now();
    // configured "go" keeps the record readable by an older build after a downgrade (it reads the latch as Go).
    write(deps.kv, { ...fresh, configured: "go", crashes, rolledBackAtMs: latchedAtMs });
    return memoryOnly("latched", latchedAtMs);
  }
  if (!write(deps.kv, { ...fresh, crashes })) return memoryOnly("storage");
  return syncDurable
    ? { state: claim, crashes }
    : { state: { ...claim, hintFileReason: "non-durable", nonDurable: true }, crashes };
}

/** Resolves this JS runtime's launch decision once (the hint-file guard); later calls return it. */
export function penTransportLaunch(overrides?: Partial<Dependencies>): PenTransportLaunchState {
  const existing = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (existing) return existing.state;
  const customIsDurable = overrides?.isDurable !== undefined;
  const deps: Dependencies = {
    kv: defaultHotShellKvStore,
    isDurable: isDurableHotShellStorageAvailable,
    now: Date.now,
    ...overrides,
  };
  const allowHydratedRustRead = !customIsDurable && isRustHotShellBackendActive();
  const { state, crashes } = choose(deps, allowHydratedRustRead);
  slot.__GOAT_PEN_TRANSPORT_LAUNCH__ = {
    deps,
    state,
    crashes,
    customIsDurable,
    hintClearPending: false,
  };
  return state;
}

/**
 * Arms the hint-load crash marker before a foreground claim. Returns the disarm to call once the load completed,
 * "non-durable" (claim without a marker) or "failed" (do not claim: the file stays unclaimed, hints memory only).
 */
export function armPenHintInit(): (() => void) | "non-durable" | "failed" {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt?.state.nonDurable) return "non-durable";
  if (!rt || !rt.state.hintFile) return "failed";
  if (!write(rt.deps.kv, { ...fresh, hintInitPending: true, crashes: rt.crashes })) return "failed";
  return () => {
    if (slot.__GOAT_PEN_TRANSPORT_LAUNCH__ !== rt) return;
    rt.hintClearPending = true;
    retryHintClear(rt);
  };
}

// Only a completed load can request this clear; never clear a live loader's marker. A completed load ends the streak.
function retryHintClear(rt: Launch): void {
  if (!rt.hintClearPending) return;
  const latest = read(rt.deps.kv);
  if (!latest) return;
  if (!latest.hintInitPending || write(rt.deps.kv, fresh)) rt.hintClearPending = false;
}

export function notifyPenTransportAppForegrounded(): void {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt) retryHintClear(rt);
}

export function notifyPenTransportAppBackgrounded(): void {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt) retryHintClear(rt);
}

export function resetPenTransportSwitchForTests(): void {
  delete slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
}

registerHotShellStoreResetHook(resetPenTransportSwitchForTests);
// If launch evaluated before async Rust KV finished hydrating on Launch #2, re-evaluate against the
// newly hydrated pinned latch so persisted crash latches are never bypassed as non-durable.
registerHotShellBackendInstalledHook(() => {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (!rt || rt.customIsDurable || !rt.state.nonDurable) return;
  const { state, crashes } = choose(rt.deps, true);
  slot.__GOAT_PEN_TRANSPORT_LAUNCH__ = { ...rt, state, crashes };
});
