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
const window = {
  id: "five_hour",
  kind: "session",
  label: "Session",
  usedPercent: 40,
  windowDurationMins: 300,
  resetsAt: "2026-09-03T14:00:00.000Z",
} as const;
const source = {
  id: UsageLimitSourceId.make("hub"),
  kind: "cliproxy" as const,
  label: "hub",
  checkedAt,
};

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

it("does not offer redemption when the chosen hub credit has no id", () => {
  const limits = { checkedAt, windows: [window] };
  const selected = provider({
    usageLimits: limits,
    auth: { status: "authenticated", email: "same@example.com" },
  });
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
