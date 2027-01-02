import type { InstalledGoatApp } from "./types.ts";

/** What an update changes in an installed app, as the host compared them. */
export interface AppUpdateDiff {
  /** Stands for everything below. The host refuses an update when something else would change by then. An older one has none. */
  readonly id?: string | undefined;
  /** What the host compared with. An older one names only the files. */
  readonly fromBundleId?: string | undefined;
  readonly fromSource?: InstalledGoatApp["source"] | undefined;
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
const TEXTS = ["fromVersion", "toVersion"] as const;
/** What an older host does not say. The card names the paused grants after the update there. */
const UNSAID = { addedNetworkOrigins: [], pausedGrants: [], sidecarChanged: false, revokesOwnerAgents: false };

/** Undefined: the app is not installed from there. Null: nobody can tell what the update changes. */
export function readUpdateDiff({ updateDiff }: Record<string, unknown>): AppUpdateDiff | undefined | null {
  if (updateDiff === undefined || updateDiff === null) return undefined;
  const diff: Record<string, unknown> = { ...UNSAID, ...(updateDiff as Record<string, unknown>) };
  const isList = (value: unknown) => Array.isArray(value) && value.every((each) => typeof each === "string");
  return LISTS.every((name) => isList(diff[name])) && FLAGS.every((name) => typeof diff[name] === "boolean") &&
    TEXTS.every((name) => typeof diff[name] === "string") && ["string", "undefined"].includes(typeof diff.id) ? diff as unknown as AppUpdateDiff : null;
}

/** Whether the host compared the update with the app as this window shows it. Somebody can choose another version while the host downloads. */
export const isComparedWith = ({ bundleId, source }: InstalledGoatApp, { fromBundleId, fromSource }: AppUpdateDiff) =>
  (fromBundleId === undefined || fromBundleId === bundleId) &&
  (!fromSource || (["kind", "commitSha", "releaseTag", "assetSha256"] as const).every((name) => fromSource[name] === source[name]));

/** Whether a person has to read the changes first. Tools that are only gone, and other files, are no reason. */
export const needsConsent = (diff: AppUpdateDiff) => diff.isDowngrade || diff.sidecarChanged || diff.revokesOwnerAgents ||
  [diff.addedPermissions, diff.addedTools, diff.changedTools, diff.addedNetworkOrigins, diff.pausedGrants].some((list) => list.length > 0);
