import {
  EnvironmentId,
  ProviderDriverKind,
  type UsageLimitSourceAccount,
  UsageLimitSourceId,
} from "@goat2/contracts";
import { expect, it } from "vite-plus/test";

import { collectLimitNotices } from "./usageLimits.ts";

const window = {
  id: "five_hour",
  kind: "session",
  label: "Session",
  usedPercent: 40,
  windowDurationMins: 300,
  resetsAt: "2026-09-03T14:00:00.000Z",
} as const;

it("hides a failed account only when another environment read the same verified login, never anonymous seats", () => {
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
      usageLimitSources: [
        {
          id: UsageLimitSourceId.make("hub"),
          kind: "cliproxy" as const,
          label: "hub",
          checkedAt,
          accounts: [seat],
        },
      ],
    },
  });
  const hosts = new Map([[EnvironmentId.make("a"), hub("Desktop", failed)]]);
  expect(collectLimitNotices(hosts)).toEqual(["hub · tg@example.com: HTTP 429"]);
  hosts.set(EnvironmentId.make("b"), hub("WSL", { ...read, workspaceId: "ws-1" }));
  expect(collectLimitNotices(hosts)).toEqual([]);
  const { email: _failedEmail, ...anonymousFailed } = failed;
  const { email: _readEmail, ...anonymousRead } = read;
  hosts.set(EnvironmentId.make("a"), hub("Desktop", anonymousFailed));
  hosts.set(EnvironmentId.make("b"), hub("WSL", anonymousRead));
  expect(collectLimitNotices(hosts)).toEqual(["Desktop · hub · claude-tg@example.com: HTTP 429"]);
});
