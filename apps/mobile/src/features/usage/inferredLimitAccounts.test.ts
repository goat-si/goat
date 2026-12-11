import { EnvironmentId, type ServerProvider } from "@goat2/contracts";
import type { LimitPresentations } from "@goat2/shared/usageLimits";
import { limitBoard } from "@goat2/shared/usageLimitsBoard";
import { describe, expect, it } from "vite-plus/test";

import { withInferredRollingAccountKeys } from "./inferredLimitAccounts";

const NOW = Date.parse("2026-12-07T12:00:00.000Z");

function makeAntigravityProvider(input: {
  readonly checkedAt: string;
  readonly weeklyResetsAt: string;
  readonly includeUntouched5h?: boolean;
  readonly endpoint?: string;
}): ServerProvider {
  return {
    instanceId: "antigravity",
    driver: "antigravity",
    displayName: "Antigravity",
    enabled: true,
    status: "ready",
    installed: true,
    auth: {
      status: "authenticated",
      label: "Google Sign-In",
      ...(input.endpoint ? { endpoint: input.endpoint } : {}),
    },
    models: [],
    usageLimits: {
      checkedAt: input.checkedAt,
      windows: [
        ...(input.includeUntouched5h !== false
          ? [
              {
                id: "gemini-5h",
                kind: "session" as const,
                label: "5-hour",
                usedPercent: 0,
                windowDurationMins: 300,
              },
            ]
          : []),
        {
          id: "gemini-weekly",
          kind: "weekly" as const,
          label: "Weekly",
          usedPercent: 100,
          resetsAt: input.weeklyResetsAt,
          windowDurationMins: 10080,
        },
      ],
    },
  } as unknown as ServerProvider;
}

describe("withInferredRollingAccountKeys (mobile parity)", () => {
  it("folds 5 environments sharing an unattributed 0%-left Antigravity account into 1 board row", () => {
    const presentations = new Map(
      Array.from({ length: 5 }, (_, i) => [
        EnvironmentId.make(`env-${i + 1}`),
        {
          entry: { target: { label: `Machine ${i + 1}` } },
          serverConfig: {
            providers: [
              makeAntigravityProvider({
                checkedAt: `2026-12-07T11:5${i}:00.000Z`,
                weeklyResetsAt: i % 2 === 0 ? "2026-12-13T08:17:43.000Z" : "2026-12-13T08:17:44.000Z",
                includeUntouched5h: i !== 3,
              }),
            ],
          },
        },
      ]),
    ) as unknown as LimitPresentations;

    // Without enrichment, limitBoard produces 5 separate rows/groups.
    const rawBoard = limitBoard(presentations, NOW);
    const rawRows = rawBoard.sections[0]?.groups.flatMap((g) => g.rows) ?? [];
    expect(rawRows).toHaveLength(5);

    // With rolling-reset dedup, all 5 fold into 1 account row listing all 5 machines.
    const deduped = withInferredRollingAccountKeys(presentations);
    const board = limitBoard(deduped, NOW);
    const rows = board.sections[0]?.groups.flatMap((g) => g.rows) ?? [];
    expect(rows).toHaveLength(1);
    expect(rows[0]?.status).toBe("blocked");
    expect(rows[0]?.account?.environments).toHaveLength(5);
  });

  it("keeps distinct Antigravity accounts and native-vs-custom routes separate", () => {
    const presentations = new Map([
      [
        EnvironmentId.make("env-a"),
        {
          entry: { target: { label: "Mac A" } },
          serverConfig: {
            providers: [
              makeAntigravityProvider({
                checkedAt: "2026-12-07T11:59:00.000Z",
                weeklyResetsAt: "2026-12-13T08:17:43.000Z",
              }),
            ],
          },
        },
      ],
      [
        EnvironmentId.make("env-b"),
        {
          entry: { target: { label: "Mac B" } },
          serverConfig: {
            providers: [
              makeAntigravityProvider({
                checkedAt: "2026-12-07T11:58:00.000Z",
                weeklyResetsAt: "2026-12-13T08:17:58.000Z",
              }),
            ],
          },
        },
      ],
      [
        EnvironmentId.make("env-c"),
        {
          entry: { target: { label: "Mac C" } },
          serverConfig: {
            providers: [
              makeAntigravityProvider({
                checkedAt: "2026-12-07T11:58:00.000Z",
                weeklyResetsAt: "2026-12-13T08:17:43.000Z",
                endpoint: "https://proxy.example",
              }),
            ],
          },
        },
      ],
    ]) as unknown as LimitPresentations;

    const board = limitBoard(withInferredRollingAccountKeys(presentations), NOW);
    const rows = board.sections[0]?.groups.flatMap((g) => g.rows) ?? [];
    expect(rows).toHaveLength(3);
  });
});
