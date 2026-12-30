import {
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  UsageLimitSourceId,
} from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { collectProviderUsageLimits } from "./usageLimits.ts";

const now = Date.parse("2026-09-03T12:00:00.000Z");
const checkedAt = "2026-09-03T11:00:00.000Z";
const window = {
  id: "five_hour",
  kind: "session",
  label: "Session",
  usedPercent: 40,
  windowDurationMins: 300,
  resetsAt: "2026-09-03T14:00:00.000Z",
} as const;
const claude = ProviderDriverKind.make("claudeAgent");
const source = {
  id: UsageLimitSourceId.make("hub"),
  kind: "cliproxy" as const,
  label: "hub",
  checkedAt,
};
const limits = { checkedAt, windows: [window] } as const;

function provider(overrides: Partial<ServerProvider>): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make("codex"),
    driver: ProviderDriverKind.make("codex"),
    enabled: true,
    installed: true,
    version: null,
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt,
    models: [],
    slashCommands: [],
    skills: [],
    ...overrides,
  };
}

function selectedProvider() {
  return provider({
    usageLimits: limits,
    auth: { status: "authenticated", email: "same@example.com" },
  });
}

describe("usage account isolation and credit redemption", () => {
  it("keeps one email in two workspaces apart and never assigns an ambiguous hub credit to a native row", () => {
    const workspaces = ["ws-a", "ws-b"].map((workspaceId) =>
      provider({
        instanceId: ProviderInstanceId.make(workspaceId),
        usageLimits: limits,
        auth: { status: "authenticated", email: "same@example.com", workspaceId },
      }),
    );
    const hub = [
      {
        ...source,
        accounts: [
          {
            id: "duplicate",
            driver: ProviderDriverKind.make("codex"),
            email: "same@example.com",
            usageLimits: {
              checkedAt,
              windows: [window],
              resetCredits: { availableCount: 2, nextCreditId: "c" },
            },
          },
        ],
      },
    ];
    const report = collectProviderUsageLimits(workspaces[0]!.instanceId, workspaces, hub, now);
    expect(report?.accounts.map((account) => account.resetCreditInput)).toEqual([
      { instanceId: "ws-a" },
      { instanceId: "ws-b" },
      { sourceId: "hub", accountId: "duplicate", creditId: "c" },
    ]);
  });

  it("does not offer redemption when the chosen hub credit has no id", () => {
    const selected = selectedProvider();
    const hub = [
      {
        ...source,
        accounts: [
          {
            id: "duplicate",
            driver: selected.driver,
            email: "same@example.com",
            usageLimits: { ...limits, resetCredits: { availableCount: 2 } },
          },
        ],
      },
    ];
    const report = collectProviderUsageLimits(selected.instanceId, [selected], hub, now);
    expect(report?.accounts[0]?.limits.resetCredits?.availableCount).toBe(2);
    expect(report?.accounts[0]?.redeemable).toBe(false);
    expect(report?.accounts[0]?.resetCreditInput).toBeUndefined();
  });

  it("routes a proxied instance only to hub accounts on its matching origin without leaking unrelated logins", () => {
    const selected = selectedProvider();
    const proxy = provider({
      instanceId: ProviderInstanceId.make("claudex"),
      driver: claude,
      auth: { status: "authenticated", type: "customEndpoint", endpoint: "http://hub:8317" },
    });
    const unrelated = provider({
      instanceId: ProviderInstanceId.make("codex-personal"),
      usageLimits: limits,
      auth: { status: "authenticated", email: "personal@example.com" },
    });
    const routed = [
      {
        ...source,
        label: "Accounts",
        origin: "http://hub:8317",
        accounts: [
          { id: "duplicate", driver: selected.driver, email: "SAME@example.com", usageLimits: limits },
          { id: "oss", driver: selected.driver, models: ["gpt-5.6-sol"], usageLimits: limits },
        ],
      },
    ];
    expect(
      collectProviderUsageLimits(proxy.instanceId, [selected, proxy, unrelated], routed, now, "gpt-5.6-sol[1m]")
        ?.accounts.map((a) => a.id),
    ).toEqual(["codex", "hub:oss"]);
    const elsewhere = { ...proxy, auth: { ...proxy.auth, endpoint: "http://other:8317" } };
    expect(
      collectProviderUsageLimits(proxy.instanceId, [selected, elsewhere], routed, now, "gpt-5.6-sol"),
    ).toBeNull();
  });
});
