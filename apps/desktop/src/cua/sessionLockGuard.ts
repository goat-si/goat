// Tracks host screen lock, screensaver, user-session switch, and system suspend state while
// desktop computer-use control is active. Lifted from GOAT 1 apps/desktop/src/computerUse/sessionLockGuard.ts
// without Effect dependencies.

export const SESSION_LOCK_REASONS = [
  "screen_locked",
  "screensaver_active",
  "session_deactivated",
  "system_suspended",
] as const;

export type SessionLockReason = (typeof SESSION_LOCK_REASONS)[number];

export type SessionLockTransition = "initial" | "paused" | "resumed" | "updated";

export interface SessionLockSnapshot {
  readonly locked: boolean;
  readonly reasons: ReadonlyArray<SessionLockReason>;
  readonly watching: boolean;
  readonly transition: SessionLockTransition;
  readonly changedReason?: SessionLockReason | undefined;
}

export type PowerMonitorSessionEvent =
  | "lock-screen"
  | "unlock-screen"
  | "suspend"
  | "resume"
  | "user-did-resign-active"
  | "user-did-become-active";

export interface PowerMonitorLike {
  on(event: "lock-screen", listener: () => void): unknown;
  on(event: "unlock-screen", listener: () => void): unknown;
  on(event: "suspend", listener: () => void): unknown;
  on(event: "resume", listener: () => void): unknown;
  on(event: "user-did-resign-active", listener: () => void): unknown;
  on(event: "user-did-become-active", listener: () => void): unknown;
  removeListener?(event: "lock-screen", listener: () => void): unknown;
  removeListener?(event: "unlock-screen", listener: () => void): unknown;
  removeListener?(event: "suspend", listener: () => void): unknown;
  removeListener?(event: "resume", listener: () => void): unknown;
  removeListener?(event: "user-did-resign-active", listener: () => void): unknown;
  removeListener?(event: "user-did-become-active", listener: () => void): unknown;
  off?(event: "lock-screen", listener: () => void): unknown;
  off?(event: "unlock-screen", listener: () => void): unknown;
  off?(event: "suspend", listener: () => void): unknown;
  off?(event: "resume", listener: () => void): unknown;
  off?(event: "user-did-resign-active", listener: () => void): unknown;
  off?(event: "user-did-become-active", listener: () => void): unknown;
}

export function subscribePowerMonitorEvent(
  emitter: PowerMonitorLike,
  event: PowerMonitorSessionEvent,
  listener: () => void,
): () => void {
  switch (event) {
    case "lock-screen":
      emitter.on("lock-screen", listener);
      return () => {
        if (emitter.removeListener) emitter.removeListener("lock-screen", listener);
        else emitter.off?.("lock-screen", listener);
      };
    case "unlock-screen":
      emitter.on("unlock-screen", listener);
      return () => {
        if (emitter.removeListener) emitter.removeListener("unlock-screen", listener);
        else emitter.off?.("unlock-screen", listener);
      };
    case "suspend":
      emitter.on("suspend", listener);
      return () => {
        if (emitter.removeListener) emitter.removeListener("suspend", listener);
        else emitter.off?.("suspend", listener);
      };
    case "resume":
      emitter.on("resume", listener);
      return () => {
        if (emitter.removeListener) emitter.removeListener("resume", listener);
        else emitter.off?.("resume", listener);
      };
    case "user-did-resign-active":
      emitter.on("user-did-resign-active", listener);
      return () => {
        if (emitter.removeListener) emitter.removeListener("user-did-resign-active", listener);
        else emitter.off?.("user-did-resign-active", listener);
      };
    case "user-did-become-active":
      emitter.on("user-did-become-active", listener);
      return () => {
        if (emitter.removeListener) emitter.removeListener("user-did-become-active", listener);
        else emitter.off?.("user-did-become-active", listener);
      };
  }
}

export interface PowerMonitorLockCapabilities {
  readonly platform: NodeJS.Platform;
  readonly lockScreenEvents: boolean;
  readonly sessionSwitchEvents: boolean;
  readonly idleStatePollingFallback: boolean;
}

export function resolvePowerMonitorLockCapabilities(
  platform: NodeJS.Platform = process.platform,
): PowerMonitorLockCapabilities {
  if (platform === "darwin") {
    return {
      platform,
      lockScreenEvents: true,
      sessionSwitchEvents: true,
      idleStatePollingFallback: false,
    };
  }
  return {
    platform,
    lockScreenEvents: platform === "win32" || platform === "linux",
    sessionSwitchEvents: false,
    idleStatePollingFallback: platform === "win32" || platform === "linux",
  };
}

export function formatSessionLockSummary(snapshot: SessionLockSnapshot): string {
  if (!snapshot.locked || snapshot.reasons.length === 0) return "Unlocked";
  const labels = snapshot.reasons.map((reason) => {
    switch (reason) {
      case "screen_locked":
        return "Screen locked";
      case "screensaver_active":
        return "Screensaver active";
      case "session_deactivated":
        return "Session inactive";
      case "system_suspended":
        return "System suspended";
    }
  });
  return labels.join(", ");
}

export interface SessionLockPollFacts {
  readonly screenLocked?: boolean | undefined;
  readonly idleState?: "active" | "idle" | "locked" | "unknown" | string | undefined;
  readonly screensaverActive?: boolean | undefined;
  readonly sessionActive?: boolean | undefined;
  readonly systemSuspended?: boolean | undefined;
  readonly inputDesktop?: "Default" | "other" | "unavailable" | string | undefined;
  readonly connectState?: "active" | "disconnected" | "unknown" | string | undefined;
  readonly interactiveSession?: boolean | undefined;
  readonly blockers?: ReadonlyArray<string> | undefined;
}

export interface AttachPowerMonitorOptions {
  readonly platform?: NodeJS.Platform | undefined;
}

export interface SessionLockGuard {
  readonly snapshot: () => SessionLockSnapshot;
  readonly setWatching: (watching: boolean) => SessionLockSnapshot;
  readonly reportReason: (reason: SessionLockReason, active: boolean) => SessionLockSnapshot;
  readonly reportPoll: (facts: SessionLockPollFacts) => SessionLockSnapshot;
  readonly attachPowerMonitor: (
    emitter: PowerMonitorLike,
    options?: AttachPowerMonitorOptions,
  ) => () => void;
  readonly reset: () => SessionLockSnapshot;
}

/**
 * Pauses control on the first active lock reason and resumes only after every active lock reason
 * has cleared.
 */
export function makeSessionLockGuard(
  deps: {
    readonly onPause?: ((snapshot: SessionLockSnapshot) => void) | undefined;
    readonly onResume?: ((snapshot: SessionLockSnapshot) => void) | undefined;
    readonly onChange?: ((snapshot: SessionLockSnapshot) => void) | undefined;
  } = {},
): SessionLockGuard {
  const activeReasons = new Set<SessionLockReason>();
  let watching = false;
  let pausedWhileWatching = false;
  let lastTransition: SessionLockTransition = "initial";
  let lastChangedReason: SessionLockReason | undefined;

  const orderedReasons = (): ReadonlyArray<SessionLockReason> =>
    SESSION_LOCK_REASONS.filter((reason) => activeReasons.has(reason));

  const currentSnapshot = (
    transition: SessionLockTransition = lastTransition,
    changedReason: SessionLockReason | undefined = lastChangedReason,
  ): SessionLockSnapshot => ({
    locked: activeReasons.size > 0,
    reasons: orderedReasons(),
    watching,
    transition,
    ...(changedReason === undefined ? {} : { changedReason }),
  });

  const applyReasonMutation = (
    mutate: () => SessionLockReason | undefined,
  ): SessionLockSnapshot => {
    const wasLocked = activeReasons.size > 0;
    const changedReason = mutate();
    const isLocked = activeReasons.size > 0;

    if (changedReason === undefined) {
      return currentSnapshot();
    }

    let transition: SessionLockTransition = "updated";
    if (watching && !wasLocked && isLocked) {
      pausedWhileWatching = true;
      transition = "paused";
    } else if (watching && pausedWhileWatching && wasLocked && !isLocked) {
      pausedWhileWatching = false;
      transition = "resumed";
    }

    lastTransition = transition;
    lastChangedReason = changedReason;
    const snap = currentSnapshot(transition, changedReason);
    deps.onChange?.(snap);
    if (transition === "paused") deps.onPause?.(snap);
    if (transition === "resumed") deps.onResume?.(snap);
    return snap;
  };

  const toggleReason = (
    reason: SessionLockReason,
    active: boolean,
  ): SessionLockReason | undefined => {
    const had = activeReasons.has(reason);
    if (active && !had) {
      activeReasons.add(reason);
      return reason;
    }
    if (!active && had) {
      activeReasons.delete(reason);
      return reason;
    }
    return undefined;
  };

  const reportReason = (reason: SessionLockReason, active: boolean): SessionLockSnapshot =>
    applyReasonMutation(() => toggleReason(reason, active));

  const reportPoll = (facts: SessionLockPollFacts): SessionLockSnapshot =>
    applyReasonMutation(() => {
      let changed: SessionLockReason | undefined;
      const record = (reason: SessionLockReason, active: boolean) => {
        const updated = toggleReason(reason, active);
        if (updated !== undefined && changed === undefined) changed = updated;
      };

      const blockers = facts.blockers ? new Set(facts.blockers) : undefined;
      const idleStateLocked =
        facts.idleState === "locked"
          ? true
          : facts.idleState === "active" || facts.idleState === "idle"
            ? false
            : undefined;
      const screenLocked =
        facts.screenLocked ??
        idleStateLocked ??
        (facts.inputDesktop !== undefined
          ? facts.inputDesktop !== "Default"
          : blockers !== undefined
            ? blockers.has("screenLocked")
            : undefined);
      if (screenLocked !== undefined) {
        record("screen_locked", screenLocked);
      }

      if (facts.screensaverActive !== undefined) {
        record("screensaver_active", facts.screensaverActive);
      }

      const sessionDeactivated =
        facts.sessionActive !== undefined
          ? !facts.sessionActive
          : facts.connectState !== undefined || facts.interactiveSession !== undefined
            ? facts.connectState === "disconnected" || facts.interactiveSession === false
            : blockers !== undefined
              ? blockers.has("otherUserAtConsole") || blockers.has("noInteractiveDesktop")
              : undefined;
      if (sessionDeactivated !== undefined) {
        record("session_deactivated", sessionDeactivated);
      }

      if (facts.systemSuspended !== undefined) {
        record("system_suspended", facts.systemSuspended);
      }

      return changed;
    });

  return {
    snapshot: () => currentSnapshot(),
    setWatching: (nextWatching: boolean): SessionLockSnapshot => {
      if (watching === nextWatching) return currentSnapshot();
      watching = nextWatching;
      if (watching && activeReasons.size > 0) {
        pausedWhileWatching = true;
        lastTransition = "paused";
        lastChangedReason = orderedReasons()[0];
        const snap = currentSnapshot("paused", lastChangedReason);
        deps.onChange?.(snap);
        deps.onPause?.(snap);
        return snap;
      }
      if (!watching) {
        pausedWhileWatching = false;
      }
      lastTransition = "updated";
      lastChangedReason = undefined;
      const snap = currentSnapshot("updated", undefined);
      deps.onChange?.(snap);
      return snap;
    },
    reportReason,
    reportPoll,
    attachPowerMonitor: (
      emitter: PowerMonitorLike,
      options?: AttachPowerMonitorOptions,
    ): (() => void) => {
      const includeSessionSwitch =
        options?.platform === undefined ||
        resolvePowerMonitorLockCapabilities(options.platform).sessionSwitchEvents;
      const bindings: Array<readonly [PowerMonitorSessionEvent, () => void]> = [
        ["lock-screen", () => void reportReason("screen_locked", true)],
        [
          "unlock-screen",
          () => {
            void applyReasonMutation(() => {
              const c1 = toggleReason("screen_locked", false);
              const c2 = toggleReason("screensaver_active", false);
              return c1 ?? c2;
            });
          },
        ],
        ["suspend", () => void reportReason("system_suspended", true)],
        ["resume", () => void reportReason("system_suspended", false)],
      ];
      if (includeSessionSwitch) {
        bindings.push(
          ["user-did-resign-active", () => void reportReason("session_deactivated", true)],
          [
            "user-did-become-active",
            () => {
              void applyReasonMutation(() => {
                const c1 = toggleReason("session_deactivated", false);
                const c2 = toggleReason("screensaver_active", false);
                return c1 ?? c2;
              });
            },
          ],
        );
      }
      const unsubscribes = bindings.map(([event, handler]) =>
        subscribePowerMonitorEvent(emitter, event, handler),
      );
      let detached = false;
      return () => {
        if (detached) return;
        detached = true;
        for (const unsubscribe of unsubscribes) {
          unsubscribe();
        }
      };
    },
    reset: (): SessionLockSnapshot => {
      activeReasons.clear();
      watching = false;
      pausedWhileWatching = false;
      lastTransition = "initial";
      lastChangedReason = undefined;
      return currentSnapshot("initial", undefined);
    },
  };
}
