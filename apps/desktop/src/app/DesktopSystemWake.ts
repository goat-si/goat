// Adapted from apps/desktop/src/app/DesktopSystemWake.ts:1-80 @ 916b5ccc1b2.
export type SystemWakeEvent = {
  reason: "suspend" | "resume" | "unlock-screen";
  asleepMs: number | null;
};

type Transition = SystemWakeEvent["reason"];

export function installDesktopSystemWake(
  monitor: { on(event: Transition, listener: () => void): unknown; removeListener(event: Transition, listener: () => void): unknown },
  now: () => number,
  sendAll: (event: SystemWakeEvent) => void,
): () => void {
  let suspendedAt: number | null = null;
  let lastResume: number | null = null;
  const transitions: Transition[] = ["suspend", "resume", "unlock-screen"];
  const listeners = transitions.map((reason) => {
    const listener = () => {
      const time = now();
      if (reason === "suspend") suspendedAt = time;
      if (reason === "resume" && suspendedAt === null && lastResume !== null && time - lastResume < 3_000) return;
      sendAll({ reason, asleepMs: reason === "resume" && suspendedAt !== null ? Math.max(0, time - suspendedAt) : null });
      if (reason === "resume") { suspendedAt = null; lastResume = time; }
    };
    monitor.on(reason, listener);
    return listener;
  });
  return () => transitions.forEach((reason, i) => monitor.removeListener(reason, listeners[i]!));
}
