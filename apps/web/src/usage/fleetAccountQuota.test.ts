import { describe, expect, it } from "vitest";
import type {
  ProviderCapabilities,
  ServerProviderEntry,
} from "@goat2/contracts-rs";
import {
  buildFleetAccountQuotaView,
  resolveEntryAccountIdentity,
  type FleetMachineProviderSource,
} from "./fleetAccountQuota.ts";

const NOW = Date.parse("2026-12-07T12:00:00.000Z");
const EMPTY_CAPS = {} as ProviderCapabilities;

function makeEntry(input: {
  readonly instanceId: string;
  readonly driver: string;
  readonly email?: string;
  readonly label?: string;
  readonly workspaceId?: string;
  readonly endpoint?: string;
  readonly accountKey?: string;
  readonly accountLabel?: string;
  readonly checkedAt?: string;
  readonly usedPercent?: number;
  readonly resetsAt?: string;
  readonly withWindows?: boolean;
}): ServerProviderEntry {
  const checkedAt = input.checkedAt ?? "2026-12-07T11:58:00.000Z";
  const withWindows = input.withWindows !== false;
  return {
    instanceId: input.instanceId,
    driver: input.driver,
    enabled: true,
    capabilities: EMPTY_CAPS,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: {
        status: "authenticated",
        ...(input.email ? { email: input.email } : {}),
        ...(input.label ? { label: input.label } : {}),
        ...(input.workspaceId ? { workspaceId: input.workspaceId } : {}),
        ...(input.endpoint ? { endpoint: input.endpoint } : {}),
      },
      models: [],
      checkedAt,
    },
    ...(withWindows
      ? {
          usage: {
            providerInstanceId: input.instanceId,
            checkedAt,
            ...(input.accountKey ? { accountKey: input.accountKey } : {}),
            ...(input.accountLabel ? { accountLabel: input.accountLabel } : {}),
            windows: [
              {
                id: "5h",
                kind: "session",
                label: "5h window",
                usedPercent: input.usedPercent ?? 25,
                resetsAt: input.resetsAt ?? "2026-12-07T15:00:00.000Z",
              },
              {
                id: "weekly",
                kind: "weekly",
                label: "Weekly",
                usedPercent: Math.min(100, (input.usedPercent ?? 25) + 10),
                resetsAt: "2026-12-14T00:00:00.000Z",
              },
            ],
          },
        }
      : {}),
  };
}

describe("buildFleetAccountQuotaView", () => {
  it("deduplicates 4 Antigravity accounts distributed across 20 machines, keeps freshest reading, and preserves machine membership", () => {
    const accounts = [
      { email: "alpha@gmail.com", key: "acct1_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", label: "a•••@gmail.com" },
      { email: "beta@gmail.com", key: "acct1_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", label: "b•••@gmail.com" },
      { email: "gamma@gmail.com", key: "acct1_cccccccccccccccccccccccccccccccc", label: "g•••@gmail.com" },
      { email: "delta@gmail.com", key: "acct1_dddddddddddddddddddddddddddddddd", label: "d•••@gmail.com" },
    ];

    const sources: FleetMachineProviderSource[] = [];
    for (let i = 0; i < 20; i += 1) {
      const account = accounts[i % 4];
      if (!account) continue;
      const isLocal = i === 0;
      const nodeId = isLocal ? "node-macbook" : `node-cc-${String(i).padStart(2, "0")}`;
      const name = isLocal ? "jun's MacBook Pro" : `cc-${String(i).padStart(2, "0")}`;
      // Give the last machine in each 5-machine group the freshest reading and a distinct remaining %.
      const groupSlot = Math.floor(i / 4); // 0..4
      const minute = 55 + groupSlot; // 11:55 .. 11:59
      const checkedAt = `2026-12-07T11:${String(minute).padStart(2, "0")}:00.000Z`;
      const usedPercent = 10 + (i % 4) * 15 + groupSlot * 2;
      sources.push({
        machine: { nodeId, name },
        isLocal,
        state: "online",
        lastSeenAt: isLocal ? null : checkedAt,
        feedStatus: "live",
        entries: [
          makeEntry({
            instanceId: "antigravity",
            driver: "antigravity",
            ...(isLocal ? { email: account.email } : {}),
            accountKey: account.key,
            accountLabel: account.label,
            label: "Pro",
            checkedAt,
            usedPercent,
          }),
        ],
      });
    }

    const view = buildFleetAccountQuotaView({ sources, now: NOW });

    expect(view.reporting).toEqual({
      totalMachines: 20,
      onlineMachines: 20,
      offlineMachines: 0,
      reportingMachines: 20,
      loadingMachines: 0,
      refusedMachines: 0,
    });
    expect(view.providers).toHaveLength(1);
    const ag = view.providers[0];
    expect(ag?.driver).toBe("antigravity");
    expect(ag?.accounts).toHaveLength(4);
    expect(ag?.machineCount).toBe(20);
    expect(view.totalAccountCount).toBe(4);
    expect(view.totalReportingMachineCount).toBe(20);

    // Each of the 4 accounts must list its exact 5 machines and take the freshest (11:59) snapshot.
    for (const card of ag?.accounts ?? []) {
      expect(card.machines).toHaveLength(5);
      expect(card.checkedAt).toBe("2026-12-07T11:59:00.000Z");
      expect(card.attribution).toBe("keyed");
    }

    // Alpha includes the local MacBook (sorted first) + 4 remote machines, and preserves local raw email + freshest cc-16 reading.
    const alpha = ag?.accounts.find((a) => a.id.includes(accounts[0]?.key ?? ""));
    expect(alpha?.machines[0]?.name).toBe("jun's MacBook Pro");
    expect(alpha?.machines[0]?.isLocal).toBe(true);
    expect(alpha?.freshestMachineName).toBe("cc-16");
    // Freshest reading for alpha (i=16, groupSlot=4): usedPercent = 10 + 0 + 8 = 18 => 82% remaining.
    expect(alpha?.windows[0]?.remainingPercent).toBe(82);
    expect(alpha?.accountEmail).toBe("alpha@gmail.com");
    expect(alpha?.maskedAccountLabel).toBe("a•••@gmail.com");
  });

  it("handles mixed providers, keeps unattributed and custom-endpoint accounts isolated per machine, and reports offline/loading machines honestly", () => {
    const sources: FleetMachineProviderSource[] = [
      {
        machine: { nodeId: "m-local", name: "MacBook Pro" },
        isLocal: true,
        state: "online",
        lastSeenAt: null,
        feedStatus: "live",
        entries: [
          makeEntry({
            instanceId: "codex-work",
            driver: "codex",
            email: "work@company.com",
            label: "Team",
            checkedAt: "2026-12-07T11:59:00.000Z",
            usedPercent: 40,
          }),
          makeEntry({
            instanceId: "grok-local",
            driver: "grok",
            // No email, no accountKey -> honest "local" attribution, never merged with remote grok.
            checkedAt: "2026-12-07T11:58:00.000Z",
            usedPercent: 30,
          }),
        ],
      },
      {
        machine: { nodeId: "m-cc01", name: "cc-01" },
        isLocal: false,
        state: "online",
        lastSeenAt: "2026-12-07T11:58:00.000Z",
        feedStatus: "live",
        entries: [
          makeEntry({
            instanceId: "codex-remote",
            driver: "codex",
            email: "WORK@company.com",
            label: "Team",
            checkedAt: "2026-12-07T11:56:00.000Z",
            usedPercent: 55,
          }),
          makeEntry({
            instanceId: "grok-remote",
            driver: "grok",
            checkedAt: "2026-12-07T11:57:00.000Z",
            usedPercent: 80,
          }),
          makeEntry({
            instanceId: "claude-custom",
            driver: "claudeAgent",
            email: "work@company.com",
            endpoint: "https://proxy.internal.example",
            checkedAt: "2026-12-07T11:57:00.000Z",
            usedPercent: 20,
          }),
        ],
      },
      {
        machine: { nodeId: "m-cc02", name: "cc-02" },
        isLocal: false,
        state: "online",
        lastSeenAt: "2026-12-07T11:58:00.000Z",
        feedStatus: "loading",
        entries: null,
      },
      {
        machine: { nodeId: "m-cc03", name: "cc-03" },
        isLocal: false,
        state: "offline",
        lastSeenAt: "2026-12-07T08:00:00.000Z",
        feedStatus: "offline",
        entries: null,
      },
    ];

    const view = buildFleetAccountQuotaView({ sources, now: NOW });

    expect(view.reporting).toEqual({
      totalMachines: 4,
      onlineMachines: 3,
      offlineMachines: 1,
      reportingMachines: 2,
      loadingMachines: 1,
      refusedMachines: 0,
    });

    // Codex merged across MacBook Pro + cc-01 by case-insensitive email, keeping freshest 11:59 reading (60% left).
    const codexGroup = view.providers.find((p) => p.driver === "codex");
    expect(codexGroup?.accounts).toHaveLength(1);
    expect(codexGroup?.accounts[0]?.machines.map((m) => m.name)).toEqual(["MacBook Pro", "cc-01"]);
    expect(codexGroup?.accounts[0]?.windows[0]?.remainingPercent).toBe(60);

    // Unattributed Grok instances MUST stay separate (2 cards: 1 local, 1 unattributed remote).
    const grokGroup = view.providers.find((p) => p.driver === "grok");
    expect(grokGroup?.accounts).toHaveLength(2);
    expect(grokGroup?.accounts.map((a) => a.attribution).sort()).toEqual(["local", "unattributed"]);

    // Custom-endpoint Claude MUST stay unattributed (never merged with native logins).
    const claudeGroup = view.providers.find((p) => p.driver === "claudeAgent");
    expect(claudeGroup?.accounts).toHaveLength(1);
    expect(claudeGroup?.accounts[0]?.attribution).toBe("unattributed");

    // Provider filtering hides non-matching accounts while keeping sidebarProviders intact for navigation.
    const filtered = buildFleetAccountQuotaView({
      sources,
      now: NOW,
      hiddenProviders: new Set(["claude", "grok"]),
    });
    expect(filtered.providers.map((p) => p.driver)).toEqual(["codex"]);
    expect(filtered.sidebarProviders.map((p) => p.kind).sort()).toEqual(["claude", "codex", "grok"]);
  });

  it("never merges two distinct accountKeys even if they share the same masked label", () => {
    const a = resolveEntryAccountIdentity(
      makeEntry({
        instanceId: "ag-1",
        driver: "antigravity",
        accountKey: "acct1_11111111111111111111111111111111",
        accountLabel: "j•••@gmail.com",
      }),
      { nodeId: "n1", name: "cc-01" },
      false,
    );
    const b = resolveEntryAccountIdentity(
      makeEntry({
        instanceId: "ag-2",
        driver: "antigravity",
        accountKey: "acct1_22222222222222222222222222222222",
        accountLabel: "j•••@gmail.com",
      }),
      { nodeId: "n2", name: "cc-02" },
      false,
    );
    expect(a.dedupeKey).not.toBe(b.dedupeKey);
  });

  it("attaches quiet entries regardless of machine order and merges keyed with email-only entries", () => {
    const quietFirst: FleetMachineProviderSource = {
      machine: { nodeId: "m-quiet", name: "Quiet Box" },
      isLocal: true,
      state: "online",
      lastSeenAt: "2026-12-07T11:59:00Z",
      feedStatus: "live",
      entries: [
        makeEntry({
          instanceId: "codex-quiet",
          driver: "codex",
          email: "Alice@Example.com",
          withWindows: false,
        }),
      ],
    };
    const emailLive: FleetMachineProviderSource = {
      machine: { nodeId: "m-email", name: "Email Box" },
      isLocal: false,
      state: "online",
      lastSeenAt: "2026-12-07T11:59:00Z",
      feedStatus: "live",
      entries: [
        makeEntry({
          instanceId: "codex-email",
          driver: "codex",
          email: "alice@example.com",
          checkedAt: "2026-12-07T11:55:00Z",
          usedPercent: 50,
        }),
      ],
    };
    const keyedLive: FleetMachineProviderSource = {
      machine: { nodeId: "m-keyed", name: "Keyed Box" },
      isLocal: false,
      state: "online",
      lastSeenAt: "2026-12-07T11:59:00Z",
      feedStatus: "live",
      entries: [
        makeEntry({
          instanceId: "codex-keyed",
          driver: "codex",
          email: "alice@example.com",
          accountKey: "acct1_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          checkedAt: "2026-12-07T11:58:00Z",
          usedPercent: 28,
        }),
      ],
    };

    const view = buildFleetAccountQuotaView({
      sources: [quietFirst, emailLive, keyedLive],
      now: NOW,
    });

    const codexGroup = view.providers.find((p) => p.driver === "codex");
    expect(codexGroup?.accounts).toHaveLength(1);
    expect(codexGroup?.accounts[0]?.attribution).toBe("keyed");
    expect(codexGroup?.accounts[0]?.machines.map((m) => m.name)).toEqual([
      "Quiet Box",
      "Email Box",
      "Keyed Box",
    ]);
    expect(codexGroup?.accounts[0]?.windows[0]?.remainingPercent).toBe(72);
    expect(view.quiet).toHaveLength(0);
  });
});
