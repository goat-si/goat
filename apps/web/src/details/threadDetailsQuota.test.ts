import { describe, expect, it } from "vitest";
import type { FleetMachineUsage, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { FleetUsageFeed } from "@goat2/client";
import type { PortProviderState } from "../providers/hostProviderPort.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { resolveThreadDetailsQuota } from "./threadDetailsQuota.ts";

const NOW = Date.parse("2026-12-13T12:00:00.000Z");
const LIVE_FEED: PortProviderState = {
  generation: 1,
  status: "live",
  providers: [],
  refusal: null,
  providerHandoff: false,
};
const EMPTY_FLEET: FleetUsageFeed = { supported: null, live: false, machines: [], refusal: null };
const BASE_CARD = thread_card__example as unknown as ThreadCard;

function makeEntry(input: {
  readonly instanceId: string;
  readonly driver?: string;
  readonly displayName?: string;
  readonly email?: string;
  readonly accountLabel?: string;
  readonly usedPercent?: number;
  readonly status?: "stale" | "unavailable";
  readonly usageInstanceId?: string;
  readonly omitUsage?: boolean;
}): ServerProviderEntry {
  const base = demoProviderEntries("2026-12-13T12:00:00.000Z").find((item) => item.instanceId === "codex")!;
  const { usage: _ignoredUsage, displayName: _ignoredDisplayName, ...baseWithoutOptionals } = base;
  return {
    ...baseWithoutOptionals,
    instanceId: input.instanceId,
    driver: input.driver ?? "antigravity",
    ...(input.displayName !== undefined ? { displayName: input.displayName } : {}),
    probe: {
      ...base.probe,
      auth: {
        ...base.probe.auth,
        ...(input.email !== undefined ? { email: input.email } : {}),
      },
    },
    ...(input.omitUsage
      ? {}
      : {
          usage: {
            providerInstanceId: input.usageInstanceId ?? input.instanceId,
            checkedAt: "2026-12-13T12:00:00.000Z",
            ...(input.accountLabel ? { accountLabel: input.accountLabel } : {}),
            ...(input.status ? { status: input.status } : {}),
            windows: [
              {
                id: "gemini-weekly",
                kind: "weekly",
                label: "Gemini Models · Weekly",
                usedPercent: input.usedPercent ?? 24,
              },
            ],
          },
        }),
  };
}

function makeCard(input: {
  readonly providerInstanceId: string;
  readonly modelInstanceId?: string;
  readonly machine?: { readonly nodeId: string; readonly name: string };
}): ThreadCard {
  return {
    ...BASE_CARD,
    ...(input.machine ? { machine: input.machine } : { machine: undefined }),
    engine: {
      ...BASE_CARD.engine,
      providerInstanceId: input.providerInstanceId,
      modelSelection: {
        instanceId: input.modelInstanceId ?? input.providerInstanceId,
        model: "gemini-4-neon",
      },
    },
  } as ThreadCard;
}

describe("resolveThreadDetailsQuota", () => {
  it("resolves a single local primary account cleanly without redundant accountLabel", () => {
    const primary = makeEntry({ instanceId: "antigravity", usedPercent: 24 });
    const result = resolveThreadDetailsQuota({
      card: makeCard({ providerInstanceId: "antigravity" }),
      entries: [primary],
      feed: LIVE_FEED,
      fleetUsage: EMPTY_FLEET,
      now: NOW,
    });
    expect(result.windows).toHaveLength(1);
    expect(result.windows[0]?.remaining).toBe(76);
    expect(result.accountLabel).toBeNull();
  });

  it("isolates local secondary account limits, uses privacy-safe labels (never raw email), and handles mid-thread switches", () => {
    const primary = makeEntry({
      instanceId: "antigravity",
      displayName: "Primary",
      email: "primary-secret@example.com",
      accountLabel: "pr***@example.com",
      usedPercent: 24,
    });
    const secondary = makeEntry({
      instanceId: "antigravity-work",
      email: "work-secret@example.com",
      accountLabel: "wo***@example.com",
      usedPercent: 6,
    });
    const entries = [primary, secondary];

    const onPrimary = resolveThreadDetailsQuota({
      card: makeCard({ providerInstanceId: "antigravity" }),
      entries,
      feed: LIVE_FEED,
      fleetUsage: EMPTY_FLEET,
      now: NOW,
    });
    expect(onPrimary.windows[0]?.remaining).toBe(76);
    expect(onPrimary.accountLabel).toBe("Primary");

    // Mid-thread switch to secondary immediately switches to 94% remaining and masked label (never raw email).
    const onSecondary = resolveThreadDetailsQuota({
      card: makeCard({ providerInstanceId: "antigravity-work" }),
      entries,
      feed: LIVE_FEED,
      fleetUsage: EMPTY_FLEET,
      now: NOW,
    });
    expect(onSecondary.windows[0]?.remaining).toBe(94);
    expect(onSecondary.accountLabel).toBe("wo***@example.com");
    expect(onSecondary.accountLabel).not.toContain("work-secret@example.com");
  });

  it("never falls back to primary account when secondary is unfetched, stale, unavailable, or mismatched", () => {
    const primary = makeEntry({ instanceId: "antigravity", usedPercent: 24 });
    const card = makeCard({ providerInstanceId: "antigravity-2" });

    for (const secondary of [
      makeEntry({ instanceId: "antigravity-2", omitUsage: true }),
      makeEntry({ instanceId: "antigravity-2", status: "stale", usedPercent: 5 }),
      makeEntry({ instanceId: "antigravity-2", status: "unavailable", usedPercent: 5 }),
      makeEntry({ instanceId: "antigravity-2", usageInstanceId: "antigravity", usedPercent: 5 }),
    ]) {
      const result = resolveThreadDetailsQuota({
        card,
        entries: [primary, secondary],
        feed: LIVE_FEED,
        fleetUsage: EMPTY_FLEET,
        now: NOW,
      });
      expect(result.windows).toEqual([]);
      expect(result.accountLabel).toBeNull();
    }
  });

  it("resolves remote Pen 2 peer thread strictly from remote fleetUsage and never falls back to local or remote primary", () => {
    const localPrimary = makeEntry({ instanceId: "antigravity", displayName: "Local Main", usedPercent: 24 });
    const machine = { nodeId: "node-studio", name: "Mac Studio" };
    const remoteMachineRow: FleetMachineUsage = {
      machine,
      state: "online",
      lastSeenAt: "2026-12-13T12:00:00.000Z",
      providers: [
        {
          instanceId: "antigravity",
          driver: "antigravity",
          displayName: "Studio Main",
          usage: {
            providerInstanceId: "antigravity",
            checkedAt: "2026-12-13T12:00:00.000Z",
            windows: [{ id: "gemini-weekly", kind: "weekly", label: "Gemini Models · Weekly", usedPercent: 40 }],
          },
        },
        {
          instanceId: "antigravity-alt",
          driver: "antigravity",
          displayName: "Studio Alt",
          usage: {
            providerInstanceId: "antigravity-alt",
            checkedAt: "2026-12-13T12:00:00.000Z",
            windows: [{ id: "gemini-weekly", kind: "weekly", label: "Gemini Models · Weekly", usedPercent: 8 }],
          },
        },
      ],
    };
    const liveFleet: FleetUsageFeed = { supported: true, live: true, machines: [remoteMachineRow], refusal: null };

    // Remote secondary account shows 92% left (never local primary 76% or remote primary 60%).
    const remoteAlt = resolveThreadDetailsQuota({
      card: makeCard({ providerInstanceId: "antigravity-alt", machine }),
      entries: [localPrimary],
      feed: LIVE_FEED,
      fleetUsage: liveFleet,
      now: NOW,
    });
    expect(remoteAlt.windows[0]?.remaining).toBe(92);
    expect(remoteAlt.accountLabel).toBe("Mac Studio · Studio Alt");

    // Remote missing instanceId fails closed (never remote primary or local primary).
    const remoteMissing = resolveThreadDetailsQuota({
      card: makeCard({ providerInstanceId: "antigravity-3", machine }),
      entries: [localPrimary],
      feed: LIVE_FEED,
      fleetUsage: liveFleet,
      now: NOW,
    });
    expect(remoteMissing.windows).toEqual([]);

    // Offline remote machine fails closed (never local primary).
    const remoteOffline = resolveThreadDetailsQuota({
      card: makeCard({ providerInstanceId: "antigravity", machine }),
      entries: [localPrimary],
      feed: LIVE_FEED,
      fleetUsage: { supported: true, live: true, machines: [{ ...remoteMachineRow, state: "offline" }], refusal: null },
      now: NOW,
    });
    expect(remoteOffline.windows).toEqual([]);

    // Unsupported or refused fleet feed fails closed (never local primary).
    for (const badFleet of [
      { supported: false, live: false, machines: [], refusal: null } satisfies FleetUsageFeed,
      { supported: true, live: false, machines: [remoteMachineRow], refusal: "Not authorized" } satisfies FleetUsageFeed,
    ]) {
      const res = resolveThreadDetailsQuota({
        card: makeCard({ providerInstanceId: "antigravity", machine }),
        entries: [localPrimary],
        feed: LIVE_FEED,
        fleetUsage: badFleet,
        now: NOW,
      });
      expect(res.windows).toEqual([]);
    }
  });
});
