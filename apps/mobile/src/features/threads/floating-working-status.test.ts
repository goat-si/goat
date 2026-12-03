import type { OrchestrationV2ProviderGoal } from "@goat/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn() }));
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: { runStopAtom: vi.fn(), startHoldAtom: vi.fn() },
}));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: { stopHeldTurn: { permissionAtom: vi.fn() } },
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));

import { goalFloatingStatus } from "./floating-working-status";

describe("goalFloatingStatus", () => {
  it("reports Pursuing goal with usage while working and Goal set while idle", () => {
    const goal: OrchestrationV2ProviderGoal = {
      objective: "Align mobile composer status",
      status: "active",
      tokensUsed: 12_000,
      tokenBudget: 50_000,
      timeUsedSeconds: 180,
      checks: 2,
    };
    const active = (goalFloatingStatus as (g: OrchestrationV2ProviderGoal, working?: boolean) => ReturnType<typeof goalFloatingStatus>)(
      goal,
      true,
    );
    expect(active).toEqual({
      kind: "goal",
      label: "Pursuing goal · 12k / 50k tokens · 3m 0s · 2 checks",
      accessibilityLabel:
        "Pursuing goal · 12k / 50k tokens · 3m 0s · 2 checks: Align mobile composer status",
    });

    const idle = goalFloatingStatus(goal);
    expect(idle).toEqual({
      kind: "goal",
      label: "Goal set · 12k / 50k tokens · 3m 0s · 2 checks",
      accessibilityLabel:
        "Goal set · 12k / 50k tokens · 3m 0s · 2 checks: Align mobile composer status",
    });
  });
});
