// Whether pending background work holds a finished turn open, for the GOAT 2 composer banners. Same rule and output
// as GOAT 1's backgroundWorkHoldsCompletion in packages/shared/src/orchestrationV2PendingBackgroundWork.ts, kept
// local so the seam does not reach into the lifted v1 packages. The task kinds are declared here with the same literals as
// GOAT 1's OrchestrationV2PendingBackgroundTask (a type test keeps them equal).

/** The fields of a pending background task this rule reads. */
export interface BackgroundWorkHoldInput {
  readonly kind: "subagent" | "command" | "monitor" | "background_task" | "workflow";
  readonly awaited?: true | undefined;
}

export function backgroundWorkHoldsCompletion(tasks: ReadonlyArray<BackgroundWorkHoldInput>): boolean {
  return tasks.some(
    (task) => task.awaited === true || backgroundWorkKindHoldsCompletion(task.kind),
  );
}

// Commands and monitors are as often a dev server or its watchdog as a wait, so they hold
// only when the agent marks them awaited.
function backgroundWorkKindHoldsCompletion(kind: BackgroundWorkHoldInput["kind"]): boolean {
  switch (kind) {
    case "command":
    case "monitor":
      return false;
    case "subagent":
    case "background_task":
    case "workflow":
      return true;
  }
}
