// Seam (devlog 2026-12-08-v1-packages-mirror-cleanup-phase3): the web's version of v1 packages/client-runtime/src/providerSkills.ts,
// moved unchanged from the former web copy apps/web/src/v1/packages/client-runtime/src/providerSkills.ts except its relative imports,
// which now name packages/client-runtime (the web uses that package in place) or a sibling seam module.
// Web only until the phone takes it: app/plugin skill scopes read as apps, and a provider refresh can retry without a catalog digest.
// src/v1/aliases.json answers the module's specifier with this file for the v1 tree; files inside packages/client-runtime keep
// the package's own module (Stage 3 PR-5 retired the package bridges).
import {
  BUILTIN_SKILL_PROVIDER_DRIVERS,
  BUILTIN_SKILL_SCOPE,
  BUILTIN_SKILLS,
  COMPUTER_USE_PROVIDER_DRIVERS,
  environmentDeliversBuiltInSkill,
  type EnvironmentId,
  GOAT_SKILL_SCOPE,
  isGoatSkillName,
  type ProjectId,
  resolveProjectBuiltInSkillEnabled,
  isProviderWorkspaceSnapshotCurrent,
  isProviderWorkspaceSnapshotPending,
  PROVIDER_WORKSPACE_SNAPSHOT_TTL_MS,
  type ProviderInstanceId,
  type ServerProvider,
  type ServerProviderWorkspaceSnapshot,
  type ServerSettings,
  type ServerProviderSkill,
  type ServerProviderSlashCommand,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { deadlineStore } from "../../../../../../../../packages/client-runtime/src/clock.ts";
import { providerWorkspaceRefreshKey } from "../../../../../../../../packages/client-runtime/src/providerWorkspaceRefreshKey.ts";
import { type AtomCommand, runAtomCommand } from "./state/runtime.ts";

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

export function dedupeProviderSkillsByName(
  skills: ReadonlyArray<ServerProviderSkill>,
): ServerProviderSkill[] {
  const seenNames = new Set<string>();
  return skills.filter((skill) => {
    const normalizedName = skill.name.trim().toLowerCase();
    if (seenNames.has(normalizedName)) {
      return false;
    }
    seenNames.add(normalizedName);
    return true;
  });
}

/**
 * Exclude disabled and agent-only skills (Claude Code's `user-invocable: false`).
 * Skills the agent cannot start on its own can still be invoked by users in the provider's native form.
 */
export function isProviderSkillUserInvocable(
  skill: Pick<ServerProviderSkill, "enabled" | "userInvocable">,
): boolean {
  return skill.enabled && skill.userInvocable !== false;
}

export function getProviderSkillsForSlashMenu(
  skills: ReadonlyArray<ServerProviderSkill>,
  showSkillsInSlashMenu: boolean,
): ServerProviderSkill[] {
  return showSkillsInSlashMenu
    ? dedupeProviderSkillsByName(skills.filter(isProviderSkillUserInvocable))
    : [];
}

export function getProviderSlashCommandsForSlashMenu(
  slashCommands: ReadonlyArray<ServerProviderSlashCommand>,
  visibleSkills: ReadonlyArray<ServerProviderSkill>,
): ServerProviderSlashCommand[] {
  const skillNames = new Set(visibleSkills.map((skill) => skill.name.trim().toLowerCase()));
  return slashCommands.filter((command) => !skillNames.has(command.name.trim().toLowerCase()));
}

export function resolveProviderSkillSourceKind(
  skill: Pick<ServerProviderSkill, "path" | "scope">,
): ProviderSkillSourceKind {
  // GOAT's own skills live under the GOAT home, which a plugin path heuristic must not claim.
  if (skill.scope?.trim().toLowerCase() === GOAT_SKILL_SCOPE) return "goat";
  const normalizedPath = normalizePathSeparators(skill.path);
  if (normalizedPath.includes("/.codex/plugins/") || normalizedPath.includes("/.agents/plugins/")) {
    return "app";
  }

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

type BuiltInSkillSettings = Pick<ServerSettings, "enableCua" | "disabledBuiltInSkills"> &
  Partial<Pick<ServerSettings, "projectSettingsOverrides">>;

/** Where the skills are offered: the destination server's support and the thread's project. */
export interface BuiltInSkillTarget {
  /** Message-named skills delivered by the destination environment. */
  readonly builtInSkills?: ReadonlyArray<string> | undefined;
  /** Older servers advertise goat-discipline through this capability. */
  readonly devDisciplineSkill?: boolean | undefined;
  readonly projectId?: ProjectId | null | undefined;
}

/**
 * Appends GOAT's built-ins after provider skills, so a person's same-named skill wins.
 * Disabled skills stay listed but leave the menu. Message-named skills require server delivery.
 */
export function withBuiltInProviderSkills(
  skills: ReadonlyArray<ServerProviderSkill>,
  provider: Pick<ServerProvider, "driver"> | null | undefined,
  settings: BuiltInSkillSettings | null | undefined,
  target?: BuiltInSkillTarget,
): ReadonlyArray<ServerProviderSkill> {
  // The goat: namespace belongs to GOAT; an older server may still pass a provider's own.
  const owned = skills.filter(
    (skill) => !isGoatSkillName(skill.name) || skill.scope === GOAT_SKILL_SCOPE,
  );
  if (!provider || !settings) return owned;
  const offered = BUILTIN_SKILLS.filter((skill) =>
    skill.anyOf?.includes("browser")
      ? COMPUTER_USE_PROVIDER_DRIVERS.has(provider.driver)
      : skill.anyOf?.includes("computer-use")
        ? settings.enableCua && COMPUTER_USE_PROVIDER_DRIVERS.has(provider.driver)
        : BUILTIN_SKILL_PROVIDER_DRIVERS.has(provider.driver) &&
          environmentDeliversBuiltInSkill(target, skill.name),
  );
  if (offered.length === 0) return owned;
  const resolved = { projectSettingsOverrides: {}, ...settings };
  return [
    ...owned,
    ...offered.map((skill) => ({
      name: skill.name,
      displayName: skill.displayName,
      description: skill.description,
      path: `goat:builtin/${skill.name}`,
      scope: BUILTIN_SKILL_SCOPE,
      enabled: resolveProjectBuiltInSkillEnabled(resolved, target?.projectId ?? null, skill.name),
    })),
  ];
}

/** The skills a thread's provider offers in its workspace, GOAT's built-in ones included. */
export function resolveThreadProviderSkills(
  config:
    | {
        readonly providers: ReadonlyArray<ServerProvider>;
        readonly settings?: BuiltInSkillSettings;
        readonly environment?: {
          readonly capabilities: {
            readonly builtInSkills?: ReadonlyArray<string> | undefined;
            readonly devDisciplineSkill?: boolean | undefined;
          };
        };
      }
    | null
    | undefined,
  instanceId: ServerProvider["instanceId"],
  cwd: string | null | undefined,
  projectId?: ProjectId | null,
): ReadonlyArray<ServerProviderSkill> {
  const provider = config?.providers.find((candidate) => candidate.instanceId === instanceId);
  return provider
    ? withBuiltInProviderSkills(
        resolveProviderSkillsForCwd(provider, cwd),
        provider,
        config?.settings,
        {
          builtInSkills: config?.environment?.capabilities.builtInSkills,
          devDisciplineSkill: config?.environment?.capabilities.devDisciplineSkill,
          projectId,
        },
      )
    : [];
}

export function resolveProviderSlashCommandsForCwd(
  provider: ServerProvider,
  cwd: string | null | undefined,
): ServerProvider["slashCommands"] {
  return resolveProviderWorkspaceSnapshot(provider, cwd)?.slashCommands ?? provider.slashCommands;
}

const workspaceCatalogs = new WeakMap<
  ServerProviderWorkspaceSnapshot,
  { readonly machine: ServerProvider["models"]; readonly models: ServerProvider["models"] }
>();

/** A project's own provider config can add, change or hide models; its snapshot lists only those. */
function resolveProviderModelsForCwd(
  provider: ServerProvider,
  cwd: string | null | undefined,
): ServerProvider["models"] {
  const snapshot = resolveProviderWorkspaceSnapshot(provider, cwd);
  if (!snapshot || (snapshot.models === undefined && snapshot.removedModels === undefined)) {
    return provider.models;
  }
  const cached = workspaceCatalogs.get(snapshot);
  if (cached?.machine === provider.models) return cached.models;
  const changed = new Map(snapshot.models?.map((model) => [model.slug, model]));
  const removed = new Set(snapshot.removedModels);
  const machine = new Set(provider.models.map((model) => model.slug));
  const models = [
    ...provider.models.flatMap((model) =>
      removed.has(model.slug) ? [] : [changed.get(model.slug) ?? model],
    ),
    ...(snapshot.models ?? []).filter((model) => !machine.has(model.slug)),
  ];
  workspaceCatalogs.set(snapshot, { machine: provider.models, models });
  return models;
}

/** Providers keep their identity unless the cwd has its own catalog. */
export function resolveProvidersForCwd<P extends ServerProvider>(
  providers: ReadonlyArray<P>,
  cwd: string | null | undefined,
): ReadonlyArray<P> {
  const resolved = providers.map((provider) => {
    const models = resolveProviderModelsForCwd(provider, cwd);
    return models === provider.models ? provider : { ...provider, models };
  });
  return resolved.every((provider, index) => provider === providers[index]) ? providers : resolved;
}

const WORKSPACE_SNAPSHOT_RETRY_COOLDOWN_MS = 10_000;
// A cwd that never scans, such as a deleted worktree, would otherwise retry forever.
const WORKSPACE_SNAPSHOT_MAX_ATTEMPTS = 3;

export interface ProviderWorkspaceSnapshotRefreshState {
  readonly refreshKey: string | undefined;
  /**
   * When the last scan was requested. A request inside the TTL is not
   * repeated, so a client clock ahead of the server's cannot loop rescans.
   */
  readonly requestedAt: number | null;
  /** A failed scan is not retried before this time. */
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

/**
 * Decides whether a composer looking at `cwd` should ask the server to rescan
 * the provider's workspace, and when to look again if a retry is due while the
 * server still reports the scan as pending.
 */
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

/**
 * A scan that failed, or finished without a complete snapshot, cools down
 * before retrying. After the last attempt the request marker stays, so only
 * the TTL, a snapshot loss, or a refresh key change lets the next scan through.
 */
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

/**
 * A scan is in flight, or the server is still discovering, for a cwd without a
 * complete snapshot, so its skills and commands may still arrive. A failed scan
 * clears `requestedAt`, and exhausted attempts end it, so this cannot stay true
 * for a scan that will not finish.
 */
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

/**
 * Keeps one environment/provider/cwd workspace snapshot fresh while mounted:
 * reading scans when it is missing or stale, and refreshing re-checks (the
 * composer does as the user types). It owns the retry timer, so the timer dies
 * with the last subscriber.
 */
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
