// Settings → Hub's device labels that need no contract data: the setup step outcomes, the notes
// under Child setup, and the sentences a client shows when the hub saved a switch other than asked.
// Pure: no imports. The device list itself stays in packages/client-runtime/src/hubDevices.ts.

/** A Child setup step's state (OpenCodexChildSetup steps in packages/contracts). */
export type ChildSetupStepOutcome = "pending" | "running" | "succeeded" | "failed";
