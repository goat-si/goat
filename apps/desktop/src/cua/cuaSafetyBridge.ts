// Coordinates desktop CUA safety guards (SessionLockGuard, powerSaveBlocker, global Esc fallback,
// host-verified permission polling, and readiness invalidation) with goat2-host over localhost HTTP.
import type { PowerSaveBlockMode } from "../app/DesktopPowerGuard.ts";
import {
  makeSessionLockGuard,
  subscribePowerMonitorEvent,
  type PowerMonitorLike,
  type PowerMonitorSessionEvent,
  type SessionLockSnapshot,
} from "./sessionLockGuard.ts";

export interface CuaHostTarget {
  readonly port: number;
  readonly token: string;
}

export interface CuaActivityState {
  readonly active: boolean;
  readonly emergencyStopped: boolean;
  readonly sessionLocked: boolean;
  readonly escapeTapAvailable: boolean;
}

export interface GlobalShortcutLike {
  register(accelerator: string, callback: () => void): boolean;
  unregister(accelerator: string): void;
  isRegistered?(accelerator: string): boolean;
}

export interface PowerGuardLike {
  set(key: string, mode: PowerSaveBlockMode | null, ownerId?: string | number): void;
}

export interface CuaSafetyPowerMonitor extends PowerMonitorLike {
  readonly getSystemIdleState?: ((idleThreshold: number) => string) | undefined;
}

export interface CuaSafetyBridgeDeps {
  readonly powerMonitor: CuaSafetyPowerMonitor;
  readonly globalShortcut: GlobalShortcutLike;
  readonly powerGuard: PowerGuardLike;
  readonly attachPowerMonitor?: boolean | undefined;
  readonly fetch?: typeof globalThis.fetch | undefined;
  readonly log?: ((line: string) => void) | undefined;
  readonly setTimer?: ((callback: () => void, delayMs: number) => unknown) | undefined;
  readonly clearTimer?: ((handle: unknown) => void) | undefined;
}

export interface CuaSafetyBridge {
  start(): void;
  handlePowerEvent(event: PowerMonitorSessionEvent): void;
  updateHost(target: CuaHostTarget | null): void;
  invalidateReadiness(): Promise<void>;
  checkPermissionGrant(permission: "accessibility" | "screen-recording"): Promise<boolean>;
  snapshot(): {
    readonly activity: CuaActivityState;
    readonly lock: SessionLockSnapshot;
    readonly escapeRegistered: boolean;
  };
  dispose(): void;
}

const POWER_HOLD_KEY = "cua-active";
const POWER_HOLD_OWNER = "cua-safety";
const ESCAPE_ACCELERATOR = "Escape";
const EMERGENCY_STOP_REASON = "Stopped computer use (Esc)";
const RECONNECT_BACKOFF_MS = [500, 1_000, 2_000, 5_000] as const;
const MAX_LINE_BUFFER_CHARS = 65_536;
const PERMISSION_CHECK_TIMEOUT_MS = 10_000;
const UNAVAILABLE_PERMISSION_STATES = new Set([
  "helper_unreachable",
  "driver_unavailable",
  "identity_unverified",
]);

const INACTIVE_STATE: CuaActivityState = {
  active: false,
  emergencyStopped: false,
  sessionLocked: false,
  escapeTapAvailable: true,
};

const MONITOR_EVENTS: readonly PowerMonitorSessionEvent[] = [
  "lock-screen",
  "unlock-screen",
  "suspend",
  "resume",
  "user-did-resign-active",
  "user-did-become-active",
];

function isLockEvent(event: PowerMonitorSessionEvent): boolean {
  return event === "lock-screen" || event === "user-did-resign-active" || event === "suspend";
}

function parseActivityState(line: string): CuaActivityState | null {
  try {
    const raw: unknown = JSON.parse(line);
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
    const record = raw as Record<string, unknown>;
    if (
      typeof record["active"] !== "boolean" ||
      typeof record["emergencyStopped"] !== "boolean" ||
      typeof record["sessionLocked"] !== "boolean" ||
      typeof record["escapeTapAvailable"] !== "boolean"
    ) {
      return null;
    }
    return {
      active: record["active"],
      emergencyStopped: record["emergencyStopped"],
      sessionLocked: record["sessionLocked"],
      escapeTapAvailable: record["escapeTapAvailable"],
    };
  } catch {
    return null;
  }
}

export function createCuaSafetyBridge(deps: CuaSafetyBridgeDeps): CuaSafetyBridge {
  const fetchFn = deps.fetch ?? globalThis.fetch;
  const log = deps.log ?? (() => {});
  const setTimer = deps.setTimer ?? ((cb, ms) => setTimeout(cb, ms));
  const clearTimer =
    deps.clearTimer ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>));

  const sessionLockGuard = makeSessionLockGuard();
  const guardHandlers = new Map<string, Set<() => void>>();
  const detachGuard = sessionLockGuard.attachPowerMonitor({
    on: (event, listener) => {
      const set = guardHandlers.get(event) ?? new Set<() => void>();
      set.add(listener);
      guardHandlers.set(event, set);
    },
    removeListener: (event, listener) => {
      guardHandlers.get(event)?.delete(listener);
    },
  });

  let host: CuaHostTarget | null = null;
  let activity: CuaActivityState = INACTIVE_STATE;
  let escapeRegistered = false;
  let started = false;
  let disposed = false;
  let streamGeneration = 0;
  let activeStreamAbort: AbortController | null = null;
  let reconnectTimer: unknown = null;
  let reconnectAttempt = 0;
  let detachMonitor: (() => void) | null = null;
  let lockSyncChain: Promise<void> = Promise.resolve();

  const postTo = async (
    target: CuaHostTarget,
    path: string,
    body?: Record<string, unknown>,
  ): Promise<void> => {
    if (disposed) return;
    try {
      const headers: Record<string, string> = { Authorization: `Bearer ${target.token}` };
      const init: RequestInit = { method: "POST", headers };
      if (body !== undefined) {
        headers["Content-Type"] = "application/json";
        init.body = JSON.stringify(body);
      }
      const res = await fetchFn(`http://127.0.0.1:${target.port}${path}`, init);
      if (!res.ok) log(`cua-safety: POST ${path} returned ${res.status}`);
    } catch (error) {
      if (!disposed) log(`cua-safety: POST ${path} failed: ${String(error)}`);
    }
  };

  const enqueueLockSync = (
    payload: {
      readonly locked: boolean;
      readonly reasons: readonly string[];
      readonly invalidateReadiness: true;
    },
    alsoInvalidateReadiness: boolean,
  ): void => {
    const target = host;
    const generation = streamGeneration;
    if (disposed || target === null) return;
    const run = async (): Promise<void> => {
      if (disposed || generation !== streamGeneration) return;
      await postTo(target, "/lifecycle/cua/session-lock", payload);
      if (alsoInvalidateReadiness && !disposed && generation === streamGeneration) {
        await postTo(target, "/lifecycle/cua/invalidate-readiness");
      }
    };
    lockSyncChain = lockSyncChain.then(run, run);
  };

  const unregisterEscape = (): void => {
    let shouldUnregister = escapeRegistered;
    if (!shouldUnregister) {
      try {
        shouldUnregister = deps.globalShortcut.isRegistered?.(ESCAPE_ACCELERATOR) === true;
      } catch {
        shouldUnregister = false;
      }
    }
    escapeRegistered = false;
    if (!shouldUnregister) return;
    try {
      deps.globalShortcut.unregister(ESCAPE_ACCELERATOR);
    } catch (error) {
      log(`cua-safety: failed to unregister ${ESCAPE_ACCELERATOR}: ${String(error)}`);
    }
  };

  const onEscapePressed = (): void => {
    unregisterEscape();
    activity = { ...activity, active: false, emergencyStopped: true };
    sessionLockGuard.setWatching(false);
    deps.powerGuard.set(POWER_HOLD_KEY, null, POWER_HOLD_OWNER);
    if (host !== null) {
      void postTo(host, "/lifecycle/cua/emergency-stop", { reason: EMERGENCY_STOP_REASON });
    }
  };

  const registerEscape = (): void => {
    if (escapeRegistered || disposed) return;
    try {
      escapeRegistered = deps.globalShortcut.register(ESCAPE_ACCELERATOR, onEscapePressed);
      if (!escapeRegistered) {
        log(`cua-safety: globalShortcut.register(${ESCAPE_ACCELERATOR}) returned false`);
      }
    } catch (error) {
      escapeRegistered = false;
      log(`cua-safety: failed to register ${ESCAPE_ACCELERATOR}: ${String(error)}`);
    }
  };

  const syncGuards = (): void => {
    const shouldGuard =
      !disposed && activity.active && !activity.emergencyStopped && !activity.sessionLocked;
    sessionLockGuard.setWatching(shouldGuard);
    const effectiveGuard = shouldGuard && !sessionLockGuard.snapshot().locked;
    deps.powerGuard.set(
      POWER_HOLD_KEY,
      effectiveGuard ? "prevent-display-sleep" : null,
      POWER_HOLD_OWNER,
    );
    if (effectiveGuard && !activity.escapeTapAvailable) registerEscape();
    else unregisterEscape();
  };

  const clearActiveState = (): void => {
    activity = INACTIVE_STATE;
    sessionLockGuard.setWatching(false);
    deps.powerGuard.set(POWER_HOLD_KEY, null, POWER_HOLD_OWNER);
    unregisterEscape();
  };

  const cancelReconnect = (): void => {
    if (reconnectTimer === null) return;
    clearTimer(reconnectTimer);
    reconnectTimer = null;
  };

  const abortStream = (): void => {
    if (activeStreamAbort === null) return;
    activeStreamAbort.abort();
    activeStreamAbort = null;
  };

  const applyLine = (rawLine: string): void => {
    const trimmed = rawLine.trim();
    if (trimmed.length === 0) return;
    const parsed = parseActivityState(trimmed);
    if (parsed === null) return;
    activity = parsed;
    syncGuards();
  };

  const scheduleReconnect = (generation: number): void => {
    if (disposed || generation !== streamGeneration || host === null) return;
    cancelReconnect();
    const index = Math.min(reconnectAttempt, RECONNECT_BACKOFF_MS.length - 1);
    const delayMs = RECONNECT_BACKOFF_MS[index] ?? 5_000;
    reconnectAttempt += 1;
    reconnectTimer = setTimer(() => {
      reconnectTimer = null;
      if (disposed || generation !== streamGeneration || host === null) return;
      void connectEvents(host, generation);
    }, delayMs);
  };

  const connectEvents = async (target: CuaHostTarget, generation: number): Promise<void> => {
    if (disposed || generation !== streamGeneration) return;
    abortStream();
    const controller = new AbortController();
    activeStreamAbort = controller;
    let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
    try {
      const response = await fetchFn(`http://127.0.0.1:${target.port}/lifecycle/cua/events`, {
        method: "GET",
        headers: {
          Authorization: `Bearer ${target.token}`,
          Accept: "application/x-ndjson",
        },
        signal: controller.signal,
      });
      if (disposed || generation !== streamGeneration) return;
      if (!response.ok || !response.body) {
        log(`cua-safety: events stream returned ${response.status}`);
        clearActiveState();
        scheduleReconnect(generation);
        return;
      }
      reconnectAttempt = 0;
      reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      for (;;) {
        const chunk = await reader.read();
        if (disposed || generation !== streamGeneration) return;
        if (chunk.done) break;
        buffer += decoder.decode(chunk.value, { stream: true });
        if (buffer.length > MAX_LINE_BUFFER_CHARS) {
          log("cua-safety: events stream line exceeded buffer limit; reconnecting");
          buffer = "";
          break;
        }
        let newlineIndex = buffer.indexOf("\n");
        while (newlineIndex !== -1) {
          applyLine(buffer.slice(0, newlineIndex));
          buffer = buffer.slice(newlineIndex + 1);
          newlineIndex = buffer.indexOf("\n");
        }
      }
      if (!disposed && generation === streamGeneration) applyLine(buffer);
      if (!disposed && generation === streamGeneration && !controller.signal.aborted) {
        clearActiveState();
        scheduleReconnect(generation);
      }
    } catch (error) {
      if (disposed || generation !== streamGeneration || controller.signal.aborted) return;
      log(`cua-safety: events stream dropped: ${String(error)}`);
      clearActiveState();
      scheduleReconnect(generation);
    } finally {
      try {
        await reader?.cancel();
      } catch {
        // Cancellation can fail when the stream has already errored.
      }
      try {
        reader?.releaseLock();
      } catch {
        // Reader already closed or released.
      }
      if (activeStreamAbort === controller) activeStreamAbort = null;
    }
  };

  const handlePowerEvent = (event: PowerMonitorSessionEvent): void => {
    if (disposed) return;
    for (const listener of guardHandlers.get(event) ?? []) listener();
    const snap = sessionLockGuard.snapshot();
    if (isLockEvent(event)) {
      deps.powerGuard.set(POWER_HOLD_KEY, null, POWER_HOLD_OWNER);
      unregisterEscape();
      enqueueLockSync(
        { locked: true, reasons: [...snap.reasons], invalidateReadiness: true },
        false,
      );
      return;
    }
    syncGuards();
    enqueueLockSync(
      { locked: snap.locked, reasons: [...snap.reasons], invalidateReadiness: true },
      true,
    );
  };

  return {
    start(): void {
      if (started || disposed) return;
      started = true;
      try {
        if (deps.powerMonitor.getSystemIdleState?.(1) === "locked") {
          sessionLockGuard.reportPoll({ screenLocked: true });
          const snap = sessionLockGuard.snapshot();
          if (host !== null) {
            enqueueLockSync(
              { locked: snap.locked, reasons: [...snap.reasons], invalidateReadiness: true },
              false,
            );
          }
        }
      } catch {
        // Ignore unsupported idle-state query.
      }
      if (deps.attachPowerMonitor === false) return;
      const unsubscribes = MONITOR_EVENTS.map((event) =>
        subscribePowerMonitorEvent(deps.powerMonitor, event, () => handlePowerEvent(event)),
      );
      detachMonitor = () => {
        for (const unsubscribe of unsubscribes) unsubscribe();
      };
    },

    handlePowerEvent,

    updateHost(target: CuaHostTarget | null): void {
      if (disposed) return;
      if (host?.port === target?.port && host?.token === target?.token) return;
      streamGeneration += 1;
      cancelReconnect();
      abortStream();
      reconnectAttempt = 0;
      host = target;
      if (target === null) {
        clearActiveState();
        return;
      }
      const generation = streamGeneration;
      void connectEvents(target, generation);
      const snap = sessionLockGuard.snapshot();
      enqueueLockSync(
        { locked: snap.locked, reasons: [...snap.reasons], invalidateReadiness: true },
        false,
      );
    },

    invalidateReadiness(): Promise<void> {
      return host === null ? Promise.resolve() : postTo(host, "/lifecycle/cua/invalidate-readiness");
    },

    async checkPermissionGrant(permission: "accessibility" | "screen-recording"): Promise<boolean> {
      const target = host;
      if (disposed || target === null) {
        throw new Error("Host unavailable for permission check");
      }
      const controller = new AbortController();
      const timer = setTimer(() => controller.abort(), PERMISSION_CHECK_TIMEOUT_MS);
      try {
        const res = await fetchFn(`http://127.0.0.1:${target.port}/lifecycle/cua/permissions`, {
          method: "GET",
          headers: { Authorization: `Bearer ${target.token}` },
          signal: controller.signal,
        });
        if (!res.ok) throw new Error(`Host permission check returned ${res.status}`);
        const raw: unknown = await res.json();
        if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
          throw new Error("Host permission check returned invalid JSON");
        }
        const record = raw as Record<string, unknown>;
        const state = record["state"];
        const accessibility = record["accessibility"];
        const screenRecording = record["screenRecording"];
        if (
          typeof state !== "string" ||
          typeof accessibility !== "string" ||
          typeof screenRecording !== "string"
        ) {
          throw new Error("Host permission check missing required status fields");
        }
        if (UNAVAILABLE_PERMISSION_STATES.has(state)) {
          throw new Error(`Helper unavailable: ${state}`);
        }
        const grant = permission === "accessibility" ? accessibility : screenRecording;
        if (grant === "granted") return true;
        if (grant === "missing") return false;
        throw new Error(`Helper permission state unknown: ${grant}`);
      } finally {
        clearTimer(timer);
      }
    },

    snapshot() {
      return { activity, lock: sessionLockGuard.snapshot(), escapeRegistered };
    },

    dispose(): void {
      if (disposed) return;
      disposed = true;
      streamGeneration += 1;
      cancelReconnect();
      abortStream();
      host = null;
      detachMonitor?.();
      detachMonitor = null;
      detachGuard();
      clearActiveState();
    },
  };
}
