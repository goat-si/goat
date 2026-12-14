import {
  RECONNECT_BASE_DELAY_MS,
  RECONNECT_HEALTHY_RESET_MS,
  RECONNECT_MAX_DELAY_MS,
  createReconnectBackoff,
  foldMachineInterest,
  fullJitterBackoffMs,
  type ReconnectBackoffController,
} from "@goat2/client";

export {
  RECONNECT_BASE_DELAY_MS,
  RECONNECT_HEALTHY_RESET_MS,
  RECONNECT_MAX_DELAY_MS,
  createReconnectBackoff,
  fullJitterBackoffMs,
  type ReconnectBackoffController,
};

export const MAX_ACTIVE_MOBILE_SOCKETS = 2;
/**
 * Extra sockets a resume race may hold on top of {@link MAX_ACTIVE_MOBILE_SOCKETS}: one
 * replacement dialed beside a resumed socket that has not answered yet. Never more.
 */
export const MAX_RACING_MOBILE_SOCKETS = 1;
export const DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS = 60_000;
export const DIRECT_SOCKET_LAN_IDLE_CLOSE_MS = 300_000;
export const DIRECT_SOCKET_SWITCH_GRACE_MS = 15_000;
export const DIRECT_SOCKET_BACKGROUND_CLOSE_MS = 30_000;
/**
 * Android pauses JS timers with the host, so background closes also run on the native background marks
 * (GoatPen "onBackgroundQuiesce"). A mark and the JS arm come from the same pause a few milliseconds apart: a
 * deadline this close counts as reached.
 */
export const NATIVE_BACKGROUND_MARK_TOLERANCE_MS = 1_000;
/**
 * How long a background release or close confirms after its deadline before it acts. iOS suspends JS in the
 * background and restarts its timers before React Native reports "active", so a background deadline often runs at the
 * moment of the return: an "active" event inside this window cancels it, a real background stay still runs it.
 */
export const MOBILE_RESUME_SETTLE_MS = 3_000;
export const PEN_OVER_CAP_CLOSE_CODE = 4430;
export const PEN_OVER_CAP_ERROR_CODE = "ERR_PEN_OVER_CAP";
export const PEN_OVER_CAP_BACKOFF_MS = 60_000;
export const MAX_GOVERNED_PEN_SOCKET_NODES = 256;

export function isPenOverCapError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const code = (error as { readonly code?: unknown }).code;
  if (code === PEN_OVER_CAP_ERROR_CODE) return true;
  const message = (error as { readonly message?: unknown }).message;
  return typeof message === "string" && message.startsWith(`${PEN_OVER_CAP_ERROR_CODE}:`);
}

export function isPenOverCapClose(code: number, reason?: string): boolean {
  return (
    code === PEN_OVER_CAP_CLOSE_CODE ||
    (typeof reason === "string" &&
      (reason === PEN_OVER_CAP_ERROR_CODE || reason.startsWith(`${PEN_OVER_CAP_ERROR_CODE}:`)))
  );
}

export type MobileSocketRole = "home" | "direct";
export type MobileSocketRouteKind = "lan" | "relay";
export type MobileMachineInterestLevel = "visible" | "focus" | "summary";
export type MobileAppForegroundState = "active" | "inactive" | "background";

export interface GovernedMachineRef {
  readonly nodeId: string;
  readonly name: string;
}

export interface AcquireMobileSocketInput {
  readonly socketId: string;
  readonly nodeId: string;
  readonly role?: MobileSocketRole;
  readonly routeKind: MobileSocketRouteKind;
  readonly close: () => void;
  /**
   * The socket races the slot's current socket for the same machine (resume race). It does not
   * evict that socket: it waits beside it and takes the slot when that socket releases it. A new
   * racer closes an older one, so at most {@link MAX_RACING_MOBILE_SOCKETS} exists.
   */
  readonly racing?: boolean;
}

export interface MobileSocketLease {
  readonly slot: MobileSocketRole;
  readonly socketId: string;
  readonly nodeId: string;
  readonly touch: () => void;
  readonly release: () => void;
}

export interface MobileSocketGovernorHooks {
  readonly onOpenMachine?: (machine: GovernedMachineRef) => void;
  readonly onMachineInterest?: (
    machine: GovernedMachineRef,
    level: MobileMachineInterestLevel,
  ) => void;
  readonly onSocketEvicted?: (info: {
    readonly slot: MobileSocketRole;
    readonly socketId: string;
    readonly nodeId: string;
    readonly reason: "replaced" | "idle" | "switch-grace" | "background";
  }) => void;
  readonly random?: () => number;
  readonly now?: () => number;
}

export interface MobileSocketGovernorSnapshot {
  readonly homeNodeId: string | null;
  readonly focusedNodeId: string | null;
  readonly visibleNodeIds: ReadonlyArray<string>;
  readonly activeSocketCount: number;
  readonly homeSocket: { readonly socketId: string; readonly nodeId: string; readonly routeKind: MobileSocketRouteKind } | null;
  readonly directSocket: { readonly socketId: string; readonly nodeId: string; readonly routeKind: MobileSocketRouteKind } | null;
  readonly racingSocket: {
    readonly slot: MobileSocketRole;
    readonly socketId: string;
    readonly nodeId: string;
    readonly routeKind: MobileSocketRouteKind;
  } | null;
  readonly appState: MobileAppForegroundState;
}

interface ActiveSlotEntry {
  readonly slot: MobileSocketRole;
  readonly socketId: string;
  readonly nodeId: string;
  readonly routeKind: MobileSocketRouteKind;
  readonly close: () => void;
}

export interface MobileSocketGovernor {
  readonly setHomeMachine: (nodeId: string | null) => void;
  readonly acquireSocket: (input: AcquireMobileSocketInput) => MobileSocketLease;
  readonly focusMachine: (machine: GovernedMachineRef | null) => void;
  readonly setVisibleMachines: (machines: ReadonlyArray<GovernedMachineRef>) => void;
  readonly onAppStateChange: (state: MobileAppForegroundState) => void;
  /** A native background mark: runs a background close whose deadline passed while JS timers were paused. */
  readonly onBackgroundQuiesce: () => void;
  readonly getBackoff: (nodeId: string) => ReconnectBackoffController;
  readonly recordOverCap: (nodeId: string, retryAfterMs?: number) => number;
  readonly getOverCapUntilMs: (nodeId: string) => number | null;
  readonly getReconnectDelayMs: (nodeId: string) => number;
  readonly onNetworkPathChanged: () => void;
  readonly getActiveSocketCount: () => number;
  readonly getActiveNodeIds: () => ReadonlyArray<string>;
  readonly getSnapshot: () => MobileSocketGovernorSnapshot;
  readonly dispose: () => void;
}

export function idleCloseMsForRoute(routeKind: MobileSocketRouteKind): number {
  return routeKind === "lan"
    ? DIRECT_SOCKET_LAN_IDLE_CLOSE_MS
    : DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS;
}

/**
 * Enforces the 30-host hybrid mobile topology:
 * - Hard cap: `active_mobile_sockets <= 2` (Socket #1 persistent Home/Hub + max 1 ephemeral Direct Pen 2 upgrade).
 * - Direct Socket #2 idle timers: 60s relay / 300s LAN, 15s grace on machine switch, 30s in background.
 * - Machine-interest coordination (`visible` / `focus` / `summary`) and `open_machine`.
 * - Full Jitter reconnect backoff per machine reset ONLY after >= 30s healthy uptime.
 * - Zero 60s N-way `checkBetterRoutes` polling loops.
 */
export function createMobileSocketGovernor(
  hooks: MobileSocketGovernorHooks = {},
): MobileSocketGovernor {
  let homeNodeId: string | null = null;
  let focusedMachine: GovernedMachineRef | null = null;
  const visibleMachines = new Map<string, GovernedMachineRef>();
  const backoffs = new Map<string, ReconnectBackoffController>();
  const overCapUntilByNode = new Map<string, number>();
  const nowFn = hooks.now ?? (() => Date.now());

  let homeSlot: ActiveSlotEntry | null = null;
  let directSlot: ActiveSlotEntry | null = null;
  let racer: ActiveSlotEntry | null = null;
  let directCloseTimer: ReturnType<typeof setTimeout> | null = null;
  let directTimerReason: "idle" | "switch-grace" | "background" | null = null;
  let directCloseDeadlineMs = 0;
  let directLastActivityAtMs = 0;
  let appState: MobileAppForegroundState = "active";

  const clearDirectTimer = () => {
    if (directCloseTimer !== null) {
      clearTimeout(directCloseTimer);
      directCloseTimer = null;
    }
    directTimerReason = null;
  };

  const closeRacer = (slot?: MobileSocketRole) => {
    const entry = racer;
    if (entry === null || (slot !== undefined && entry.slot !== slot)) return;
    racer = null;
    try {
      entry.close();
    } catch {
      // Best-effort teardown.
    }
  };

  const closeSlot = (
    slot: MobileSocketRole,
    reason: "replaced" | "idle" | "switch-grace" | "background",
  ) => {
    // Whatever closes a slot's socket also ends a race for that slot.
    closeRacer(slot);
    const entry = slot === "home" ? homeSlot : directSlot;
    if (entry === null) return;
    if (slot === "home") {
      homeSlot = null;
    } else {
      clearDirectTimer();
      directSlot = null;
      if (
        (reason === "idle" || reason === "background") &&
        focusedMachine !== null &&
        focusedMachine.nodeId === entry.nodeId
      ) {
        const previous = focusedMachine;
        focusedMachine = null;
        emitInterest(previous, unfocusedLevel(previous.nodeId));
      }
    }
    hooks.onSocketEvicted?.({
      slot: entry.slot,
      socketId: entry.socketId,
      nodeId: entry.nodeId,
      reason,
    });
    try {
      entry.close();
    } catch {
      // Best-effort teardown.
    }
  };

  const scheduleDirectClose = (
    delayMs: number,
    reason: "idle" | "switch-grace" | "background",
  ) => {
    clearDirectTimer();
    if (directSlot === null) return;
    const targetSocketId = directSlot.socketId;
    directTimerReason = reason;
    directLastActivityAtMs = nowFn();
    directCloseDeadlineMs = directLastActivityAtMs + delayMs;
    // A background close confirms once after the settle window; a second run closes.
    let deferredForResume = false;
    const arm = (waitMs: number) => {
      directCloseTimer = setTimeout(() => {
        directCloseTimer = null;
        if (directSlot === null || directSlot.socketId !== targetSocketId) return;
        if (reason === "background") {
          const nowMs = nowFn();
          if (!deferredForResume) {
            // iOS restarts JS timers before it reports "active", so this run is often the return itself. Confirm
            // once after the settle window: the "active" event re-arms the idle timer, a real background closes.
            deferredForResume = true;
            directCloseDeadlineMs = nowMs + MOBILE_RESUME_SETTLE_MS;
            arm(MOBILE_RESUME_SETTLE_MS);
            return;
          }
        }
        if (reason === "idle") {
          const remaining = directLastActivityAtMs + delayMs - nowFn();
          if (remaining > 0) {
            arm(remaining);
            return;
          }
        }
        closeSlot("direct", reason);
      }, waitMs);
    };
    arm(delayMs);
  };

  const armDirectIdleTimer = () => {
    if (directSlot === null) return;
    if (appState === "background") {
      scheduleDirectClose(DIRECT_SOCKET_BACKGROUND_CLOSE_MS, "background");
      return;
    }
    if (focusedMachine !== null && focusedMachine.nodeId !== directSlot.nodeId) {
      scheduleDirectClose(DIRECT_SOCKET_SWITCH_GRACE_MS, "switch-grace");
      return;
    }
    scheduleDirectClose(idleCloseMsForRoute(directSlot.routeKind), "idle");
  };

  /** The slot's socket released it on its own close: a waiting racer for that slot takes it. */
  const promoteRacer = (slot: MobileSocketRole) => {
    const entry = racer;
    if (entry === null || entry.slot !== slot) return;
    racer = null;
    if (slot === "home") {
      homeSlot = entry;
    } else {
      directSlot = entry;
      armDirectIdleTimer();
    }
  };

  const emitInterest = (machine: GovernedMachineRef, level: MobileMachineInterestLevel) => {
    hooks.onMachineInterest?.(machine, level);
  };

  /** A machine that loses focus keeps the level of what still holds it: visible while listed, else summary. */
  const unfocusedLevel = (nodeId: string): MobileMachineInterestLevel =>
    foldMachineInterest(visibleMachines.has(nodeId) ? ["visible"] : []);

  const isProtectedNode = (nodeId: string): boolean =>
    nodeId === homeNodeId ||
    nodeId === focusedMachine?.nodeId ||
    nodeId === homeSlot?.nodeId ||
    nodeId === directSlot?.nodeId ||
    nodeId === racer?.nodeId;

  const setBoundedNodeEntry = <V>(map: Map<string, V>, nodeId: string, value: V): void => {
    if (map.has(nodeId)) {
      map.delete(nodeId);
    } else if (map.size >= MAX_GOVERNED_PEN_SOCKET_NODES) {
      for (const candidate of map.keys()) {
        if (!isProtectedNode(candidate)) {
          map.delete(candidate);
          break;
        }
      }
    }
    map.set(nodeId, value);
  };

  const getBackoff = (nodeId: string): ReconnectBackoffController => {
    let controller = backoffs.get(nodeId);
    if (controller === undefined) {
      controller = createReconnectBackoff({
        ...(hooks.random !== undefined ? { random: hooks.random } : {}),
        ...(hooks.now !== undefined ? { now: hooks.now } : {}),
      });
    }
    setBoundedNodeEntry(backoffs, nodeId, controller);
    return controller;
  };

  const resolveSlot = (nodeId: string, explicitRole?: MobileSocketRole): MobileSocketRole => {
    if (explicitRole !== undefined) return explicitRole;
    if (homeNodeId !== null) {
      return nodeId === homeNodeId ? "home" : "direct";
    }
    if (homeSlot === null || homeSlot.nodeId === nodeId) {
      return "home";
    }
    return "direct";
  };

  return {
    setHomeMachine: (nodeId) => {
      homeNodeId = nodeId;
      // If a direct socket is open for the machine that is now Home, close it so Home owns the slot.
      if (nodeId !== null && directSlot !== null && directSlot.nodeId === nodeId) {
        closeSlot("direct", "replaced");
      }
    },

    acquireSocket: (input) => {
      const slot = resolveSlot(input.nodeId, input.role);
      const holder = slot === "home" ? homeSlot : directSlot;
      if (
        input.racing === true &&
        holder !== null &&
        holder.socketId !== input.socketId &&
        holder.nodeId === input.nodeId
      ) {
        if (racer !== null && racer.socketId !== input.socketId) closeRacer();
        racer = {
          slot,
          socketId: input.socketId,
          nodeId: input.nodeId,
          routeKind: input.routeKind,
          close: input.close,
        };
      } else if (slot === "home") {
        if (
          directSlot !== null &&
          directSlot.nodeId === input.nodeId &&
          directSlot.socketId !== input.socketId
        ) {
          closeSlot("direct", "replaced");
        }
        if (homeSlot !== null && homeSlot.socketId !== input.socketId) {
          closeSlot("home", "replaced");
        }
        homeSlot = {
          slot: "home",
          socketId: input.socketId,
          nodeId: input.nodeId,
          routeKind: input.routeKind,
          close: input.close,
        };
        if (homeNodeId === null) {
          homeNodeId = input.nodeId;
        }
      } else {
        // Hard cap: at most 1 direct socket (Socket #2). Evict previous direct socket BEFORE taking slot.
        if (directSlot !== null && directSlot.socketId !== input.socketId) {
          closeSlot("direct", "replaced");
        }
        directSlot = {
          slot: "direct",
          socketId: input.socketId,
          nodeId: input.nodeId,
          routeKind: input.routeKind,
          close: input.close,
        };
        armDirectIdleTimer();
      }

      const touch = () => {
        if (slot !== "direct" || directSlot === null || directSlot.socketId !== input.socketId) {
          return;
        }
        // Coalesce idle-timer touches to an O(1) timestamp bump when the idle timer is already
        // armed, avoiding clearTimeout+setTimeout churn on every inbound/outbound stream frame.
        if (
          appState !== "background" &&
          (focusedMachine === null || focusedMachine.nodeId === directSlot.nodeId) &&
          directTimerReason === "idle" &&
          directCloseTimer !== null
        ) {
          directLastActivityAtMs = nowFn();
          return;
        }
        armDirectIdleTimer();
      };

      const release = () => {
        if (racer !== null && racer.socketId === input.socketId) {
          racer = null;
          return;
        }
        if (slot === "home") {
          if (homeSlot !== null && homeSlot.socketId === input.socketId) {
            homeSlot = null;
            promoteRacer("home");
          }
        } else if (directSlot !== null && directSlot.socketId === input.socketId) {
          clearDirectTimer();
          directSlot = null;
          promoteRacer("direct");
        }
      };

      return { slot, socketId: input.socketId, nodeId: input.nodeId, touch, release };
    },

    focusMachine: (machine) => {
      const previous = focusedMachine;
      if (previous !== null && machine !== null && previous.nodeId === machine.nodeId) {
        if (directSlot !== null && directSlot.nodeId === machine.nodeId) {
          armDirectIdleTimer();
        }
        return;
      }

      if (previous !== null) {
        emitInterest(previous, unfocusedLevel(previous.nodeId));
      }

      focusedMachine = machine;

      if (machine !== null) {
        emitInterest(machine, "focus");
        hooks.onOpenMachine?.(machine);
      }

      if (directSlot !== null) {
        if (machine !== null && directSlot.nodeId === machine.nodeId) {
          armDirectIdleTimer();
        } else {
          scheduleDirectClose(DIRECT_SOCKET_SWITCH_GRACE_MS, "switch-grace");
        }
      }
    },

    setVisibleMachines: (machines) => {
      const nextMap = new Map<string, GovernedMachineRef>();
      for (const machine of machines) {
        nextMap.set(machine.nodeId, machine);
      }

      for (const [nodeId, prevMachine] of visibleMachines) {
        if (!nextMap.has(nodeId) && focusedMachine?.nodeId !== nodeId) {
          emitInterest(prevMachine, "summary");
        }
      }
      for (const [nodeId, nextMachine] of nextMap) {
        if (!visibleMachines.has(nodeId) && focusedMachine?.nodeId !== nodeId) {
          emitInterest(nextMachine, "visible");
        }
      }

      visibleMachines.clear();
      for (const [nodeId, nextMachine] of nextMap) {
        visibleMachines.set(nodeId, nextMachine);
      }
    },

    onAppStateChange: (nextState) => {
      if (nextState === appState) return;
      appState = nextState;
      if (directSlot === null) return;
      if (nextState === "background") {
        if (directTimerReason !== "background" || directCloseTimer === null) {
          scheduleDirectClose(DIRECT_SOCKET_BACKGROUND_CLOSE_MS, "background");
        }
      } else if (nextState === "active") {
        if (directTimerReason === "background" || directCloseTimer === null) {
          armDirectIdleTimer();
        }
      }
    },

    onBackgroundQuiesce: () => {
      if (
        appState === "background" &&
        directSlot !== null &&
        directTimerReason === "background" &&
        nowFn() + NATIVE_BACKGROUND_MARK_TOLERANCE_MS >= directCloseDeadlineMs
      ) {
        closeSlot("direct", "background");
      }
    },

    getBackoff,

    recordOverCap: (nodeId, retryAfterMs = PEN_OVER_CAP_BACKOFF_MS) => {
      const floorMs = Math.max(PEN_OVER_CAP_BACKOFF_MS, retryAfterMs);
      const nowMs = nowFn();
      const until = nowMs + floorMs;
      const existing = overCapUntilByNode.get(nodeId) ?? 0;
      const nextUntil = Math.max(existing, until);
      if (!overCapUntilByNode.has(nodeId) && overCapUntilByNode.size >= MAX_GOVERNED_PEN_SOCKET_NODES) {
        for (const [key, exp] of overCapUntilByNode) {
          if (exp <= nowMs) overCapUntilByNode.delete(key);
        }
      }
      setBoundedNodeEntry(overCapUntilByNode, nodeId, nextUntil);
      return nextUntil;
    },

    getOverCapUntilMs: (nodeId) => {
      const until = overCapUntilByNode.get(nodeId);
      if (until === undefined) return null;
      if (until <= nowFn()) {
        overCapUntilByNode.delete(nodeId);
        return null;
      }
      return until;
    },

    getReconnectDelayMs: (nodeId) => {
      const jitterDelay = getBackoff(nodeId).nextDelayMs();
      const until = overCapUntilByNode.get(nodeId);
      if (until === undefined) return jitterDelay;
      const remaining = until - nowFn();
      if (remaining <= 0) {
        overCapUntilByNode.delete(nodeId);
        return jitterDelay;
      }
      return Math.max(jitterDelay, remaining);
    },

    onNetworkPathChanged: () => {
      for (const controller of backoffs.values()) {
        controller.resetOnNetworkChange();
      }
    },

    getActiveSocketCount: () =>
      (homeSlot !== null ? 1 : 0) + (directSlot !== null ? 1 : 0) + (racer !== null ? 1 : 0),

    getActiveNodeIds: () => {
      const ids: Array<string> = [];
      if (homeSlot !== null) ids.push(homeSlot.nodeId);
      if (directSlot !== null && directSlot.nodeId !== homeSlot?.nodeId) {
        ids.push(directSlot.nodeId);
      }
      return ids;
    },

    getSnapshot: () => ({
      homeNodeId,
      focusedNodeId: focusedMachine?.nodeId ?? null,
      visibleNodeIds: Array.from(visibleMachines.keys()),
      activeSocketCount:
        (homeSlot !== null ? 1 : 0) + (directSlot !== null ? 1 : 0) + (racer !== null ? 1 : 0),
      homeSocket:
        homeSlot !== null
          ? { socketId: homeSlot.socketId, nodeId: homeSlot.nodeId, routeKind: homeSlot.routeKind }
          : null,
      directSocket:
        directSlot !== null
          ? {
              socketId: directSlot.socketId,
              nodeId: directSlot.nodeId,
              routeKind: directSlot.routeKind,
            }
          : null,
      racingSocket:
        racer !== null
          ? {
              slot: racer.slot,
              socketId: racer.socketId,
              nodeId: racer.nodeId,
              routeKind: racer.routeKind,
            }
          : null,
      appState,
    }),

    dispose: () => {
      clearDirectTimer();
      closeRacer();
      closeSlot("direct", "replaced");
      closeSlot("home", "replaced");
      visibleMachines.clear();
      focusedMachine = null;
    },
  };
}
