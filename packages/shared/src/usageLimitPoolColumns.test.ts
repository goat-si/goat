import { ProviderDriverKind } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";
import { collectLimitPools, type LimitAccount } from "./usageLimits.ts";

const now = Date.parse("2026-09-03T12:00:00.000Z");
const window = {
  id: "five_hour",
  kind: "session",
  label: "Session",
  usedPercent: 40,
  windowDurationMins: 300,
  resetsAt: "2026-09-03T14:00:00.000Z",
} as const;
const weekly = {
  ...window,
  id: "seven_day",
  kind: "weekly",
  label: "Weekly",
  windowDurationMins: 7 * 24 * 60,
} as const;

const account = (key: string, windows: LimitAccount["limits"]["windows"]): LimitAccount => ({
  key,
  driver: ProviderDriverKind.make("claudeAgent"),
  displayName: key,
  email: undefined,
  plan: undefined,
  accentColor: undefined,
  environments: [],
  sourceLabel: "Hub",
  redeem: null,
  limits: { checkedAt: "2026-09-03T11:00:00.000Z", windows },
});

describe("pooled account columns", () => {
  it("excludes weekly-blocked sessions from the pool without mutating input snapshots", () => {
    const blocked = account("blocked", [
      window,
      { ...weekly, usedPercent: 100 },
      { ...weekly, id: "seven_day_fable", usedPercent: 20 },
    ]);
    const accounts = [
      blocked,
      account("available", [
        { ...window, usedPercent: 20 },
        { ...weekly, usedPercent: 99 },
        { ...weekly, id: "seven_day_fable", usedPercent: 40 },
      ]),
      { ...blocked, key: "cursor", driver: ProviderDriverKind.make("cursor") },
    ];
    const snapshot = structuredClone(accounts);
    const [claude, cursor] = collectLimitPools(accounts, now);
    expect(claude?.windows.map((row) => row.remainingPercent)).toEqual([40, 1, 70]);
    expect(cursor?.windows.map((row) => row.remainingPercent)).toEqual([60, 0, 80]);
    expect(accounts).toEqual(snapshot);
  });
});
