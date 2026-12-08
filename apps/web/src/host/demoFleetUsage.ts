// Verification scene "usage-fleet-offline" (P3-2): the host's subscribe_fleet_usage feed with a machine that went
// offline. Mac Studio's last Codex and Claude readings stay on the Usage page with its state and when it was last seen.
import type { FleetMachineUsage, FleetSnapshot, ProviderUsageWindow } from "@goat2/contracts-rs";

const STUDIO = { nodeId: "studio-node", name: "Mac Studio" };
const KEY_CODEX = "acct1_" + "5".repeat(32);
const KEY_CLAUDE = "acct1_" + "c".repeat(32);

function iso(now: Date, offsetMinutes: number): string {
  return new Date(now.getTime() + offsetMinutes * 60_000).toISOString();
}

export function demoFleetUsageSnapshot(now: Date): FleetSnapshot {
  return {
    machines: [
      { status: { machine: { nodeId: "demo-local", name: "This Mac" }, state: "online" } },
      { status: { machine: STUDIO, state: "offline", path: "relay", lastSeenAt: iso(now, -120) }, cached: true },
    ],
  };
}

export function demoFleetUsageMachines(now: Date): FleetMachineUsage[] {
  const checkedAt = iso(now, -125);
  const windows = (session: number, weekly: number): ProviderUsageWindow[] => [
    { id: "5h", kind: "session", label: "5h window", usedPercent: session, resetsAt: iso(now, 90) },
    { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: weekly, resetsAt: iso(now, 3 * 24 * 60) },
  ];
  return [
    {
      machine: STUDIO,
      state: "offline",
      lastSeenAt: iso(now, -120),
      providers: [
        { instanceId: "claudeAgent", driver: "claudeAgent", displayName: "Claude", usage: { providerInstanceId: "claudeAgent", checkedAt, accountKey: KEY_CLAUDE, accountLabel: "s\u2022\u2022\u2022@example.com", windows: windows(72, 41) } },
        { instanceId: "codex-studio", driver: "codex", displayName: "Codex", usage: { providerInstanceId: "codex-studio", checkedAt, accountKey: KEY_CODEX, accountLabel: "s\u2022\u2022\u2022@example.com", windows: windows(18, 64) } },
      ],
    },
  ];
}
