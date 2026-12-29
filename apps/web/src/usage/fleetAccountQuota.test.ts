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
  readonly weeklyResetsAt?: string;
  readonly withWindows?: boolean;
}): ServerProviderEntry {
  const checkedAt = input.checkedAt ?? "2026-12-07T11:58:00.000Z";
  const withWindows = input.withWindows !== false;
  const pool = input.driver === "antigravity" ? "gemini-" : "";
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
                id: pool + "5h",
                kind: "session",
                label: "5h window",
                usedPercent: input.usedPercent ?? 25,
                resetsAt: input.resetsAt ?? "2026-12-07T15:00:00.000Z",
              },
              {
                id: pool + "weekly",
                kind: "weekly",
                label: "Weekly",
                usedPercent: Math.min(100, (input.usedPercent ?? 25) + 10),
                resetsAt: input.weeklyResetsAt ?? "2026-12-14T00:00:00.000Z",
              },
            ],
          },
        }
      : {}),
  };
}

function source(
  nodeId: string,
  entries: FleetMachineProviderSource["entries"],
  { name = nodeId, ...overrides }: Omit<Partial<FleetMachineProviderSource>, "machine" | "entries"> & { name?: string } = {},
): FleetMachineProviderSource {
  return {
    machine: { nodeId, name },
    isLocal: false,
    state: "online",
    lastSeenAt: null,
    feedStatus: "live",
    entries,
    ...overrides,
  };
}

function quota(...sources: FleetMachineProviderSource[]) {
  return buildFleetAccountQuotaView({ sources, now: NOW });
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
      const entry = makeEntry({
        instanceId: "antigravity",
        driver: "antigravity",
        ...(isLocal ? { email: account.email } : {}),
        accountKey: account.key,
        accountLabel: account.label,
        label: "Pro",
        checkedAt,
        usedPercent,
      });
      sources.push(source(nodeId, [entry], { name, isLocal, lastSeenAt: isLocal ? null : checkedAt }));
    }

    const view = quota(...sources);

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
      source("m-local", [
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
          // No email, no accountKey -> honest "local" attribution; resets differ from the remote grok's, so the
          // two are not merged as likely the same account.
          checkedAt: "2026-12-07T11:58:00.000Z",
          usedPercent: 30,
          resetsAt: "2026-12-07T14:12:07.000Z",
        }),
      ], { name: "MacBook Pro", isLocal: true }),
      source("m-cc01", [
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
      ], { name: "cc-01", lastSeenAt: "2026-12-07T11:58:00.000Z" }),
      source("m-cc02", null, { name: "cc-02", lastSeenAt: "2026-12-07T11:58:00.000Z", feedStatus: "loading" }),
      source("m-cc03", null, {
        name: "cc-03",
        state: "offline",
        lastSeenAt: "2026-12-07T08:00:00.000Z",
        feedStatus: "offline",
      }),
    ];

    const view = quota(...sources);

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
    const identity = (n: number, accountKey: string) =>
      resolveEntryAccountIdentity(
        makeEntry({ instanceId: "ag-" + n, driver: "antigravity", accountKey, accountLabel: "j•••@gmail.com" }),
        { nodeId: "n" + n, name: "cc-0" + n },
        false,
      );
    const a = identity(1, "acct1_11111111111111111111111111111111");
    const b = identity(2, "acct1_22222222222222222222222222222222");
    expect(a.dedupeKey).not.toBe(b.dedupeKey);
  });

  it("attaches quiet entries regardless of machine order and merges keyed with email-only entries", () => {
    const lastSeenAt = "2026-12-07T11:59:00Z";
    const quietFirst = source("m-quiet", [
      makeEntry({ instanceId: "codex-quiet", driver: "codex", email: "Alice@Example.com", withWindows: false }),
    ], { name: "Quiet Box", isLocal: true, lastSeenAt });
    const emailLive = source("m-email", [
      makeEntry({
        instanceId: "codex-email",
        driver: "codex",
        email: "alice@example.com",
        checkedAt: "2026-12-07T11:55:00Z",
        usedPercent: 50,
      }),
    ], { name: "Email Box", lastSeenAt });
    const keyedLive = source("m-keyed", [
      makeEntry({
        instanceId: "codex-keyed",
        driver: "codex",
        email: "alice@example.com",
        accountKey: "acct1_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        checkedAt: "2026-12-07T11:58:00Z",
        usedPercent: 28,
      }),
    ], { name: "Keyed Box", lastSeenAt });
    const view = quota(quietFirst, emailLive, keyedLive);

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

const SESSION_RESET = "2026-12-07T14:36:12.000Z";
const CODEX_WEEKLY_RESET = "2026-12-12T23:01:45.000Z";

/** Codex through OpenCodex: no email, no account key, a custom endpoint. */
function opencodex(input: {
  readonly checkedAt?: string;
  readonly usedPercent?: number;
  readonly resetsAt?: string;
  readonly weeklyResetsAt?: string;
  readonly instanceId?: string;
  readonly label?: string;
  readonly endpoint?: string | null;
} = {}): ServerProviderEntry {
  return makeEntry({
    instanceId: input.instanceId ?? "codex",
    driver: "codex",
    ...(input.endpoint === null ? {} : { endpoint: input.endpoint ?? "http://127.0.0.1:10100" }),
    ...(input.label ? { label: input.label } : {}),
    checkedAt: input.checkedAt ?? "2026-12-07T11:59:00.000Z",
    usedPercent: input.usedPercent ?? 33,
    resetsAt: input.resetsAt ?? SESSION_RESET,
    weeklyResetsAt: input.weeklyResetsAt ?? CODEX_WEEKLY_RESET,
  });
}

describe("likely the same account (unattributed readings with the same reset seconds)", () => {
  it("folds three machines on one OpenCodex account into one card with the freshest reading and every machine", () => {
    const view = quota(
      source("cc-01", [opencodex()], { isLocal: true }),
      source("cc-07", [opencodex({ checkedAt: "2026-12-07T11:20:00.000Z", usedPercent: 30 })]),
      source("cc-08", [opencodex({ checkedAt: "2026-12-07T10:00:00.000Z", usedPercent: 12 })]),
    );

    expect(view.providers[0]?.accounts).toHaveLength(1);
    const card = view.providers[0]?.accounts[0];
    expect(card?.attribution).toBe("inferred");
    expect(card?.accountIdentity).toBeNull();
    expect(card?.machines.map((m) => m.nodeId)).toEqual(["cc-01", "cc-07", "cc-08"]);
    expect(card?.freshestMachineName).toBe("cc-01");
    expect(card?.windows[0]?.remainingPercent).toBe(67);
    expect(card?.status).toBe("live");
    expect(view.providers[0]?.machineCount).toBe(3);
    expect(view.totalAccountCount).toBe(1);
    expect(view.sidebarProviders.find((p) => p.kind === "codex")?.accountCount).toBe(1);
  });

  it("keeps readings apart when any window resets at another second", () => {
    const view = quota(
      source("cc-01", [opencodex()]),
      // Same session reset, weekly one second later: two accounts.
      source("cc-03", [opencodex({ checkedAt: "2026-12-07T11:58:00.000Z", weeklyResetsAt: "2026-12-12T23:01:46.000Z" })]),
      // Same second written with other milliseconds is the same second.
      source("cc-04", [opencodex({ checkedAt: "2026-12-07T11:57:00.000Z", resetsAt: "2026-12-07T14:36:12.400Z" })]),
    );

    const cards = view.providers[0]?.accounts ?? [];
    expect(cards).toHaveLength(2);
    const merged = cards.find((c) => c.attribution === "inferred");
    expect(merged?.machines.map((m) => m.nodeId)).toEqual(["cc-01", "cc-04"]);
    expect(cards.find((c) => c.attribution === "unattributed")?.machines.map((m) => m.nodeId)).toEqual(["cc-03"]);
  });

  it("never mixes a custom endpoint with a native login, another plan, or an attributed account", () => {
    const view = quota(
      source("cc-01", [opencodex()]),
      // Native route, no email or key yet (same resets): not merged with the OpenCodex reading.
      source("mac-1", [opencodex({ endpoint: null })]),
      // Another plan label (same resets): not merged.
      source("cc-02", [opencodex({ label: "ChatGPT Pro" })]),
      // A keyed direct login with the same resets stays its own keyed card.
      source("mac-2", [
        makeEntry({
          instanceId: "codex",
          driver: "codex",
          email: "owner@example.com",
          accountKey: "acct1_0123456789abcdef0123456789abcdef",
          resetsAt: SESSION_RESET,
          weeklyResetsAt: CODEX_WEEKLY_RESET,
        }),
      ]),
    );

    const cards = view.providers[0]?.accounts ?? [];
    expect(cards).toHaveLength(4);
    expect(cards.map((c) => c.attribution).sort()).toEqual(["keyed", "unattributed", "unattributed", "unattributed"]);
  });

  it("does not fold two instances on one machine, or readings without any reset time", () => {
    const noReset = (): ServerProviderEntry => {
      const entry = opencodex();
      const usage = entry.usage!;
      return { ...entry, usage: { ...usage, windows: usage.windows.map(({ resetsAt: _r, ...w }) => w) } };
    };
    const view = quota(
      source("cc-01", [
        opencodex(),
        opencodex({ checkedAt: "2026-12-07T11:58:00.000Z", instanceId: "codex-2" }),
      ]),
      source("cc-05", [noReset()]),
      source("cc-06", [noReset()]),
    );

    const cards = view.providers[0]?.accounts ?? [];
    expect(cards).toHaveLength(4);
    expect(cards.every((c) => c.attribution === "unattributed")).toBe(true);
  });

  it("marks a provider set up only where a machine has it installed and usable", () => {
    const missing = (driver: string, auth: "unknown" | "unauthenticated" = "unknown"): ServerProviderEntry => {
      const entry = makeEntry({ instanceId: driver, driver, withWindows: false });
      return { ...entry, probe: { ...entry.probe, installed: driver === "cursor", status: "error", auth: { status: auth } } };
    };
    const grokReady = makeEntry({ instanceId: "grok", driver: "grok", withWindows: false });
    const view = quota(
      source("cc-01", [opencodex(), missing("claudeAgent"), missing("cursor", "unauthenticated")]),
      source("cc-02", [missing("claudeAgent"), grokReady]),
    );

    const byKind = new Map(view.sidebarProviders.map((p) => [p.kind, p]));
    expect(byKind.get("codex")).toMatchObject({ accountCount: 1, setUp: true });
    expect(byKind.get("claude")).toMatchObject({ accountCount: 0, setUp: false });
    expect(byKind.get("cursor")).toMatchObject({ accountCount: 0, setUp: false });
    expect(byKind.get("grok")).toMatchObject({ accountCount: 0, setUp: true });
    // Claude Code is installed nowhere: no "No reading yet" item per machine (the Not set up row covers it).
    expect(view.quiet.some((item) => item.driver === "claudeAgent")).toBe(false);
  });
});

describe("likely the same account: review round 1 bounds", () => {
  const reading = (overrides: Parameters<typeof opencodex>[0] = {}) =>
    opencodex({ usedPercent: 20, ...overrides });

  it("never treats calendar resets (whole minutes) as evidence of one account", () => {
    const calendar = { resetsAt: "2026-12-08T00:00:00.000Z", weeklyResetsAt: "2027-01-01T00:00:00.000Z" };
    const view = quota(source("cc-01", [reading(calendar)]), source("cc-02", [reading(calendar)]));
    expect(view.providers[0]?.accounts.map((c) => c.attribution)).toEqual(["unattributed", "unattributed"]);
  });

  it("leaves a group alone when one machine has two matching instances", () => {
    const view = quota(
      source("cc-01", [reading(), reading({ instanceId: "codex-2" })]),
      source("cc-02", [reading()]),
    );
    expect(view.providers[0]?.accounts).toHaveLength(3);
    expect(view.providers[0]?.accounts.every((c) => c.attribution === "unattributed")).toBe(true);
  });

  it("keeps the inferred card id while machines join or leave", () => {
    const ids = [["cc-01", "cc-02"], ["cc-02", "cc-03"], ["cc-00", "cc-01", "cc-02"]].map((nodes) => {
      const view = quota(...nodes.map((n) => source(n, [reading()])));
      const card = view.providers[0]?.accounts[0];
      expect(card?.attribution).toBe("inferred");
      return card?.id;
    });
    expect(new Set(ids).size).toBe(1);
    expect(ids[0]).toMatch(/^codex:likely:[0-9a-f]{8}$/);
  });

  it("drops a CLI that is not installed from the quiet list whatever its reason", () => {
    const missing = makeEntry({ instanceId: "cursor", driver: "cursor", withWindows: false });
    const signedOut: ServerProviderEntry = {
      ...missing,
      probe: { ...missing.probe, installed: false, status: "error", auth: { status: "unauthenticated" } },
    };
    const view = quota(source("cc-01", [signedOut]));
    expect(view.quiet).toHaveLength(0);
  });
});

describe("Antigravity 0% left unattributed fleet deduplication (ToS-safe rolling reset matching)", () => {
  const WEEKLY_RESET = "2026-12-13T08:17:43.000Z";

  function makeAntigravityEntry(input: {
    readonly instanceId?: string;
    readonly checkedAt: string;
    readonly route?: "native" | "custom";
    readonly label?: string;
    readonly endpoint?: string;
    readonly weeklyUsedPercent?: number;
    readonly weeklyResetsAt?: string;
    readonly fiveHourWindow?: "untouched-null" | "untouched-epoch" | "omitted" | { usedPercent: number; resetsAt: string };
  }): ServerProviderEntry {
    const windows: NonNullable<ServerProviderEntry["usage"]>["windows"] = [];
    const fiveHour = input.fiveHourWindow;
    if (fiveHour !== "omitted") {
      windows.push({
        id: "gemini-5h",
        kind: "session",
        label: "Gemini Models · 5-hour",
        windowDurationMins: 300,
        usedPercent: 0,
        ...(fiveHour === "untouched-epoch" ? { resetsAt: "1970-01-01T00:00:00.000Z" } : {}),
        ...(typeof fiveHour === "object" ? fiveHour : {}),
      });
    }
    windows.push({
      id: "gemini-weekly",
      kind: "weekly",
      label: "Gemini Models · Weekly",
      usedPercent: input.weeklyUsedPercent ?? 100,
      resetsAt: input.weeklyResetsAt ?? WEEKLY_RESET,
      windowDurationMins: 10080,
    });
    const instanceId = input.instanceId ?? "antigravity";
    const entry = makeEntry({ ...input, instanceId, driver: "antigravity", withWindows: false });
    const auth = entry.probe.auth;
    return {
      ...entry,
      probe: { ...entry.probe, auth: { ...auth, status: input.route !== undefined ? "unknown" : "authenticated" } },
      usage: {
        providerInstanceId: instanceId,
        checkedAt: input.checkedAt,
        ...(input.route !== undefined ? { route: input.route } : {}),
        windows,
      },
    };
  }

  it("folds 9 machines signed into the same Antigravity account at 0% weekly left (untouched 5h, ±2s rolling jitter) into 1 inferred card", () => {
    const sources: FleetMachineProviderSource[] = [
      source("node-local", [
        makeAntigravityEntry({
          checkedAt: "2026-12-07T11:59:00.000Z",
          label: "Google Sign-In",
          weeklyResetsAt: WEEKLY_RESET,
          fiveHourWindow: "untouched-null",
        }),
      ], { name: "MacBook Pro", isLocal: true }),
      ...Array.from({ length: 8 }, (_, idx) => {
        // Slight timestamp jitter across machines and mixed untouched 5h representations.
        const entry = makeAntigravityEntry({
          checkedAt: `2026-12-07T11:5${idx}:00.000Z`,
          route: "native",
          weeklyResetsAt: `2026-12-13T08:17:${43 + idx % 3}.000Z`,
          fiveHourWindow: idx % 3 === 0 ? "untouched-null" : idx % 3 === 1 ? "untouched-epoch" : "omitted",
        });
        return source(`node-cc-${idx + 1}`, [entry], {
          name: `cc-0${idx + 1}`,
          lastSeenAt: "2026-12-07T11:58:00.000Z",
          entriesFrom: "fleetUsage",
        });
      }),
    ];

    const view = quota(...sources);
    const ag = view.providers.find((p) => p.driver === "antigravity");
    expect(ag?.accounts).toHaveLength(1);
    const card = ag?.accounts[0];
    expect(card?.attribution).toBe("inferred");
    expect(card?.status).toBe("exhausted");
    expect(card?.machines).toHaveLength(9);
    expect(card?.freshestMachineName).toBe("MacBook Pro");
    expect(ag?.machineCount).toBe(9);
    expect(view.totalAccountCount).toBe(1);
  });

  it("still knows one account on two machines by its Claude and GPT reset, which no card shows", () => {
    const withClaude = (nodeId: string, claudeResetsAt: string): FleetMachineProviderSource => {
      const entry = makeAntigravityEntry({ checkedAt: "2026-12-07T11:59:00.000Z", route: "native", weeklyUsedPercent: 0, weeklyResetsAt: "1970-01-01T00:00:00.000Z" });
      const usage = entry.usage!;
      const claude = { id: "3p-weekly", kind: "weekly" as const, label: "Claude and GPT models · Weekly", usedPercent: 96, resetsAt: claudeResetsAt, windowDurationMins: 10080 };
      const entries = [{ ...entry, usage: { ...usage, windows: [...usage.windows, claude, claude] } }];
      return source(nodeId, entries, { lastSeenAt: "2026-12-07T11:59:00.000Z", entriesFrom: "fleetUsage" });
    };
    const accounts = (second: string) =>
      quota(withClaude("cc-01", WEEKLY_RESET), withClaude("cc-02", second))
        .providers.find((p) => p.driver === "antigravity")?.accounts;
    const same = accounts("2026-12-13T08:17:44.000Z");
    expect(same).toHaveLength(1);
    expect(same?.[0]?.machines).toHaveLength(2);
    expect(same?.[0]?.status).toBe("live");
    expect(same?.[0]?.windows.map((w) => w.id)).toEqual(["gemini-5h", "gemini-weekly"]);
    expect(accounts("2026-12-13T09:17:43.000Z")).toHaveLength(2);
  });

  it("keeps distinct Antigravity accounts apart when rolling weekly resets differ beyond 2s, and never mixes native with custom or route-less", () => {
    const remote = (n: number, input: Parameters<typeof makeAntigravityEntry>[0]) =>
      source("m" + n, [makeAntigravityEntry(input)], {
        name: "cc-0" + n,
        lastSeenAt: input.checkedAt,
        entriesFrom: "fleetUsage",
      });
    const checkedAt = "2026-12-07T11:58:00.000Z";
    const view = quota(
      remote(1, { checkedAt: "2026-12-07T11:59:00.000Z", route: "native", weeklyResetsAt: WEEKLY_RESET }),
      remote(2, { checkedAt, route: "native", weeklyResetsAt: "2026-12-13T08:17:55.000Z" }),
      remote(3, { checkedAt, route: "custom", weeklyResetsAt: WEEKLY_RESET }),
      remote(4, { checkedAt, weeklyResetsAt: WEEKLY_RESET }),
    );
    const ag = view.providers.find((p) => p.driver === "antigravity");
    expect(ag?.accounts).toHaveLength(4);
    expect(ag?.accounts.every((a) => a.attribution === "unattributed")).toBe(true);
  });
});
