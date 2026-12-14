import {
  defaultHotShellKvStore,
  isDurableHotShellStorageAvailable,
  registerHotShellStoreResetHook,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";

/**
 * Temporary experimental Stage 4 rollout toggle for the mobile Pen client transport
 * (`mobile.penTransport`: `"go"` default, `"rust"` opt-in).
 *
 * Design invariants:
 * - Self-contained: does NOT restore any retired Part 12 flags (`mobile.clientCore`,
 *   `mobile.feedThread`, `mobile.feedBot`, `mobile.conversationCache`).
 * - Persisted in SQLite hot-shell KV (`goat.mobile.pen_transport.v1`). If durable storage is
 *   unavailable, fails safe to `"go"` so ephemeral memory cannot disable the crash rollback guard.
 * - Frozen once per launch (`__GOAT_PEN_TRANSPORT_LAUNCH__`); preference changes apply on the next
 *   launch so a running session never mixes Go and Rust sockets.
 * - Activation-gated 2-crash auto-rollback: `pendingActivation` is written ONLY right before the
 *   first actual Rust `penOpenSocket` on a linked build (`penTransportAvailable() === true`), so
 *   unlinked builds and idle launches never burn the crash budget. Surviving `HEALTH_WINDOW_MS`
 *   (10s) after activation—or transitioning to background cleanly once after activation—clears
 *   `pendingActivation` and resets the crash counter to 0. Two unrecovered activations roll
 *   `configured` back to `"go"` automatically.
 */

export type PenTransportBackend = "go" | "rust";

export const PEN_TRANSPORT_STORAGE_KEY = "goat.mobile.pen_transport.v1" as const;
export const PEN_TRANSPORT_CRASH_LIMIT = 2 as const;
export const PEN_TRANSPORT_HEALTH_WINDOW_MS = 10_000 as const;

interface PersistedPenTransportState {
  readonly v: 1;
  readonly configured: PenTransportBackend;
  readonly pendingActivation: boolean;
  readonly crashes: number;
  readonly rolledBackAtMs: number | null;
}

export interface PenTransportLaunchState {
  /** Backend frozen for this launch (`"go"` by default, or `"rust"` when opted in & healthy). */
  readonly active: PenTransportBackend;
  /** Current persisted preference for the NEXT launch. */
  readonly configured: PenTransportBackend;
  /** True when this launch automatically rolled back from `"rust"` to `"go"` after 2 crashes. */
  readonly rolledBack: boolean;
  readonly rolledBackAtMs: number | null;
  /** True when the current launch fell back to `"go"` (unlinked native module or non-durable KV). */
  readonly fellBackToGo: boolean;
  /** True when `configured !== effectiveBackend` (user changed toggle; restart required). */
  readonly restartRequired: boolean;
  /** Effective backend for this launch (`"go"` once fallback freezes). */
  readonly effectiveBackend: PenTransportBackend;
}

export interface PenTransportSwitchDependencies {
  readonly kv?: HotShellKvStore;
  readonly isDurable?: () => boolean;
  readonly now?: () => number;
  readonly setTimer?: (cb: () => void, ms: number) => ReturnType<typeof setTimeout>;
  readonly clearTimer?: (handle: ReturnType<typeof setTimeout>) => void;
}

interface GlobalLaunchSlot {
  __GOAT_PEN_TRANSPORT_LAUNCH__?: FrozenLaunchRuntime;
}

interface FrozenLaunchRuntime {
  active: PenTransportBackend;
  effectiveBackend: PenTransportBackend;
  configured: PenTransportBackend;
  rolledBack: boolean;
  rolledBackAtMs: number | null;
  fellBackToGo: boolean;
  awaitingForeground?: boolean;
  activated: boolean;
  healthyCleared: boolean;
  healthTimer: ReturnType<typeof setTimeout> | null;
  kv: HotShellKvStore;
  isDurable: () => boolean;
  now: () => number;
  setTimer: (cb: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer: (handle: ReturnType<typeof setTimeout>) => void;
}

const DEFAULT_PERSISTED: PersistedPenTransportState = {
  v: 1,
  configured: "go",
  pendingActivation: false,
  crashes: 0,
  rolledBackAtMs: null,
};

const listeners = new Set<(state: PenTransportLaunchState) => void>();

function globalSlot(): GlobalLaunchSlot {
  return globalThis as unknown as GlobalLaunchSlot;
}

function defaultDeps(): Required<PenTransportSwitchDependencies> {
  return {
    kv: defaultHotShellKvStore,
    isDurable: isDurableHotShellStorageAvailable,
    now: () => Date.now(),
    setTimer: (cb, ms) => setTimeout(cb, ms),
    clearTimer: (handle) => clearTimeout(handle),
  };
}

function parsePersisted(raw: string | null): PersistedPenTransportState {
  if (raw === null || raw.trim() === "") return DEFAULT_PERSISTED;
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return DEFAULT_PERSISTED;
    }
    const obj = parsed as Record<string, unknown>;
    if (obj.v !== 1) return DEFAULT_PERSISTED;
    const configured: PenTransportBackend = obj.configured === "rust" ? "rust" : "go";
    const pendingActivation = obj.pendingActivation === true;
    const crashes =
      typeof obj.crashes === "number" && Number.isFinite(obj.crashes) && obj.crashes >= 0
        ? Math.floor(obj.crashes)
        : 0;
    const rolledBackAtMs =
      typeof obj.rolledBackAtMs === "number" && Number.isFinite(obj.rolledBackAtMs)
        ? obj.rolledBackAtMs
        : null;
    return { v: 1, configured, pendingActivation, crashes, rolledBackAtMs };
  } catch {
    return DEFAULT_PERSISTED;
  }
}

function writePersisted(kv: HotShellKvStore, state: PersistedPenTransportState): boolean {
  try {
    kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify(state));
    return true;
  } catch {
    return false;
  }
}

function readPersisted(kv: HotShellKvStore): { ok: true; state: PersistedPenTransportState } | { ok: false } {
  try {
    return { ok: true, state: parsePersisted(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)) };
  } catch {
    return { ok: false };
  }
}

function toPublicState(rt: FrozenLaunchRuntime): PenTransportLaunchState {
  return {
    active: rt.active,
    configured: rt.configured,
    rolledBack: rt.rolledBack,
    rolledBackAtMs: rt.rolledBackAtMs,
    fellBackToGo: rt.fellBackToGo,
    effectiveBackend: rt.effectiveBackend,
    restartRequired: rt.configured !== rt.effectiveBackend,
  };
}

function notifyListeners(rt: FrozenLaunchRuntime): void {
  const snapshot = toPublicState(rt);
  for (const listener of [...listeners]) {
    try {
      listener(snapshot);
    } catch {
      // Listener errors never corrupt switch state.
    }
  }
}

/**
 * Evaluates and freezes the transport backend once per app launch. Safe to call repeatedly; every
 * call after the first returns the same frozen launch state (with up-to-date `configured` /
 * `restartRequired` fields).
 */
export function penTransportLaunch(
  overrides?: PenTransportSwitchDependencies,
): PenTransportLaunchState {
  const existing = globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (existing !== undefined) {
    return toPublicState(existing);
  }

  const deps = { ...defaultDeps(), ...overrides };
  const durable = (() => {
    try {
      return deps.isDurable();
    } catch {
      return false;
    }
  })();

  if (!durable) {
    const rt: FrozenLaunchRuntime = {
      active: "go",
      effectiveBackend: "go",
      configured: "go",
      rolledBack: false,
      rolledBackAtMs: null,
      fellBackToGo: true,
      activated: false,
      healthyCleared: false,
      healthTimer: null,
      ...deps,
    };
    globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__ = rt;
    return toPublicState(rt);
  }

  const read = readPersisted(deps.kv);
  if (!read.ok) {
    const rt: FrozenLaunchRuntime = {
      active: "go",
      effectiveBackend: "go",
      configured: "go",
      rolledBack: false,
      rolledBackAtMs: null,
      fellBackToGo: true,
      activated: false,
      healthyCleared: false,
      healthTimer: null,
      ...deps,
    };
    globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__ = rt;
    return toPublicState(rt);
  }

  let persisted = read.state;
  let active: PenTransportBackend = persisted.configured;
  let rolledBack = false;
  let rolledBackAtMs = persisted.rolledBackAtMs;

  if (persisted.configured === "rust" && persisted.pendingActivation) {
    const nextCrashes = persisted.crashes + 1;
    if (nextCrashes >= PEN_TRANSPORT_CRASH_LIMIT) {
      rolledBack = true;
      rolledBackAtMs = deps.now();
      active = "go";
      persisted = {
        v: 1,
        configured: "go",
        pendingActivation: false,
        crashes: 0,
        rolledBackAtMs,
      };
      writePersisted(deps.kv, persisted);
    } else {
      persisted = {
        v: 1,
        configured: "rust",
        pendingActivation: false,
        crashes: nextCrashes,
        rolledBackAtMs: persisted.rolledBackAtMs,
      };
      if (!writePersisted(deps.kv, persisted)) {
        active = "go";
      }
    }
  }

  const rt: FrozenLaunchRuntime = {
    active,
    effectiveBackend: active,
    configured: persisted.configured,
    rolledBack,
    rolledBackAtMs,
    fellBackToGo: active === "go" && persisted.configured === "rust",
    activated: false,
    healthyCleared: false,
    healthTimer: null,
    ...deps,
  };
  globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__ = rt;
  return toPublicState(rt);
}

/**
 * Marks that this launch actually invoked Rust Pen on a linked build (`penTransportAvailable() ===
 * true`). Writes `pendingActivation = true` to durable KV BEFORE the first Rust `penOpenSocket`,
 * and arms the 10-second health window timer. Returns `false` if storage failed and froze fallback
 * to `"go"`.
 */
export function markPenTransportRustActivated(foreground = true): boolean {
  const rt = globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt === undefined || rt.effectiveBackend !== "rust") return false;
  if (rt.activated) return true;
  if (!foreground) {
    rt.awaitingForeground = true;
    return true;
  }
  rt.awaitingForeground = false;

  const read = readPersisted(rt.kv);
  if (!read.ok) {
    freezePenTransportFallbackToGo();
    return false;
  }
  const next: PersistedPenTransportState = {
    ...read.state,
    pendingActivation: true,
  };
  if (!writePersisted(rt.kv, next)) {
    freezePenTransportFallbackToGo();
    return false;
  }
  rt.activated = true;
  rt.healthTimer = rt.setTimer(() => {
    markPenTransportRustHealthy();
  }, PEN_TRANSPORT_HEALTH_WINDOW_MS);
  return true;
}

/**
 * Clears `pendingActivation` and resets the crash counter to 0 once Rust Pen has survived the 10s
 * health window (or transitioned to background cleanly once after activation).
 */
export function markPenTransportRustHealthy(): void {
  const rt = globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt === undefined || !rt.activated || rt.healthyCleared) return;
  rt.healthyCleared = true;
  if (rt.healthTimer !== null) {
    rt.clearTimer(rt.healthTimer);
    rt.healthTimer = null;
  }
  const read = readPersisted(rt.kv);
  if (!read.ok) return;
  writePersisted(rt.kv, {
    ...read.state,
    pendingActivation: false,
    crashes: 0,
  });
}

/** A background-only wake must not spend a crash attempt on ordinary OS termination. */
export function notifyPenTransportAppForegrounded(): void {
  if (globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__?.awaitingForeground) {
    markPenTransportRustActivated();
  }
}

/**
 * Called when the app transitions to background after Rust Pen has activated cleanly: promotes
 * health once so a normal OS background jetsam after user backgrounding does not look like a
 * Rust crash.
 */
export function notifyPenTransportAppBackgrounded(): void {
  const rt = globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt === undefined || !rt.activated || rt.healthyCleared) return;
  markPenTransportRustHealthy();
}

/**
 * Freezes `effectiveBackend = "go"` for the remainder of this launch (e.g. when `GoatPenRs` is not
 * linked in this build or durable KV fails on activation). Never modifies `configured` or burns
 * the crash budget.
 */
export function freezePenTransportFallbackToGo(): void {
  const rt = globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt === undefined || rt.effectiveBackend === "go") return;
  rt.effectiveBackend = "go";
  rt.fellBackToGo = true;
  if (rt.healthTimer !== null) {
    rt.clearTimer(rt.healthTimer);
    rt.healthTimer = null;
  }
  notifyListeners(rt);
}

/**
 * Persists the user's preferred transport (`"go"` or `"rust"`) for the NEXT launch.
 * Never flips the active backend mid-launch.
 */
export function setPenTransportPreference(next: PenTransportBackend): PenTransportLaunchState {
  penTransportLaunch();
  const rt = globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__!;
  const read = readPersisted(rt.kv);
  const base = read.ok ? read.state : DEFAULT_PERSISTED;
  const updated: PersistedPenTransportState = {
    v: 1,
    configured: next,
    pendingActivation: next === "rust" ? base.pendingActivation : false,
    crashes: 0,
    rolledBackAtMs: next === "rust" ? null : base.rolledBackAtMs,
  };
  if (writePersisted(rt.kv, updated)) {
    rt.configured = next;
    if (next === "rust") {
      rt.rolledBack = false;
      rt.rolledBackAtMs = null;
    }
    notifyListeners(rt);
  }
  return toPublicState(rt);
}

/** Subscribes to changes in the switch's public snapshot (`configured`, `restartRequired`, etc.). */
export function subscribePenTransportSwitch(
  listener: (state: PenTransportLaunchState) => void,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Resets frozen launch state between tests (hooked into `resetHotShellStoreForTests`). */
export function resetPenTransportSwitchForTests(): void {
  const rt = globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt?.healthTimer !== null && rt?.healthTimer !== undefined) {
    rt.clearTimer(rt.healthTimer);
  }
  delete globalSlot().__GOAT_PEN_TRANSPORT_LAUNCH__;
  listeners.clear();
}

registerHotShellStoreResetHook(resetPenTransportSwitchForTests);
