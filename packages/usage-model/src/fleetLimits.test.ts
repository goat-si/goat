import type { FleetMachineUsage, ProviderWireUsage } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  applyFleetUsageFrame,
  buildFleetLimits,
  emptyFleetUsage,
  READING_STALE_AFTER_MS,
} from "./fleetLimits.ts";

const NOW = Date.parse("2026-12-05T12:00:00.000Z");
const ACCOUNT_A = "acct1_209ea5a025a585fb35f58fc2277231cf";
const ACCOUNT_B = "acct1_00112233445566778899aabbccddeeff";
const minutesAgo = (m: number) => new Date(NOW - m * 60_000).toISOString();

function usage(
  overrides: Partial<ProviderWireUsage> & { used?: number; weeklyUsed?: number } = {},
): ProviderWireUsage {
  const { used = 20, weeklyUsed, ...rest } = overrides;
  return {
    providerInstanceId: "codex",
    checkedAt: minutesAgo(1),
    windows: [
      { id: "five_hour", kind: "session", label: "5h", usedPercent: used },
      ...(weeklyUsed === undefined
        ? []
        : [{ id: "weekly", kind: "weekly" as const, label: "Weekly", usedPercent: weeklyUsed }]),
    ],
    ...rest,
  };
}

function machine(
  nodeId: string,
  providers: Array<{ instanceId?: string; driver?: string; usage: ProviderWireUsage }>,
  state: FleetMachineUsage["state"] = "online",
): FleetMachineUsage {
  return {
    machine: { nodeId, name: `Mac ${nodeId}` },
    state,
    providers: providers.map((p) => ({
      instanceId: p.instanceId ?? "codex",
      driver: p.driver ?? "codex",
      usage: p.usage,
    })),
  };
}

describe("buildFleetLimits", () => {
  it("shows one row for one account used on two machines and lists both machines", () => {
    const sections = buildFleetLimits(
      [
        machine("a", [{ usage: usage({ accountKey: ACCOUNT_A, accountLabel: "d•••@example.com" }) }]),
        machine("b", [{ usage: usage({ accountKey: ACCOUNT_A, accountLabel: "d•••@example.com" }) }]),
      ],
      NOW,
    );
    expect(sections).toHaveLength(1);
    expect(sections[0]?.driver).toBe("codex");
    expect(sections[0]?.rows).toHaveLength(1);
    const row = sections[0]!.rows[0]!;
    expect(row.accountKey).toBe(ACCOUNT_A);
    expect(row.accountLabel).toBe("d•••@example.com");
    expect(row.machines.map((m) => m.name)).toEqual(["Mac a", "Mac b"]);
  });

  it("shows two rows for two accounts of the same provider", () => {
    const sections = buildFleetLimits(
      [
        machine("a", [{ usage: usage({ accountKey: ACCOUNT_A, accountLabel: "d•••@example.com" }) }]),
        machine("b", [{ usage: usage({ accountKey: ACCOUNT_B, accountLabel: "o•••@example.com" }) }]),
      ],
      NOW,
    );
    expect(sections[0]?.rows.map((r) => r.accountKey).sort()).toEqual([ACCOUNT_B, ACCOUNT_A].sort());
  });

  it("never merges readings whose account is unknown and names their machine", () => {
    const sections = buildFleetLimits(
      [
        machine("a", [{ usage: usage() }]),
        machine("b", [{ usage: usage() }]),
        machine("c", [{ usage: usage({ accountKey: ACCOUNT_A, accountLabel: "d•••@example.com" }) }]),
      ],
      NOW,
    );
    const rows = sections[0]!.rows;
    expect(rows).toHaveLength(3);
    const unknown = rows.filter((r) => r.accountKey === null);
    expect(unknown).toHaveLength(2);
    expect(unknown.map((r) => r.machines.map((m) => m.nodeId))).toEqual([["a"], ["b"]]);
    expect(unknown.every((r) => r.accountLabel === null)).toBe(true);
  });

  it("takes the freshest reading per window and says where and when it came from", () => {
    const sections = buildFleetLimits(
      [
        machine("a", [
          {
            usage: usage({
              accountKey: ACCOUNT_A,
              checkedAt: minutesAgo(3),
              used: 40,
              weeklyUsed: 70,
            }),
          },
        ]),
        machine("b", [
          {
            usage: {
              ...usage({ accountKey: ACCOUNT_A, checkedAt: minutesAgo(20), used: 10, weeklyUsed: 10 }),
              windows: [
                { id: "five_hour", kind: "session", label: "5h", usedPercent: 55, observedAt: minutesAgo(1) },
                { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 10 },
              ],
            },
          },
        ]),
      ],
      NOW,
    );
    const row = sections[0]!.rows[0]!;
    const session = row.windows.find((w) => w.id === "five_hour")!;
    const weekly = row.windows.find((w) => w.id === "weekly")!;
    expect(session.usedPercent).toBe(55);
    expect(session.source.nodeId).toBe("b");
    expect(session.ageMs).toBe(60_000);
    expect(weekly.usedPercent).toBe(70);
    expect(weekly.source.nodeId).toBe("a");
    expect(weekly.stale).toBe(false);
  });

  it("greys out an old or ended reading instead of dropping it", () => {
    const sections = buildFleetLimits(
      [
        machine("a", [{ usage: usage({ accountKey: ACCOUNT_A, checkedAt: minutesAgo(30) }) }], "offline"),
        machine("b", [{ driver: "claudeAgent", instanceId: "claude", usage: usage({ status: "stale" }) }]),
      ],
      NOW,
    );
    const codex = sections.find((s) => s.driver === "codex")!.rows[0]!;
    expect(codex.windows).toHaveLength(1);
    expect(codex.windows[0]!.stale).toBe(true);
    expect(codex.stale).toBe(true);
    expect(codex.machines[0]!.state).toBe("offline");
    expect(codex.machines[0]!.stale).toBe(true);
    const claude = sections.find((s) => s.driver === "claudeAgent")!.rows[0]!;
    expect(claude.stale).toBe(true);
    // Exactly at the threshold a reading is still fresh.
    const edge = buildFleetLimits(
      [machine("a", [{ usage: usage({ checkedAt: new Date(NOW - READING_STALE_AFTER_MS).toISOString() }) }])],
      NOW,
    );
    expect(edge[0]!.rows[0]!.stale).toBe(false);
  });

  it("keeps a machine whose last read failed under its account, with no windows from it", () => {
    const sections = buildFleetLimits(
      [
        machine("a", [{ usage: usage({ accountKey: ACCOUNT_A, used: 30 }) }]),
        machine("b", [
          {
            usage: {
              ...usage({ accountKey: ACCOUNT_A }),
              windows: [],
              status: "unavailable",
              statusDetail: "rate limit read failed",
            },
          },
        ]),
      ],
      NOW,
    );
    const row = sections[0]!.rows[0]!;
    expect(row.windows.map((w) => w.usedPercent)).toEqual([30]);
    expect(row.machines.find((m) => m.nodeId === "b")?.status).toBe("unavailable");
  });

  it("is deterministic whatever order machines arrive in", () => {
    const list = [
      machine("b", [{ usage: usage({ accountKey: ACCOUNT_A, checkedAt: minutesAgo(1) }) }]),
      machine("a", [{ usage: usage({ accountKey: ACCOUNT_A, checkedAt: minutesAgo(1), used: 99 }) }]),
    ];
    const one = buildFleetLimits(list, NOW);
    const two = buildFleetLimits([...list].reverse(), NOW);
    expect(one).toEqual(two);
  });

  it("merges 100 machines sharing three accounts quickly", () => {
    const machines = Array.from({ length: 100 }, (_, i) =>
      machine(`n${String(i).padStart(3, "0")}`, [
        { usage: usage({ accountKey: i % 2 === 0 ? ACCOUNT_A : ACCOUNT_B, checkedAt: minutesAgo(i % 10), weeklyUsed: i }) },
        { instanceId: "claude", driver: "claudeAgent", usage: usage({ checkedAt: minutesAgo(2) }) },
        { instanceId: "grok", driver: "grok", usage: usage({ accountKey: ACCOUNT_A, checkedAt: minutesAgo(4) }) },
      ]),
    );
    const started = performance.now();
    let sections = buildFleetLimits(machines, NOW);
    for (let i = 0; i < 9; i += 1) sections = buildFleetLimits(machines, NOW);
    const perBuildMs = (performance.now() - started) / 10;
    const codex = sections.find((s) => s.driver === "codex")!;
    expect(codex.rows).toHaveLength(2);
    expect(codex.rows.reduce((n, r) => n + r.machines.length, 0)).toBe(100);
    // Claude reports no account: one row per machine, never merged.
    expect(sections.find((s) => s.driver === "claudeAgent")!.rows).toHaveLength(100);
    // Same key, other driver: a separate section (keys never merge across providers).
    expect(sections.find((s) => s.driver === "grok")!.rows).toHaveLength(1);
    expect(perBuildMs).toBeLessThan(50);
  });
});

describe("applyFleetUsageFrame", () => {
  it("takes the whole list, then applies deltas in order", () => {
    let state = emptyFleetUsage();
    state = applyFleetUsageFrame(state, {
      type: "fleet_usage",
      subId: "fu",
      seq: 1,
      machines: [machine("a", [{ usage: usage() }]), machine("b", [{ usage: usage() }])],
    }).state;
    const step = applyFleetUsageFrame(state, {
      type: "fleet_usage_delta",
      subId: "fu",
      seq: 2,
      updated: [machine("a", [{ usage: usage({ used: 77 }) }])],
      removed: ["b"],
    });
    expect(step.resync).toBe(false);
    expect(step.state.machines.map((m) => m.machine.nodeId)).toEqual(["a"]);
    expect(step.state.machines[0]?.providers[0]?.usage.windows[0]?.usedPercent).toBe(77);
  });

  it("asks to resubscribe on a gap in seq", () => {
    const state = applyFleetUsageFrame(emptyFleetUsage(), {
      type: "fleet_usage",
      subId: "fu",
      seq: 1,
      machines: [],
    }).state;
    const step = applyFleetUsageFrame(state, { type: "fleet_usage_delta", subId: "fu", seq: 3 });
    expect(step.resync).toBe(true);
    expect(step.state).toBe(state);
  });
});

