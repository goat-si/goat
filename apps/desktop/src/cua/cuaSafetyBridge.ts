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

export type EscapeStopDiagnosticCode =
  | "native_tap"
  | "global_shortcut_active"
  | "inactive"
  | "windows_global_escape_disabled"
  | "wayland_global_escape_unsupported"
  | "global_shortcut_register_failed";

export interface EscapeStopCapability {
  readonly globalEscapeSupported: boolean;
  readonly escapeRegistered: boolean;
  readonly nativeTapAvailable: boolean;
  readonly reason: EscapeStopDiagnosticCode;
  readonly accelerator?: string | null;
  readonly diagnostic: string | null;
}

export interface CuaSafetyBridgeDeps {
  readonly powerMonitor: CuaSafetyPowerMonitor;
  readonly globalShortcut: GlobalShortcutLike;
  readonly powerGuard: PowerGuardLike;
  readonly attachPowerMonitor?: boolean | undefined;
  readonly platform?: NodeJS.Platform | undefined;
  readonly env?: Readonly<Record<string, string | undefined>> | undefined;
  readonly onEscapeCapabilityChange?: ((capability: EscapeStopCapability) => void) | undefined;
  readonly onActivityChange?: ((activity: CuaActivityState) => void) | undefined;
  readonly fetch?: typeof globalThis.fetch | undefined;
  readonly log?: ((line: string) => void) | undefined;
  readonly setTimer?: ((callback: () => void, delayMs: number) => unknown) | undefined;
  readonly clearTimer?: ((handle: unknown) => void) | undefined;
  /** Bounded timeout (ms) for localhost POST requests such as emergency-stop (default: 5000ms). */
  readonly postTimeoutMs?: number | undefined;
}

export interface CuaSafetyBridge {
  start(): void;
  handlePowerEvent(event: PowerMonitorSessionEvent): void;
  reconcileIdleState(): boolean;
  updateHost(target: CuaHostTarget | null): void;
  invalidateReadiness(): Promise<void>;
  teardownForDisabled(): Promise<boolean>;
  emergencyStop(reason?: string): Promise<boolean>;
  checkPermissionGrant(permission: "accessibility" | "screen-recording"): Promise<boolean>;
  requestPermissionPrompt(): Promise<unknown>;
  snapshot(): {
    readonly activity: CuaActivityState;
    readonly lock: SessionLockSnapshot;
    readonly escapeRegistered: boolean;
    readonly globalEscapeSupported: boolean;
    readonly escapeCapability: EscapeStopCapability;
  };
  dispose(): void;
}

const POWER_HOLD_KEY = "cua-active";
const POWER_HOLD_OWNER = "cua-safety";
// Never grab bare "Escape" globally (it disrupts editors, browsers, modals, and agent apps)
// and never register macOS Cmd+Option+Esc (Force Quit). Use non-conflicting panic chords only.
const PANIC_CHORD_ACCELERATORS = ["CommandOrControl+Shift+Escape", "Control+Alt+."] as const;
const EMERGENCY_STOP_REASON = "Stopped computer use";
const RECONNECT_BACKOFF_MS = [500, 1_000, 2_000, 5_000] as const;
const MAX_LINE_BUFFER_CHARS = 65_536;
const POST_TIMEOUT_MS = 5_000;
const PERMISSION_CHECK_TIMEOUT_MS = 10_000;
const PERMISSION_REQUEST_TIMEOUT_MS = 15_000;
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

export function isLinuxWaylandSession(
  platform: NodeJS.Platform = process.platform,
  env: Readonly<Record<string, string | undefined>> = process.env,
): boolean {
  if (platform !== "linux") return false;
  const sessionType = env["XDG_SESSION_TYPE"]?.trim().toLowerCase() ?? "";
  if (sessionType === "wayland") return true;
  if (sessionType === "x11") return false;
  return Boolean(env["WAYLAND_DISPLAY"]?.trim());
}

export function evaluateEscapeCapability(params: {
  readonly platform: NodeJS.Platform;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly activity: CuaActivityState;
  readonly effectiveGuard: boolean;
  readonly escapeRegistered: boolean;
  readonly registrationFailed: boolean;
  readonly registeredAccelerator?: string | null;
}): EscapeStopCapability {
  const { platform, env, activity, effectiveGuard, escapeRegistered, registrationFailed, registeredAccelerator = null } = params;
  const wayland = isLinuxWaylandSession(platform, env);

  if (activity.escapeTapAvailable) {
    return {
      globalEscapeSupported: true,
      escapeRegistered: false,
      nativeTapAvailable: true,
      reason: effectiveGuard ? "native_tap" : "inactive",
      accelerator: null,
      diagnostic: null,
    };
  }

  if (wayland) {
    return {
      globalEscapeSupported: false,
      escapeRegistered: false,
      nativeTapAvailable: false,
      reason: "wayland_global_escape_unsupported",
      accelerator: null,
      diagnostic:
        "Global stop shortcut is unavailable on Linux Wayland; use the tray or GOAT Stop button.",
    };
  }

  if (!effectiveGuard) {
    return {
      globalEscapeSupported: !registrationFailed,
      escapeRegistered: false,
      nativeTapAvailable: false,
      reason: registrationFailed ? "global_shortcut_register_failed" : "inactive",
      accelerator: null,
      diagnostic: registrationFailed
        ? "Global stop shortcut registration failed; use the tray or GOAT Stop button."
        : null,
    };
  }

  if (escapeRegistered) {
    return {
      globalEscapeSupported: true,
      escapeRegistered: true,
      nativeTapAvailable: false,
      reason: "global_shortcut_active",
      accelerator: registeredAccelerator ?? PANIC_CHORD_ACCELERATORS[0],
      diagnostic: null,
    };
  }

  return {
    globalEscapeSupported: false,
    escapeRegistered: false,
    nativeTapAvailable: false,
    reason: "global_shortcut_register_failed",
    accelerator: null,
    diagnostic:
      "Global stop shortcut registration failed; use the tray or GOAT Stop button.",
  };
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
  const platform = deps.platform ?? process.platform;
  const env = deps.env ?? process.env;
  const fetchFn = deps.fetch ?? globalThis.fetch;
  const log = deps.log ?? (() => {});
  const setTimer = deps.setTimer ?? ((cb, ms) => setTimeout(cb, ms));
  const clearTimer =
    deps.clearTimer ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  const postTimeoutMs = Math.max(1, deps.postTimeoutMs ?? POST_TIMEOUT_MS);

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
  let registeredAccelerator: string | null = null;
  let escapeRegistrationFailed = false;
  let lastLoggedEscapeReason: EscapeStopDiagnosticCode | null = null;
  let lastCapability: EscapeStopCapability = evaluateEscapeCapability({
    platform,
    env,
    activity: INACTIVE_STATE,
    effectiveGuard: false,
    escapeRegistered: false,
    registrationFailed: false,
  });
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
    timeoutMs: number = postTimeoutMs,
  ): Promise<boolean> => {
    if (disposed) return false;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const headers: Record<string, string> = { Authorization: `Bearer ${target.token}` };
      const init: RequestInit = { method: "POST", headers, signal: controller.signal };
      if (body !== undefined) {
        headers["Content-Type"] = "application/json";
        init.body = JSON.stringify(body);
      }
      const timeoutPromise = new Promise<never>((_resolve, reject) => {
        timer = setTimeout(() => {
          controller.abort();
          reject(new Error(`POST ${path} timed out after ${timeoutMs}ms`));
        }, timeoutMs);
        timer.unref?.();
      });
      const fetchPromise = Promise.resolve().then(() =>
        fetchFn(`http://127.0.0.1:${target.port}${path}`, init),
      );
      // Avoid unhandled rejection if timeout fires first and fetchFn rejects asynchronously on abort.
      fetchPromise.catch(() => undefined);
      const res = await Promise.race([fetchPromise, timeoutPromise]);
      if (!res.ok) {
        log(`cua-safety: POST ${path} returned ${res.status}`);
        return false;
      }
      return true;
    } catch (error) {
      if (!disposed) log(`cua-safety: POST ${path} failed: ${String(error)}`);
      return false;
    } finally {
      if (timer !== undefined) clearTimeout(timer);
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

  const candidateAccelerators = (): ReadonlyArray<string> => PANIC_CHORD_ACCELERATORS;

  const unregisterEscape = (): void => {
    const targets = new Set<string>();
    if (registeredAccelerator !== null) targets.add(registeredAccelerator);
    for (const acc of candidateAccelerators()) {
      try {
        if (deps.globalShortcut.isRegistered?.(acc) === true) targets.add(acc);
      } catch {
        // Ignore query error on shutdown.
      }
    }
    if (escapeRegistered && targets.size === 0) {
      targets.add(PANIC_CHORD_ACCELERATORS[0]);
    }
    escapeRegistered = false;
    registeredAccelerator = null;
    for (const acc of targets) {
      try {
        deps.globalShortcut.unregister(acc);
      } catch (error) {
        log(`cua-safety: failed to unregister ${acc}: ${String(error)}`);
      }
    }
  };

  const updateCapability = (effectiveGuard: boolean): void => {
    const next = evaluateEscapeCapability({
      platform,
      env,
      activity,
      effectiveGuard,
      escapeRegistered,
      registrationFailed: escapeRegistrationFailed,
      registeredAccelerator,
    });
    if (
      next.globalEscapeSupported === lastCapability.globalEscapeSupported &&
      next.escapeRegistered === lastCapability.escapeRegistered &&
      next.nativeTapAvailable === lastCapability.nativeTapAvailable &&
      next.reason === lastCapability.reason
    ) {
      return;
    }
    lastCapability = next;
    if (!next.globalEscapeSupported && next.diagnostic && lastLoggedEscapeReason !== next.reason) {
      lastLoggedEscapeReason = next.reason;
      log(`cua-safety: ${next.reason}: ${next.diagnostic}`);
    } else if (next.globalEscapeSupported) {
      lastLoggedEscapeReason = null;
    }
    deps.onEscapeCapabilityChange?.(next);
  };

  const setActivity = (next: CuaActivityState): void => {
    const changed =
      next.active !== activity.active ||
      next.emergencyStopped !== activity.emergencyStopped ||
      next.sessionLocked !== activity.sessionLocked ||
      next.escapeTapAvailable !== activity.escapeTapAvailable;
    activity = next;
    if (changed) deps.onActivityChange?.(next);
  };

  const onEscapePressed = (): void => {
    unregisterEscape();
    setActivity({ ...activity, active: false, emergencyStopped: true });
    sessionLockGuard.setWatching(false);
    deps.powerGuard.set(POWER_HOLD_KEY, null, POWER_HOLD_OWNER);
    updateCapability(false);
    if (host !== null) {
      void postTo(host, "/lifecycle/cua/emergency-stop", { reason: EMERGENCY_STOP_REASON });
    }
  };

  const canUseGlobalEscapeFallback = (): boolean => !isLinuxWaylandSession(platform, env);

  const registerEscape = (): void => {
    if (escapeRegistered || disposed) return;
    if (!canUseGlobalEscapeFallback()) {
      escapeRegistrationFailed = false;
      return;
    }
    for (const acc of candidateAccelerators()) {
      try {
        if (deps.globalShortcut.register(acc, onEscapePressed)) {
          escapeRegistered = true;
          registeredAccelerator = acc;
          escapeRegistrationFailed = false;
          return;
        }
        log(`cua-safety: globalShortcut.register(${acc}) returned false`);
      } catch (error) {
        log(`cua-safety: failed to register ${acc}: ${String(error)}`);
      }
    }
    escapeRegistered = false;
    registeredAccelerator = null;
    escapeRegistrationFailed = true;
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
    if (effectiveGuard && !activity.escapeTapAvailable) {
      registerEscape();
    } else {
      escapeRegistrationFailed = false;
      unregisterEscape();
    }
    updateCapability(effectiveGuard);
  };

  const clearActiveState = (): void => {
    setActivity(INACTIVE_STATE);
    escapeRegistrationFailed = false;
    sessionLockGuard.setWatching(false);
    deps.powerGuard.set(POWER_HOLD_KEY, null, POWER_HOLD_OWNER);
    unregisterEscape();
    updateCapability(false);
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
    setActivity(parsed);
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
      let buffer: string[] = [];
      let bufferLength = 0;
      for (;;) {
        const chunk = await reader.read();
        if (disposed || generation !== streamGeneration) return;
        if (chunk.done) break;
        const decoded = decoder.decode(chunk.value, { stream: true });
        buffer.push(decoded);
        bufferLength += decoded.length;
        if (bufferLength > MAX_LINE_BUFFER_CHARS) {
          log("cua-safety: events stream line exceeded buffer limit; reconnecting");
          buffer = [];
          break;
        }
        if (decoded.includes("\n")) {
          const lines = buffer.join("").split("\n");
          const remainder = lines.pop() ?? "";
          for (const line of lines) applyLine(line);
          buffer = [remainder];
          bufferLength = remainder.length;
        }
      }
      if (!disposed && generation === streamGeneration) applyLine(buffer.join(""));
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
      updateCapability(false);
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

  const reconcileIdleState = (): boolean => {
    if (disposed) return false;
    try {
      const idleState = deps.powerMonitor.getSystemIdleState?.(1);
      if (idleState !== "locked" && idleState !== "active" && idleState !== "idle") {
        return false;
      }
      const prev = sessionLockGuard.snapshot();
      const isLocked = idleState === "locked";
      const next = sessionLockGuard.reportPoll({ screenLocked: isLocked });
      const changed =
        prev.locked !== next.locked ||
        prev.reasons.length !== next.reasons.length ||
        prev.reasons.some((r, i) => next.reasons[i] !== r);
      if (!changed) return false;
      if (next.locked) {
        deps.powerGuard.set(POWER_HOLD_KEY, null, POWER_HOLD_OWNER);
        unregisterEscape();
        updateCapability(false);
        if (host !== null) {
          enqueueLockSync(
            { locked: true, reasons: [...next.reasons], invalidateReadiness: true },
            false,
          );
        }
      } else {
        syncGuards();
        if (host !== null) {
          enqueueLockSync(
            { locked: false, reasons: [...next.reasons], invalidateReadiness: true },
            true,
          );
        }
      }
      return true;
    } catch {
      return false;
    }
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
    reconcileIdleState,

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

    async invalidateReadiness(): Promise<void> {
      if (host !== null) await postTo(host, "/lifecycle/cua/invalidate-readiness");
    },

    /** Immediate teardown when the Computer Use feature toggle turns OFF. */
    async teardownForDisabled(): Promise<boolean> {
      clearActiveState();
      const target = host;
      if (disposed || target === null) return true;
      return postTo(target, "/lifecycle/cua/emergency-stop", { reason: "computer_use_disabled" });
    },

    /** B-F13: Direct HTTP emergency stop via /lifecycle/cua/emergency-stop (no redundant WS feed). */
    async emergencyStop(reason = EMERGENCY_STOP_REASON): Promise<boolean> {
      const target = host;
      if (disposed || target === null) return false;
      const ok = await postTo(target, "/lifecycle/cua/emergency-stop", { reason });
      if (ok) {
        unregisterEscape();
        setActivity({ ...activity, active: false, emergencyStopped: true });
        sessionLockGuard.setWatching(false);
        deps.powerGuard.set(POWER_HOLD_KEY, null, POWER_HOLD_OWNER);
        updateCapability(false);
      }
      return ok;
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

    /** Settings Allow: the host has its computer use helper raise macOS's prompts (JSON body). */
    async requestPermissionPrompt(): Promise<unknown> {
      const target = host;
      if (disposed || target === null) throw new Error("Host unavailable for permission request");
      const controller = new AbortController();
      const timer = setTimer(() => controller.abort(), PERMISSION_REQUEST_TIMEOUT_MS);
      try {
        const res = await fetchFn(`http://127.0.0.1:${target.port}/lifecycle/cua/permissions/request`, {
          method: "POST",
          headers: { Authorization: `Bearer ${target.token}` },
          signal: controller.signal,
        });
        if (!res.ok) throw new Error(`Host permission request returned ${res.status}`);
        return await res.json();
      } finally {
        clearTimer(timer);
      }
    },

    snapshot() {
      return {
        activity,
        lock: sessionLockGuard.snapshot(),
        escapeRegistered,
        globalEscapeSupported: lastCapability.globalEscapeSupported,
        escapeCapability: lastCapability,
      };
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
