// Settings → Hub's device labels that need no contract data: the setup step outcomes, the notes
// under Child setup, and the sentences a client shows when the hub saved a switch other than asked.
// Pure: no imports. The device list itself stays in packages/v1/client-runtime/src/hubDevices.ts.

/** A Child setup step's state (OpenCodexChildSetup steps in packages/v1/contracts). */
export type ChildSetupStepOutcome = "pending" | "running" | "succeeded" | "failed";

export const CHILD_STEP_OUTCOME_LABEL: Record<ChildSetupStepOutcome, string> = {
  pending: "Waiting",
  running: "In progress",
  succeeded: "Done",
  failed: "Failed",
};

export const CHILD_SETUP_QUOTA_NOTE =
  "Setup ends with one small request through Home, using its shared quota.";
export const CHILD_SETUP_PERMISSION_NOTE =
  "Managing this device needs permission on the selected Home.";

/** "Codex CLI missing" or "Codex and Claude CLIs missing", for clients that show English. */
export function missingCliLabel(names: ReadonlyArray<string>): string {
  if (names.length === 1) return names[0] + " CLI missing";
  return names.slice(0, -1).join(", ") + " and " + names.at(-1) + " CLIs missing";
}

/**
 * Checks a saved cloud auto-join switch against what the hub answered. An older hub has no switch:
 * its answer decodes as on, which is true there, since it always joins its cloud machines.
 */
export function cloudAutoJoinSaveError(requested: boolean, saved: boolean): string | null {
  return requested === saved
    ? null
    : "This hub runs an older GOAT that always joins its cloud machines. Update GOAT there to turn this off.";
}

export function connectHubProxySaveError(
  requested: boolean,
  saved: boolean | undefined,
): string | null {
  return requested === (saved ?? false)
    ? null
    : "Update GOAT on the hub to allow GOAT Connect devices to reach hub devices.";
}

/** The hub answered the switch off: an older hub drops it from the patch, and a hub turned off keeps it off. */
export function disposableSwitchSaveError(requested: boolean, saved: boolean): string | null {
  return requested && !saved
    ? "The hub kept this switch off: the hub was turned off, or its GOAT predates disposable machines. If the hub is on, update GOAT there."
    : null;
}
