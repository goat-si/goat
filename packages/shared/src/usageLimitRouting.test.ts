import {
  ProviderDriverKind,
  ProviderInstanceId,
  UsageLimitSourceId,
  type ServerProvider,
} from "@goat2/contracts";
import { expect, it } from "vite-plus/test";
import { collectProviderUsageLimits } from "./usageLimits.ts";

const now = Date.parse("2026-09-03T12:00:00.000Z");
const checkedAt = "2026-09-03T11:00:00.000Z";
const limits = {
  checkedAt,
  windows: [
    {
      id: "five_hour",
      kind: "session",
      label: "Session",
      usedPercent: 40,
      windowDurationMins: 300,
      resetsAt: "2026-09-03T14:00:00.000Z",
    },
  ],
} as const;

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

it("routes a proxied instance only to hub accounts on its matching origin without leaking unrelated logins", () => {
  const selected = provider({
    usageLimits: limits,
    auth: { status: "authenticated", email: "same@example.com" },
  });
  const proxy = provider({
    instanceId: ProviderInstanceId.make("claudex"),
    driver: ProviderDriverKind.make("claudeAgent"),
    auth: { status: "authenticated", type: "customEndpoint", endpoint: "http://hub:8317" },
  });
  const unrelated = provider({
    instanceId: ProviderInstanceId.make("codex-personal"),
    usageLimits: limits,
    auth: { status: "authenticated", email: "personal@example.com" },
  });
  const routed = [
    {
      id: UsageLimitSourceId.make("hub"),
      kind: "cliproxy" as const,
      label: "Accounts",
      origin: "http://hub:8317",
      checkedAt,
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
