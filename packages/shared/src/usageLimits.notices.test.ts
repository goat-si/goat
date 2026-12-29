import {
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  type UsageLimitSourceAccount,
  UsageLimitSourceId,
} from "@goat2/contracts";
import { expect, it } from "vite-plus/test";

import { collectLimitNotices } from "./usageLimits.ts";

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

const window = {
  id: "five_hour",
  kind: "session",
  label: "Session",
  usedPercent: 40,
  windowDurationMins: 300,
  resetsAt: "2026-09-03T14:00:00.000Z",
} as const;

it("hides a failed account only when another environment read the same login", () => {
  const checkedAt = "2026-09-03T11:00:00.000Z";
  const account = {
    id: "claude-tg@example.com.json",
    driver: ProviderDriverKind.make("claudeAgent"),
    email: "tg@example.com",
  };
  const failed = {
    ...account,
    usageLimits: {
      checkedAt,
      windows: [],
      unavailable: { reason: "probeFailed" as const, message: "HTTP 429" },
    },
  };
  const read = { ...account, usageLimits: { checkedAt, windows: [window] } };
  const hub = (label: string, seat: UsageLimitSourceAccount) => ({
    entry: { target: { label } },
    serverConfig: {
      providers: [],
      usageLimitSources: [{
        id: UsageLimitSourceId.make("hub"),
        kind: "cliproxy" as const,
        label: "hub",
        checkedAt,
        accounts: [seat],
      }],
    },
  });
  const hosts = new Map([[EnvironmentId.make("a"), hub("Desktop", failed)]]);
  expect(collectLimitNotices(hosts)).toEqual(["hub · tg@example.com: HTTP 429"]);
  for (const seat of [read, { ...read, workspaceId: "ws-1" }]) {
    hosts.set(EnvironmentId.make("b"), hub("WSL", seat));
    expect(collectLimitNotices(hosts)).toEqual([]);
  }
  const { email: _failedEmail, ...anonymousFailed } = failed;
  const { email: _readEmail, ...anonymousRead } = read;
  hosts.set(EnvironmentId.make("a"), hub("Desktop", anonymousFailed));
  hosts.set(EnvironmentId.make("b"), hub("WSL", anonymousRead));
  expect(collectLimitNotices(hosts)).toEqual(["Desktop · hub · claude-tg@example.com: HTTP 429"]);
});

it("deduplicates notices across identical host labels and ignores unsupported probes without a reason", () => {
  const notices = (reason: "unsupported" | "probeFailed") => {
    const failed = provider({
      usageLimits: { checkedAt: "2026-09-03T11:00:00.000Z", windows: [], unavailable: { reason } },
    });
    const host = { entry: { target: { label: "Host" } }, serverConfig: { providers: [failed] } };
    return collectLimitNotices(new Map([[EnvironmentId.make("a"), host], [EnvironmentId.make("b"), host]]));
  };
  expect(notices("probeFailed")).toHaveLength(1);
  expect(notices("unsupported")).toEqual([]);
});
