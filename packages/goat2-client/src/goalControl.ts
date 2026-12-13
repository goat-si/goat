import type { GoalControlAction, MachineRef } from "@goat2/contracts-rs";

export function canPauseGoal(goal: { readonly status: string } | null | undefined): boolean {
  return goal?.status === "active";
}

export function canResumeGoal(
  goal: { readonly status: string } | null | undefined,
  isWorking: boolean,
): boolean {
  if (!goal || isWorking) return false;
  return goal.status !== "active" && goal.status !== "complete";
}

export function buildGoalControlCommand(params: {
  readonly threadId: string;
  readonly action: GoalControlAction;
  readonly machine?: MachineRef | null | undefined;
}) {
  return {
    type: "goal_control" as const,
    threadId: params.threadId,
    action: params.action,
    ...(params.machine ? { machine: params.machine } : {}),
  };
}
