// Moved from packages/v1 client-runtime connection/presentation.ts and operations/projects.ts (Cut 2B): where a
// connection to an environment stands, and what a client may start there in each phase.
export type EnvironmentConnectionPhase =
  | "available"
  | "offline"
  | "connecting"
  | "reconnecting"
  | "connected"
  | "error"
  | "unsupported";

/** A new project needs a live connection to the environment that will hold it. */
export function canCreateProjectInEnvironment(
  connectionPhase: EnvironmentConnectionPhase | null | undefined,
): boolean {
  return connectionPhase === "connected";
}

/** A folder listing can be fetched ahead of time only over a live connection. */
export function canPreloadBrowsePath(
  connectionPhase: EnvironmentConnectionPhase | null | undefined,
): boolean {
  return connectionPhase === "connected";
}
