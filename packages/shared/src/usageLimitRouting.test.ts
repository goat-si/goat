import { EnvironmentId, ProviderDriverKind, UsageLimitSourceId, type UsageLimitSourceAccount } from "@goat2/contracts";
import { expect, it } from "vite-plus/test";
import { collectLimitAccounts } from "./usageLimits.ts";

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
