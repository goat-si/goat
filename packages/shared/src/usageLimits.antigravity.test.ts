import {
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  UsageLimitSourceId,
} from "@goat2/contracts";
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

it("merges a local Antigravity login with its hub account by Google account fingerprint", () => {
  const antigravity = ProviderDriverKind.make("antigravity");
  const local: ServerProvider = {
    instanceId: ProviderInstanceId.make("antigravity"),
    driver: antigravity,
    enabled: true,
    installed: true,
    version: null,
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt,
    models: [],
    slashCommands: [],
    skills: [],
    usageLimits: {
      checkedAt,
      credentialFingerprint: "google-key",
      windows: [{ ...window, id: "gemini-weekly", usedPercent: 20 }],
    },
  };
  const accounts = collectLimitAccounts(
    new Map([
      [
        EnvironmentId.make("env-a"),
        {
          entry: { target: { label: "Laptop" } },
          serverConfig: {
            providers: [local],
            usageLimitSources: [
              {
                id: UsageLimitSourceId.make("hub"),
                kind: "cliproxy" as const,
                label: "hub",
                checkedAt,
                accounts: [
                  {
                    id: "antigravity-g@example.com.json",
                    driver: antigravity,
                    usageLimits: {
                      checkedAt: "2026-09-03T11:30:00.000Z",
                      credentialFingerprint: "google-key",
                      windows: [{ ...window, id: "gemini-weekly", usedPercent: 30 }],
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
  expect(accounts).toHaveLength(1);
  expect(accounts[0]?.limits.windows[0]?.usedPercent).toBe(30);
});
