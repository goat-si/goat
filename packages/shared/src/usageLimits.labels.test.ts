import {
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  UsageLimitSourceId,
} from "@goat2/contracts";
import { expect, it } from "vite-plus/test";

import { collectLimitAccounts } from "./usageLimits.ts";

const window = {
  id: "five_hour",
  kind: "session",
  label: "Session",
  usedPercent: 40,
  windowDurationMins: 300,
  resetsAt: "2026-09-03T14:00:00.000Z",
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
    checkedAt: "2026-09-03T11:00:00.000Z",
    models: [],
    slashCommands: [],
    skills: [],
    ...overrides,
  };
}

it("uses a hub label for a default-named provider and keeps a chosen account name", () => {
  const driver = ProviderDriverKind.make("claudeAgent");
  const checkedAt = "2026-09-03T11:00:00.000Z";
  const usageLimits = { checkedAt, windows: [window] };
  const providers = ["Claude", "Work"].map((displayName, i) => provider({
    displayName, driver, usageLimits,
    instanceId: ProviderInstanceId.make(i === 0 ? "claudeAgent" : "claude-work"),
    auth: { status: "authenticated", email: i + "@example.com" },
  }));
  const hub = {
    id: UsageLimitSourceId.make("hub"), kind: "cliproxy" as const, label: "hub", checkedAt,
    accounts: [0, 1].map((i) => ({ id: i + ".json", driver, usageLimits, email: i + "@example.com", label: "Personal" })),
  };
  const serverConfig = { providers, usageLimitSources: [hub] };
  const hosts = new Map([[EnvironmentId.make("a"), { entry: { target: { label: "Host" } }, serverConfig }]]);
  expect(collectLimitAccounts(hosts).map((account) => account.displayName)).toEqual(["Personal", "Work"]);
});
