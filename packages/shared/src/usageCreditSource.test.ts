import { EnvironmentId, ProviderDriverKind, ProviderInstanceId, UsageLimitSourceId, type ServerProvider } from "@goat2/contracts";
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

it("redeems through the hub when it holds a credit even with a fresher native read", () => {
  const email = "same@example.com";
  const native: ServerProvider = {
    enabled: true,
    installed: true,
    version: null,
    status: "ready",
    checkedAt,
    models: [],
    slashCommands: [],
    skills: [],
    driver: claude,
    instanceId: ProviderInstanceId.make("claude"),
    auth: { status: "authenticated", email },
    usageLimits: {
      checkedAt: "2026-09-03T11:30:00.000Z",
      windows: [window],
      resetCredits: { availableCount: 3, nextCreditId: "native-credit" },
    },
  };
  const hub = {
    ...source,
    accounts: [{
      id: "claude-same@example.com.json",
      driver: claude,
      email,
      usageLimits: {
        checkedAt,
        windows: [{ ...window, usedPercent: 55 }],
        resetCredits: { availableCount: 2, nextCreditId: "hub-credit" },
      },
    }],
  };
  const serverConfig = { providers: [native], usageLimitSources: [hub] };
  const [account] = collectLimitAccounts(new Map([[EnvironmentId.make("env-a"), { ...laptop, serverConfig }]]));
  expect(account?.redeem).toEqual({
    environmentId: "env-a",
    input: { sourceId: "hub", accountId: "claude-same@example.com.json", creditId: "hub-credit" },
  });
  expect(account?.limits.resetCredits?.availableCount).toBe(3);
});
