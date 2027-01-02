/** What an update changes in an installed app, as the host compared them. */
export interface AppUpdateDiff {
  /** Stands for everything below. The host refuses an update when something else would change by then. */
  readonly id: string;
  readonly fromVersion: string;
  readonly toVersion: string;
  readonly isDowngrade: boolean;
  readonly addedPermissions: readonly string[];
  readonly addedTools: readonly string[];
  readonly changedTools: readonly string[];
  readonly removedTools: readonly string[];
  readonly addedNetworkOrigins: readonly string[];
  /** It runs another program, or the same one with other code. */
  readonly sidecarChanged: boolean;
  readonly revokesOwnerAgents: boolean;
  /** The grants that are on now and off after the update. */
  readonly pausedGrants: readonly string[];
}

const LISTS = ["addedPermissions", "addedTools", "changedTools", "removedTools", "addedNetworkOrigins", "pausedGrants"] as const;
const FLAGS = ["isDowngrade", "sidecarChanged", "revokesOwnerAgents"] as const;
const TEXTS = ["id", "fromVersion", "toVersion"] as const;

/** Undefined: the app is not installed from there, or the host is older and does not say all of it. */
export function readUpdateDiff({ updateDiff }: Record<string, unknown>): AppUpdateDiff | undefined {
  if (!updateDiff || typeof updateDiff !== "object") return undefined;
  const diff = updateDiff as Record<string, unknown>;
  const isList = (value: unknown) => Array.isArray(value) && value.every((each) => typeof each === "string");
  return LISTS.every((name) => isList(diff[name])) && FLAGS.every((name) => typeof diff[name] === "boolean") &&
    TEXTS.every((name) => typeof diff[name] === "string") ? updateDiff as AppUpdateDiff : undefined;
}

/** Whether a person has to read the changes first. Tools that are only gone, and other files, are no reason. */
export const needsConsent = (diff: AppUpdateDiff) => diff.isDowngrade || diff.sidecarChanged || diff.revokesOwnerAgents ||
  [diff.addedPermissions, diff.addedTools, diff.changedTools, diff.addedNetworkOrigins, diff.pausedGrants].some((list) => list.length > 0);
