import {
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  type UsageLimitSourceAccount,
  UsageLimitSourceId,
} from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { collectLimitAccounts, collectProviderUsageLimits } from "./usageLimits.ts";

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
const laptop = { entry: { target: { label: "Laptop" } } };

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

describe("usage account isolation and credit redemption", () => {
  it("keeps one email in two workspaces apart and never assigns an ambiguous hub credit to a native row", () => {
    const workspaces = ["ws-a", "ws-b"].map((workspaceId) =>
      provider({
        instanceId: ProviderInstanceId.make(workspaceId),
        usageLimits: { checkedAt, windows: [window] },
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

  it.each([
    ["remote hub under environment-local ids", "http://hub.example:8317", "laptop-hub", "http://hub.example:8317"],
    ["two paths of one origin", "https://proxy.example/team-a", "hub-b", "https://proxy.example/team-b"],
    ["IPv6 loopback", "http://[::1]:8317", "hub", "http://[::1]:8317"],
    ["mapped IPv4 loopback", "http://[::ffff:7f00:1]:8317", "hub", "http://[::ffff:7f00:1]:8317"],
    ["private address", "http://192.168.1.3", "hub", "http://192.168.1.3"],
    ["no endpoint", undefined, "hub", undefined],
  ] as const)(
    "keeps anonymous hub accounts separate across environments: %s",
    (_, firstEndpoint, secondId, secondEndpoint) => {
      const seat: UsageLimitSourceAccount = {
        id: "claude-team-seat.json",
        driver: claude,
        usageLimits: { checkedAt, windows: [window] },
      };
      const hubAt = (id: string, endpoint: string | undefined) => ({
        ...source,
        id: UsageLimitSourceId.make(id),
        ...(endpoint ? { origin: new URL(endpoint).origin, endpoint } : {}),
        accounts: [seat],
      });
      const input = new Map([
        [
          EnvironmentId.make("env-a"),
          {
            ...laptop,
            serverConfig: { providers: [], usageLimitSources: [hubAt("hub", firstEndpoint)] },
          },
        ],
        [
          EnvironmentId.make("env-b"),
          {
            entry: { target: { label: "Desktop" } },
            serverConfig: { providers: [], usageLimitSources: [hubAt(secondId, secondEndpoint)] },
          },
        ],
      ]);
      expect(collectLimitAccounts(input)).toHaveLength(2);
    },
  );

  it("redeems through the hub when it holds a credit even with a fresher native read", () => {
    const email = "same@example.com";
    const native = provider({
      driver: claude,
      instanceId: ProviderInstanceId.make("claude"),
      auth: { status: "authenticated", email },
      usageLimits: {
        checkedAt: "2026-09-03T11:30:00.000Z",
        windows: [window],
        resetCredits: { availableCount: 3, nextCreditId: "native-credit" },
      },
    });
    const [account] = collectLimitAccounts(
      new Map([
        [
          EnvironmentId.make("env-a"),
          {
            ...laptop,
            serverConfig: {
              providers: [native],
              usageLimitSources: [
                {
                  ...source,
                  accounts: [
                    {
                      id: "claude-same@example.com.json",
                      driver: claude,
                      email,
                      usageLimits: {
                        checkedAt,
                        windows: [{ ...window, usedPercent: 55 }],
                        resetCredits: { availableCount: 2, nextCreditId: "hub-credit" },
                      },
                    },
                  ],
                },
              ],
            },
          },
        ],
      ]),
    );
    expect(account?.redeem).toEqual({
      environmentId: "env-a",
      input: { sourceId: "hub", accountId: "claude-same@example.com.json", creditId: "hub-credit" },
    });
    expect(account?.limits.resetCredits?.availableCount).toBe(3);
  });
});
