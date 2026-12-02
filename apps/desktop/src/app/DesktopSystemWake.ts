// Adapted from apps/desktop/src/app/DesktopSystemWake.ts:1-80 @ 916b5ccc1b2.
export type SystemWakeEvent = {
  reason: "suspend" | "resume" | "unlock-screen";
  asleepMs: number | null;
};

export type SessionLockMonitorEvent =
  | "lock-screen"
  | "unlock-screen"
  | "suspend"
  | "resume"
  | "user-did-resign-active"
  | "user-did-become-active";

type Transition = SystemWakeEvent["reason"];

export interface DesktopSystemWakeOptions {
  readonly onSessionLockChange?: ((event: SessionLockMonitorEvent) => void) | undefined;
}

export function installDesktopSystemWake(
  monitor: {
    on(event: Transition, listener: () => void): unknown;
    removeListener(event: Transition, listener: () => void): unknown;
  } & Partial<{
    on(event: SessionLockMonitorEvent, listener: () => void): unknown;
    removeListener(event: SessionLockMonitorEvent, listener: () => void): unknown;
  }>,
  now: () => number,
  sendAll: (event: SystemWakeEvent) => void,
  options?: DesktopSystemWakeOptions,
): () => void {
  let suspendedAt: number | null = null;
  let lastResume: number | null = null;
  const transitions: readonly Transition[] = ["suspend", "resume", "unlock-screen"];
  const registered: Array<readonly [SessionLockMonitorEvent, () => void]> = [];
  const onSessionLockChange = options?.onSessionLockChange;

  for (const reason of transitions) {
    const listener = () => {
      const time = now();
      if (reason === "suspend") suspendedAt = time;
      if (reason === "resume" && suspendedAt === null && lastResume !== null && time - lastResume < 3_000) {
        return;
      }
      sendAll({
        reason,
        asleepMs: reason === "resume" && suspendedAt !== null ? Math.max(0, time - suspendedAt) : null,
      });
      if (reason === "resume") {
        suspendedAt = null;
        lastResume = time;
      }
      onSessionLockChange?.(reason);
    };
    monitor.on(reason, listener);
    registered.push([reason, listener]);
  }

  if (onSessionLockChange) {
    const lockEvents: readonly SessionLockMonitorEvent[] = [
      "lock-screen",
      "user-did-resign-active",
      "user-did-become-active",
    ];
    for (const reason of lockEvents) {
      const listener = () => onSessionLockChange(reason);
      (monitor.on as (event: SessionLockMonitorEvent, listener: () => void) => unknown)(
        reason,
        listener,
      );
      registered.push([reason, listener]);
    }
  }

  return () => {
    for (const [reason, listener] of registered) {
      (monitor.removeListener as (event: SessionLockMonitorEvent, listener: () => void) => unknown)(
        reason,
        listener,
      );
    }
  };
}
