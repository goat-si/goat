import {
  defaultHotShellKvStore,
  isDurableHotShellStorageAvailable,
  registerHotShellStoreResetHook,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";

// This key is shared with previous releases. Keep the wire shape readable on downgrade.
// Only machine WebSockets use Rust. Pairing and HTTP still use GoatPen.
export const PEN_TRANSPORT_STORAGE_KEY = "goat.mobile.pen_transport.v1";
export const PEN_TRANSPORT_CRASH_LIMIT = 2;
export const PEN_TRANSPORT_HEALTH_WINDOW_MS = 10_000;

type Backend = "go" | "rust";
interface RecordV1 {
  readonly v: 1;
  readonly configured: Backend;
  readonly pendingActivation: boolean;
  readonly crashes: number;
  readonly rolledBackAtMs: number | null;
}

interface LaunchState {
  readonly active: Backend;
  readonly effectiveBackend: Backend;
  readonly rolledBack: boolean;
  readonly rolledBackAtMs: number | null;
  readonly fellBackToGo: boolean;
}

interface Dependencies {
  readonly kv: HotShellKvStore;
  readonly isDurable: () => boolean;
  readonly now: () => number;
  readonly setTimer: (cb: () => void, ms: number) => ReturnType<typeof setTimeout>;
  readonly clearTimer: (handle: ReturnType<typeof setTimeout>) => void;
}

interface Launch {
  readonly deps: Dependencies;
  state: LaunchState;
  phase: "idle" | "background" | "armed" | "healthy";
  timer: ReturnType<typeof setTimeout> | null;
}

// The native adapter and all supervisors must agree even when JS modules are re-evaluated.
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
    const { v, configured, pendingActivation, crashes, rolledBackAtMs } = value as Partial<RecordV1>;
    if (v !== 1 || (configured !== "rust" && configured !== "go") ||
      typeof pendingActivation !== "boolean" || typeof crashes !== "number" ||
      !Number.isSafeInteger(crashes) || crashes < 0 ||
      (rolledBackAtMs !== null && (typeof rolledBackAtMs !== "number" || !Number.isFinite(rolledBackAtMs)))) {
      return null;
    }
    // A legacy Go preference has no crash marker. An actual rollback stays latched.
    return { v, configured: rolledBackAtMs === null ? "rust" : "go", pendingActivation, crashes, rolledBackAtMs };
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

function choose(deps: Dependencies): LaunchState {
  const fallback: LaunchState = {
    active: "go", effectiveBackend: "go", rolledBack: false, rolledBackAtMs: null, fellBackToGo: true,
  };
  let stored: RecordV1 | null;
  try {
    stored = deps.isDurable() ? read(deps.kv) : null;
  } catch {
    return fallback;
  }
  if (!stored) return fallback;
  if (stored.rolledBackAtMs !== null) {
    return { ...fallback, rolledBackAtMs: stored.rolledBackAtMs, rolledBack: true, fellBackToGo: false };
  }
  if (stored.pendingActivation) {
    const crashes = stored.crashes + 1;
    if (crashes >= PEN_TRANSPORT_CRASH_LIMIT) {
      const rolledBackAtMs = deps.now();
      write(deps.kv, { ...fresh, configured: "go", rolledBackAtMs });
      return { ...fallback, rolledBack: true, rolledBackAtMs, fellBackToGo: false };
    }
    if (!write(deps.kv, { ...fresh, crashes })) return fallback;
  }
  return { ...fallback, active: "rust", effectiveBackend: "rust", fellBackToGo: false };
}

export function penTransportLaunch(overrides?: Partial<Dependencies>): LaunchState {
  const existing = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (existing) return existing.state;
  const deps: Dependencies = {
    kv: defaultHotShellKvStore,
    isDurable: isDurableHotShellStorageAvailable,
    now: Date.now,
    setTimer: (cb, ms) => setTimeout(cb, ms),
    clearTimer: (timer) => clearTimeout(timer),
    ...overrides,
  };
  const state = choose(deps);
  slot.__GOAT_PEN_TRANSPORT_LAUNCH__ = { deps, state, phase: "idle", timer: null };
  return state;
}

/** Only a launch that has never submitted a Rust machine open may change its backend. */
export function freezePenTransportFallbackToGo(): void {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt?.phase === "idle" && rt.state.effectiveBackend === "rust") {
    rt.state = { ...rt.state, effectiveBackend: "go", fellBackToGo: true };
  }
}

/** Called immediately before native open. A background wake pins Rust without counting OS suspension as a crash. */
export function markPenTransportRustActivated(foreground = true): boolean {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (!rt || rt.state.effectiveBackend !== "rust") return false;
  if (rt.phase === "armed" || rt.phase === "healthy") return true;
  if (!foreground) {
    rt.phase = "background";
    return true;
  }
  const { kv, setTimer } = rt.deps;
  const stored = read(kv);
  if (!stored || stored.configured !== "rust" || !write(kv, { ...stored, pendingActivation: true })) {
    // If a background socket already exists, keep its owner. Retry the write on
    // the next foreground opportunity without opening a competing Go session.
    freezePenTransportFallbackToGo();
    return false;
  }
  rt.phase = "armed";
  rt.timer = setTimer(() => {
    if (slot.__GOAT_PEN_TRANSPORT_LAUNCH__ !== rt || rt.phase !== "armed") return;
    markPenTransportRustHealthy();
    // A busy database is not a crashed transport. Give the marker one more
    // chance to clear. Backgrounding cancels this retry and clears directly.
    if (rt.phase === "armed") {
      rt.timer = setTimer(markPenTransportRustHealthy, 1_000);
    }
  }, PEN_TRANSPORT_HEALTH_WINDOW_MS);
  return true;
}

export function markPenTransportRustHealthy(): void {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt?.phase !== "armed") return;
  if (rt.timer !== null) rt.deps.clearTimer(rt.timer);
  rt.timer = null;
  const stored = read(rt.deps.kv);
  if (stored?.configured === "rust" && stored.pendingActivation && write(rt.deps.kv, fresh)) {
    rt.phase = "healthy";
  }
}

export function notifyPenTransportAppForegrounded(): void {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt?.phase === "background") {
    markPenTransportRustActivated();
  } else if (rt?.phase === "armed" && rt.timer === null) {
    // Suspension cancelled the timer but storage rejected the healthy marker.
    // Retry on this wake only, leaving a running activation window alone.
    markPenTransportRustHealthy();
  }
}

export function notifyPenTransportAppBackgrounded(): void {
  markPenTransportRustHealthy();
}

export function resetPenTransportSwitchForTests(): void {
  const rt = slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
  if (rt && rt.timer !== null) rt.deps.clearTimer(rt.timer);
  delete slot.__GOAT_PEN_TRANSPORT_LAUNCH__;
}

registerHotShellStoreResetHook(resetPenTransportSwitchForTests);
