// The web client groups app and plugin skills under apps and can retry workspace scans without a catalog digest.
import {
  BUILTIN_SKILL_SCOPE,
  type EnvironmentId,
  GOAT_SKILL_SCOPE,
  isProviderWorkspaceSnapshotCurrent,
  isProviderWorkspaceSnapshotPending,
  PROVIDER_WORKSPACE_SNAPSHOT_TTL_MS,
  type ProviderInstanceId,
  type ServerProvider,
  type ServerProviderSkill,
  type ServerProviderSlashCommand,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { deadlineStore } from "@goat2/client/clock";
import { providerWorkspaceRefreshKey } from "@goat2/client/runtime/providerWorkspaceRefreshKey";
import { type AtomCommand, runAtomCommand } from "./atomCommands.ts";

export type ProviderSkillSourceKind =
  | "builtin"
  | "goat"
  | "app"
  | "repo"
  | "project"
  | "personal"
  | "system"
  | "other";

function normalizePathSeparators(pathValue: string): string {
  return pathValue.replaceAll("\\", "/");
}

/** Users can invoke skills that the agent cannot start. Exclude disabled and agent-only skills. */
export function isProviderSkillUserInvocable(
  skill: Pick<ServerProviderSkill, "enabled" | "userInvocable">,
): boolean {
  return skill.enabled && skill.userInvocable !== false;
}

interface NamedSkill {
  readonly name: string;
  readonly pluginName?: string | undefined;
}

/** A command name without what harnesses put before a skill's name: "/ship" and "skill:ship" both run "ship". */
const commandKey = (name: string): string => name.trim().toLowerCase().replace(/^\//, "").replace(/^skill:/, "");

/** The names a harness may list a skill under as a command; a plugin's skill also goes by "plugin:name". */
function skillCommandKeys(skill: NamedSkill): string[] {
  const key = commandKey(skill.name);
  return skill.pluginName ? [key, `${skill.pluginName.trim().toLowerCase()}:${key}`] : [key];
}

/** The commands no visible skill already stands for. */
export function getProviderSlashCommandsForSlashMenu(
  slashCommands: ReadonlyArray<ServerProviderSlashCommand>,
  visibleSkills: ReadonlyArray<NamedSkill>,
): ServerProviderSlashCommand[] {
  const skillKeys = new Set(visibleSkills.flatMap(skillCommandKeys));
  return slashCommands.filter((command) => !skillKeys.has(commandKey(command.name)));
}

/** The skills no command already stands for. */
export function skillsWithoutCommand<Skill extends NamedSkill>(
  skills: ReadonlyArray<Skill>,
  slashCommands: ReadonlyArray<ServerProviderSlashCommand>,
): Skill[] {
  const commandKeys = new Set(slashCommands.map((command) => commandKey(command.name)));
  return skills.filter((skill) => !skillCommandKeys(skill).some((key) => commandKeys.has(key)));
}

function isHarnessPluginPath(path: string): boolean {
  const parts = normalizePathSeparators(path).split("/");
  return parts.some((part, at) => part === "plugins" && /^\.\w/.test(parts[at - 1] ?? ""));
}

export function resolveProviderSkillSourceKind(
  skill: Pick<ServerProviderSkill, "path" | "scope" | "pluginName">,
): ProviderSkillSourceKind {
  // GOAT's own skills live under the GOAT home, which a plugin path heuristic must not claim.
  if (skill.scope?.trim().toLowerCase() === GOAT_SKILL_SCOPE) return "goat";
  if (skill.pluginName?.trim() || isHarnessPluginPath(skill.path)) return "app";

  const normalizedScope = skill.scope?.trim().toLowerCase();
  switch (normalizedScope) {
    case "app":
    case "plugin":
      return "app";
    case BUILTIN_SKILL_SCOPE:
      return "builtin";
    case "repo":
    case "repository":
      return "repo";
    case "project":
    case "workspace":
    case "local":
      return "project";
    case "user":
    case "personal":
      return "personal";
    case "system":
      return "system";
    case undefined:
    case "":
      return "other";
    default:
      return "other";
  }
}

function resolveProviderWorkspaceSnapshot(
  provider: ServerProvider,
  cwd: string | null | undefined,
) {
  if (!cwd) return undefined;
  return provider.workspaceSnapshots?.find((snapshot) => snapshot.cwd === cwd);
}

export function hasCompleteProviderWorkspaceSnapshot(
  provider: ServerProvider | null | undefined,
  cwd: string | null | undefined,
): boolean {
  const snapshot = provider && resolveProviderWorkspaceSnapshot(provider, cwd);
  return Boolean(snapshot && !isProviderWorkspaceSnapshotPending(snapshot));
}

function hasCurrentProviderWorkspaceSnapshot(
  provider: ServerProvider | null | undefined,
  cwd: string | null | undefined,
  nowMs: number,
): boolean {
  const snapshot = provider && resolveProviderWorkspaceSnapshot(provider, cwd);
  return Boolean(
    snapshot &&
    !isProviderWorkspaceSnapshotPending(snapshot) &&
    isProviderWorkspaceSnapshotCurrent(snapshot, nowMs),
  );
}

export function resolveProviderSkillsForCwd(
  provider: ServerProvider,
  cwd: string | null | undefined,
): ServerProvider["skills"] {
  return resolveProviderWorkspaceSnapshot(provider, cwd)?.skills ?? provider.skills;
}

export function resolveProviderSlashCommandsForCwd(
  provider: ServerProvider,
  cwd: string | null | undefined,
): ServerProvider["slashCommands"] {
  return resolveProviderWorkspaceSnapshot(provider, cwd)?.slashCommands ?? provider.slashCommands;
}

const WORKSPACE_SNAPSHOT_RETRY_COOLDOWN_MS = 10_000;
// A cwd that never scans, such as a deleted worktree, would otherwise retry forever.
const WORKSPACE_SNAPSHOT_MAX_ATTEMPTS = 3;

export interface ProviderWorkspaceSnapshotRefreshState {
  readonly refreshKey: string | undefined;
  /** Suppress repeat requests within the TTL so a fast client clock cannot trigger a rescan loop. */
  readonly requestedAt: number | null;
  readonly retryNotBefore: number | null;
  /** Failed scans within the current request TTL. */
  readonly failedAttempts: number;
  readonly hadSnapshot: boolean;
  /** The server published a partial snapshot and is still discovering. */
  readonly snapshotPending: boolean;
}

const initialProviderWorkspaceSnapshotRefreshState: ProviderWorkspaceSnapshotRefreshState = {
  refreshKey: undefined,
  requestedAt: null,
  retryNotBefore: null,
  failedAttempts: 0,
  hadSnapshot: false,
  snapshotPending: false,
};

/** A pending scan may need a scheduled recheck even when the composer cannot request a refresh yet. */
function planProviderWorkspaceSnapshotRefresh(
  previous: ProviderWorkspaceSnapshotRefreshState,
  refreshKey: string | undefined,
  provider: ServerProvider | null | undefined,
  cwd: string,
  now: number,
  retryWithoutCatalogDigest: boolean,
): {
  readonly state: ProviderWorkspaceSnapshotRefreshState;
  readonly refresh: boolean;
  readonly recheckAt: number | null;
} {
  const hasSnapshot = hasCompleteProviderWorkspaceSnapshot(provider, cwd);
  const snapshot = provider && resolveProviderWorkspaceSnapshot(provider, cwd);
  const pending = Boolean(snapshot && isProviderWorkspaceSnapshotPending(snapshot));
  const keyChanged = previous.refreshKey !== refreshKey;
  const lost = previous.hadSnapshot && !hasSnapshot;
  const resetBudget = lost || keyChanged;
  // A catalog or installation change can release an exhausted scan without duplicating an in-flight request.
  const requestedAt =
    lost || (keyChanged && previous.failedAttempts >= WORKSPACE_SNAPSHOT_MAX_ATTEMPTS)
      ? null
      : previous.requestedAt;
  const retryNotBefore =
    resetBudget || (previous.retryNotBefore !== null && now >= previous.retryNotBefore)
      ? null
      : previous.retryNotBefore;
  const state = {
    refreshKey,
    requestedAt,
    retryNotBefore,
    failedAttempts:
      resetBudget ||
      (requestedAt !== null && now - requestedAt >= PROVIDER_WORKSPACE_SNAPSHOT_TTL_MS)
        ? 0
        : previous.failedAttempts,
    hadSnapshot: hasSnapshot,
    snapshotPending: pending,
  };
  const current = hasCurrentProviderWorkspaceSnapshot(provider, cwd, now);
  const refresh =
    (requestedAt === null || now - requestedAt >= PROVIDER_WORKSPACE_SNAPSHOT_TTL_MS) &&
    !current &&
    retryNotBefore === null;
  if (refresh) {
    return { state: { ...state, requestedAt: now }, refresh: true, recheckAt: null };
  }
  return {
    state,
    refresh: false,
    recheckAt:
      !current && (pending || provider?.catalogDigest !== undefined || retryWithoutCatalogDigest) ? retryNotBefore : null,
  };
}

/** Failed or incomplete scans cool down before retrying. Keep the final request marker until
 * the TTL expires, the snapshot disappears or the refresh key changes. */
function failProviderWorkspaceSnapshotRefresh(
  state: ProviderWorkspaceSnapshotRefreshState,
  requestedAt: number,
  now: number,
  cooldownMs = WORKSPACE_SNAPSHOT_RETRY_COOLDOWN_MS,
): ProviderWorkspaceSnapshotRefreshState {
  // A newer request, or a snapshot loss, already superseded this one.
  if (state.requestedAt !== requestedAt) return state;
  const failedAttempts = state.failedAttempts + 1;
  if (failedAttempts >= WORKSPACE_SNAPSHOT_MAX_ATTEMPTS) return { ...state, failedAttempts };
  return {
    ...state,
    requestedAt: null,
    retryNotBefore: cooldownMs === 0 ? null : now + cooldownMs,
    failedAttempts,
  };
}

/** Skills may still arrive during a request or server discovery. Stop indicating progress when retries run out. */
export function isProviderWorkspaceSnapshotScanning(
  state: ProviderWorkspaceSnapshotRefreshState | undefined,
): boolean {
  return (
    state !== undefined &&
    (state.requestedAt !== null || state.snapshotPending) &&
    !state.hadSnapshot &&
    state.failedAttempts < WORKSPACE_SNAPSHOT_MAX_ATTEMPTS
  );
}

type WorkspaceSnapshotStatus = "absent" | "pending" | "complete";

function resolveWorkspaceSnapshotStatus(
  provider: ServerProvider | undefined,
  cwd: string,
): WorkspaceSnapshotStatus {
  const snapshot = provider && resolveProviderWorkspaceSnapshot(provider, cwd);
  if (!snapshot) return "absent";
  return isProviderWorkspaceSnapshotPending(snapshot) ? "pending" : "complete";
}

interface ProviderWorkspaceSnapshotRefreshTarget {
  readonly environmentId: EnvironmentId;
  readonly instanceId: ProviderInstanceId;
  readonly cwd: string;
}

/** Reading refreshes missing or stale snapshots per environment, provider and cwd.
 * The composer rechecks as the user types. The last unsubscribe cancels the retry timer. */
export function createProviderWorkspaceSnapshotRefreshAtomFamily(input: {
  readonly retryWithoutCatalogDigest?: boolean;
  readonly providers: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<ReadonlyArray<ServerProvider> | null>;
  readonly refreshProviders: AtomCommand<
    {
      readonly environmentId: EnvironmentId;
      readonly input: { readonly instanceId: ProviderInstanceId; readonly cwd: string };
    },
    { readonly providers: ReadonlyArray<ServerProvider> },
    unknown
  >;
}) {
  // Plain-object keys compare structurally (Effect `Equal`/`Hash`).
  const family = Atom.family((target: ProviderWorkspaceSnapshotRefreshTarget) => {
    const { environmentId, instanceId, cwd } = target;
    const key = `${environmentId}:${instanceId}:${cwd}`;
    const findProvider = (providers: ReadonlyArray<ServerProvider> | null) =>
      providers?.find((provider) => provider.instanceId === instanceId);
    const statusAtom = Atom.make((get) =>
      resolveWorkspaceSnapshotStatus(findProvider(get(input.providers(environmentId))), cwd),
    ).pipe(Atom.withLabel(`provider-workspace-snapshot-status:${key}`));
    const refreshKeyAtom = Atom.make((get) =>
      providerWorkspaceRefreshKey(findProvider(get(input.providers(environmentId)))),
    ).pipe(Atom.withLabel(`provider-workspace-snapshot-key:${key}`));
    type Update = (
      state: ProviderWorkspaceSnapshotRefreshState,
    ) => ProviderWorkspaceSnapshotRefreshState;
    const refreshAtom: Atom.Writable<ProviderWorkspaceSnapshotRefreshState, Update> = Atom.writable(
      (get): ProviderWorkspaceSnapshotRefreshState => {
        get(statusAtom);
        const refreshKey = get(refreshKeyAtom);
        // `once`: unrelated provider updates must not trigger a check.
        const provider = findProvider(get.once(input.providers(environmentId)));
        // @effect-diagnostics-next-line globalDate:off
        const now = Date.now();
        const previous = get.self<ProviderWorkspaceSnapshotRefreshState>();
        const plan = planProviderWorkspaceSnapshotRefresh(
          previous._tag === "Some" ? previous.value : initialProviderWorkspaceSnapshotRefreshState,
          refreshKey,
          provider,
          cwd,
          now,
          input.retryWithoutCatalogDigest === true,
        );
        if (plan.recheckAt !== null) {
          get.addFinalizer(deadlineStore(plan.recheckAt).subscribe(() => get.refreshSelf()));
        }
        if (!plan.refresh) return plan.state;
        const registry = get.registry;
        // Outlives this build on purpose: a rebuild must not drop the retry.
        // Once nothing subscribes, the retry state dies with the node; writing
        // would recreate and rebuild it, which scans again with no subscriber.
        const retry = (cooldownMs?: number) => {
          const node = registry.getNodes().get(refreshAtom);
          if (node === undefined || node.canBeRemoved) return;
          registry.set(refreshAtom, (state) =>
            // @effect-diagnostics-next-line globalDate:off
            failProviderWorkspaceSnapshotRefresh(state, now, Date.now(), cooldownMs),
          );
        };
        const retryLater = () => retry();
        void runAtomCommand(
          registry,
          input.refreshProviders,
          { environmentId, input: { instanceId, cwd } },
          { reportFailure: false },
        ).then((result) => {
          const node = registry.getNodes().get(refreshAtom);
          if (node === undefined || node.canBeRemoved) return;
          const currentProvider = findProvider(registry.get(input.providers(environmentId)));
          const refreshedProvider =
            result._tag !== "Success"
              ? undefined
              : input.retryWithoutCatalogDigest || provider?.catalogDigest !== undefined ||
                  currentProvider?.catalogDigest !== undefined
                ? currentProvider
                : findProvider(result.value.providers);
          const snapshot =
            refreshedProvider && resolveProviderWorkspaceSnapshot(refreshedProvider, cwd);
          // A new server timestamp proves progress even when the client clock is ahead.
          // @effect-diagnostics-next-line globalDate:off
          const completedAt = Date.now();
          const refreshed =
            hasCompleteProviderWorkspaceSnapshot(refreshedProvider, cwd) &&
            (hasCurrentProviderWorkspaceSnapshot(refreshedProvider, cwd, completedAt) ||
              snapshot?.checkedAt !==
                (provider && resolveProviderWorkspaceSnapshot(provider, cwd))?.checkedAt);
          if (!refreshed) return retryLater();
          if (
            currentProvider?.workspaceRescannedAt !== provider?.workspaceRescannedAt &&
            !hasCompleteProviderWorkspaceSnapshot(currentProvider, cwd)
          )
            retry(0);
        }, retryLater);
        return plan.state;
      },
      (ctx, update: Update) => {
        ctx.setSelf(update(ctx.get(refreshAtom)));
        ctx.refreshSelf();
      },
    ).pipe(Atom.withLabel(`provider-workspace-snapshot-refresh:${key}`));
    return refreshAtom;
  });
  return (
    target: ProviderWorkspaceSnapshotRefreshTarget,
  ): Atom.Atom<ProviderWorkspaceSnapshotRefreshState> =>
    family({ environmentId: target.environmentId, instanceId: target.instanceId, cwd: target.cwd });
}
