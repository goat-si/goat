// Adapted from apps/desktop/src/app/DesktopSystemWake.ts:1-80 @ 916b5ccc1b2.
import {
  subscribePowerMonitorEvent,
  type PowerMonitorLike,
  type PowerMonitorSessionEvent,
} from "../cua/sessionLockGuard.ts";

export type SystemWakeEvent = {
  reason: "suspend" | "resume" | "unlock-screen";
  asleepMs: number | null;
};

export type SessionLockMonitorEvent = PowerMonitorSessionEvent;

type Transition = SystemWakeEvent["reason"];

export interface DesktopSystemWakeOptions {
  readonly onSessionLockChange?: ((event: SessionLockMonitorEvent) => void) | undefined;
}

type WakeMonitor = {
  on(event: "suspend", listener: () => void): unknown;
  on(event: "resume", listener: () => void): unknown;
  on(event: "unlock-screen", listener: () => void): unknown;
  removeListener(event: "suspend", listener: () => void): unknown;
  removeListener(event: "resume", listener: () => void): unknown;
  removeListener(event: "unlock-screen", listener: () => void): unknown;
};

export function installDesktopSystemWake(
  monitor: WakeMonitor & Partial<PowerMonitorLike>,
  now: () => number,
  sendAll: (event: SystemWakeEvent) => void,
  options?: DesktopSystemWakeOptions,
): () => void {
  let suspendedAt: number | null = null;
  let lastResume: number | null = null;
  const onSessionLockChange = options?.onSessionLockChange;
  const unsubscribes: Array<() => void> = [];

  const attachWake = (reason: Transition) => {
    const listener = () => {
      onSessionLockChange?.(reason);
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
    };
    if (reason === "suspend") {
      monitor.on("suspend", listener);
      unsubscribes.push(() => monitor.removeListener("suspend", listener));
    } else if (reason === "resume") {
      monitor.on("resume", listener);
      unsubscribes.push(() => monitor.removeListener("resume", listener));
    } else {
      monitor.on("unlock-screen", listener);
      unsubscribes.push(() => monitor.removeListener("unlock-screen", listener));
    }
  };

  attachWake("suspend");
  attachWake("resume");
  attachWake("unlock-screen");

  if (onSessionLockChange) {
    const lockEvents: readonly SessionLockMonitorEvent[] = [
      "lock-screen",
      "user-did-resign-active",
      "user-did-become-active",
    ];
    const fullMonitor = monitor as PowerMonitorLike;
    for (const reason of lockEvents) {
      unsubscribes.push(
        subscribePowerMonitorEvent(fullMonitor, reason, () => onSessionLockChange(reason)),
      );
    }
  }

  return () => {
    for (const unsubscribe of unsubscribes) {
      unsubscribe();
    }
  };
}
