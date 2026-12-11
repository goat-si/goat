// Seam (lane F, wp8 / thread sidebar; wired to GOAT 2 Forge git status & branch commands):
// - `status` and `branch` read live `git_status` through the connected HostClient (gated on `host_status.forge === true`),
//   refreshing on workspace mutations and reconnects, and degrading cleanly when disconnected or forge is unavailable.
// - `readRefs` and `listRefs` read the host's `list_refs` through `setGoat2RefsClient`.
// - `createRef`, `switchRef`, `deleteRef`, and `refreshLocalStatusForPicker` call `git_create_branch`,
//   `git_checkout_branch`, `git_delete_branch`, and `git_status` on the connected HostClient.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AtomCommand } from "@goat2/client-runtime/state/runtime";
import { sourceControlClients } from "@goat2/client-runtime/source-control-clients";
import {
  SourceControlProviderKind,
  type EnvironmentId,
  type VcsBranchStatus,
  type VcsCreateRefInput,
  type VcsCreateRefResult,
  type VcsListRefsInput,
  type VcsListRefsResult,
  type VcsRefreshStatusResult,
  type VcsStatusInput,
  type VcsStatusResult,
  type VcsStatusSubscriptionInput,
  type VcsSwitchRefInput,
  type VcsSwitchRefResult,
} from "@goat2/contracts";
import type { GitDeleteBranchResult, GitStatusResult, MachineRef } from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../../../host/client.ts";
import {
  ForgeReadError,
  getCachedLiveGitStatus,
  getForgePort,
  isRetryableForgeReadError,
  subscribeWorkspaceMutation,
  toForgeReadError,
} from "../goat2/forge/forgePort";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import {
  bumpGoat2Refs,
  checkoutGoat2Branch,
  createGoat2Branch,
  deleteGoat2Branch,
  formatUnmergedDeletePrompt,
  GOAT2_REFS_UNAVAILABLE,
  goat2RefsRevision,
  isBranchEligibleForDelete,
  listGoat2Refs,
  parseUnmergedBranchError,
  resolveGoat2VcsClient,
  setGoat2RefsClient,
  subscribeGoat2Refs,
  vcsClientAtom,
  vcsClientListeners,
  type CheckoutGoat2BranchInput,
  type CreateGoat2BranchInput,
  type DeleteGoat2BranchInput,
  type UnmergedBranchErrorInfo,
} from "./vcsOps.ts";

export {
  bumpGoat2Refs,
  checkoutGoat2Branch,
  createGoat2Branch,
  deleteGoat2Branch,
  formatUnmergedDeletePrompt,
  GOAT2_REFS_UNAVAILABLE,
  goat2RefsRevision,
  isBranchEligibleForDelete,
  listGoat2Refs,
  parseUnmergedBranchError,
  resolveGoat2VcsClient,
  setGoat2RefsClient,
  subscribeGoat2Refs,
  type CheckoutGoat2BranchInput,
  type CreateGoat2BranchInput,
  type DeleteGoat2BranchInput,
  type UnmergedBranchErrorInfo,
};

const VCS_STATUS_IDLE_TTL_MS = 10_000;
const VCS_STATUS_RETRY_DELAYS_MS: readonly number[] = [1_500, 3_000, 6_000];

function normalizePrState(state: string): "open" | "closed" | "merged" {
  if (state === "open" || state === "closed" || state === "merged") return state;
  return "open";
}

function toVcsStatusResult(status: GitStatusResult): VcsStatusResult {
  const prSummary = status.pr;
  const hostProvider = status.sourceControlProvider;
  const providerDef =
    hostProvider === undefined && prSummary !== null
      ? (sourceControlClients.findByChangeRequestUrl(prSummary.url) ??
        sourceControlClients.findByPublicHost(prSummary.host))
      : undefined;
  const sourceControlProvider =
    hostProvider !== undefined
      ? {
          kind: SourceControlProviderKind.make(hostProvider.kind),
          name: hostProvider.name,
          baseUrl: hostProvider.baseUrl,
        }
      : providerDef !== undefined && prSummary !== null
        ? {
            kind: providerDef.kind,
            name: providerDef.label,
            baseUrl: `https://${prSummary.host}`,
          }
        : undefined;
  return {
    isRepo: status.isRepo,
    ...(sourceControlProvider !== undefined ? { sourceControlProvider } : {}),
    hasPrimaryRemote: status.hasPrimaryRemote,
    isDefaultRef: status.isDefaultRef,
    refName: status.refName,
    hasWorkingTreeChanges: status.hasWorkingTreeChanges,
    workingTree: {
      ...(status.workingTree.rootPath === undefined ? {} : { rootPath: status.workingTree.rootPath }),
      files: status.workingTree.files,
      insertions: status.workingTree.insertions,
      deletions: status.workingTree.deletions,
    },
    ...(status.branchChanges !== undefined ? { branchChanges: status.branchChanges } : {}),
    hasUpstream: status.hasUpstream,
    aheadCount: status.aheadCount,
    behindCount: status.behindCount,
    aheadOfDefaultCount: status.aheadOfDefaultCount,
    pr:
      prSummary === null
        ? null
        : {
            number: prSummary.number,
            title: prSummary.title,
            url: prSummary.url,
            baseRef: prSummary.baseBranch,
            headRef: prSummary.headBranch,
            state: normalizePrState(prSummary.state),
            ...(prSummary.isDraft ? { isDraft: true } : {}),
            updatedAt: prSummary.updatedAt,
          },
  };
}

function toVcsBranchStatus(status: GitStatusResult): VcsBranchStatus {
  return {
    refName: status.refName,
    isRepo: status.isRepo,
  };
}

async function readGoat2GitStatus(
  client: HostClient,
  input: {
    readonly cwd: string;
    readonly includePr: boolean;
    readonly includeBranchChanges?: boolean;
    readonly refreshUpstream?: boolean;
    readonly threadId?: string;
    readonly machine?: MachineRef;
  },
): Promise<GitStatusResult> {
  if (!input.includePr && !input.refreshUpstream) {
    const cached = getCachedLiveGitStatus(
      client,
      input.cwd,
      input.machine?.nodeId,
      input.includeBranchChanges === true,
    );
    if (cached !== null) {
      return cached;
    }
  }
  const port = getForgePort(client);
  if (port.isEnabled()) {
    return port.getGitStatus(input);
  }
  const useUpstreamRpc =
    input.refreshUpstream === true &&
    typeof client.vcsRefreshUpstream === "function" &&
    client.hasVcsLiveStatusCapability?.() === true;
  const answer = useUpstreamRpc
    ? await client.vcsRefreshUpstream({
        cwd: input.cwd,
        ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
        ...(input.includePr !== undefined ? { includePr: input.includePr } : {}),
        ...(input.includeBranchChanges !== undefined
          ? { includeBranchChanges: input.includeBranchChanges }
          : {}),
        ...(input.machine !== undefined ? { machine: input.machine } : {}),
      })
    : await client.gitStatus(input);
  if (!answer.ok) {
    throw toForgeReadError(answer.error, "Could not load Git status.");
  }
  const status = answer.value?.gitStatus;
  if (!status) {
    throw new ForgeReadError("Invalid git_status response from host.", {
      code: "internal",
      reason: "invalid_response",
      retryable: false,
    });
  }
  return status;
}

function createGitStatusAtom<A>(
  label: string,
  cwd: string,
  includePr: boolean,
  map: (status: GitStatusResult) => A,
  scope?: { readonly threadId?: string; readonly machine?: MachineRef },
): Atom.Atom<AsyncResult.AsyncResult<A, Error>> {
  return Atom.make((get): AsyncResult.AsyncResult<A, Error> => {
    const client =
      get(vcsClientAtom) ??
      get(timelineHostAtom) ??
      resolveGoat2VcsClient();
    let live = true;
    let generation = 0;
    let forgeEnabled = false;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let prRetryTimer: ReturnType<typeof setTimeout> | null = null;
    let lastKnownBranch: string | null = null;
    let lastKnownPr: GitStatusResult["pr"] = null;
    let stopCapWatch: (() => void) | null = null;
    let stopWorkspaceWatch: (() => void) | null = null;
    let stopRefsWatch: (() => void) | null = null;

    const clearRetryTimer = () => {
      if (retryTimer !== null) {
        clearTimeout(retryTimer);
        retryTimer = null;
      }
    };
    const clearPrRetryTimer = () => {
      if (prRetryTimer !== null) {
        clearTimeout(prRetryTimer);
        prRetryTimer = null;
      }
    };

    const onClientChange = () => {
      if (live) get.refreshSelf();
    };
    vcsClientListeners.add(onClientChange);

    get.addFinalizer(() => {
      live = false;
      generation += 1;
      clearRetryTimer();
      clearPrRetryTimer();
      vcsClientListeners.delete(onClientChange);
      stopCapWatch?.();
      stopCapWatch = null;
      stopWorkspaceWatch?.();
      stopWorkspaceWatch = null;
      stopRefsWatch?.();
      stopRefsWatch = null;
    });

    if (
      client === null ||
      typeof client.gitStatus !== "function" ||
      typeof client.watchForgeCapability !== "function"
    ) {
      return AsyncResult.initial(false);
    }

    const fetchPrStatus = (localStatus: GitStatusResult, currentGen: number, prAttempt = 0) => {
      if (!live || !forgeEnabled || currentGen !== generation) return;
      clearPrRetryTimer();
      void readGoat2GitStatus(client, {
        cwd,
        includePr: true,
        ...(scope?.threadId ? { threadId: scope.threadId } : {}),
        ...(scope?.machine ? { machine: scope.machine } : {}),
      }).then(
        (prStatus) => {
          if (!live || currentGen !== generation) return;
          clearPrRetryTimer();
          lastKnownBranch = localStatus.refName;
          lastKnownPr = prStatus.pr;
          get.setSelf(AsyncResult.success(map({ ...localStatus, pr: prStatus.pr })));
        },
        (error: unknown) => {
          if (!live || currentGen !== generation) return;
          if (isRetryableForgeReadError(error) && prAttempt < VCS_STATUS_RETRY_DELAYS_MS.length) {
            const delayMs = VCS_STATUS_RETRY_DELAYS_MS[prAttempt] ?? 6_000;
            prRetryTimer = setTimeout(() => {
              prRetryTimer = null;
              if (live && currentGen === generation) fetchPrStatus(localStatus, currentGen, prAttempt + 1);
            }, delayMs);
          }
          // PR lookup failure never blanks or fails the local status result.
        },
      );
    };

    const fetchStatus = (attempt = 0) => {
      if (!live || !forgeEnabled) return;
      clearRetryTimer();
      clearPrRetryTimer();
      const currentGen = ++generation;
      // Local-first (v1 GitManager readLocalStatus + readRemoteStatus): always fetch local git status
      // with includePr: false first so branch and diff counts render immediately without waiting on GitHub.
      void readGoat2GitStatus(client, {
        cwd,
        includePr: false,
        includeBranchChanges: true,
        ...(scope?.threadId ? { threadId: scope.threadId } : {}),
        ...(scope?.machine ? { machine: scope.machine } : {}),
      }).then(
        (status) => {
          if (!live || currentGen !== generation) return;
          clearRetryTimer();
          const preservedPr =
            status.isRepo && status.refName !== null && status.refName === lastKnownBranch
              ? lastKnownPr
              : null;
          if (status.refName !== lastKnownBranch) {
            lastKnownBranch = status.refName;
            lastKnownPr = null;
          }
          const initial = status.pr !== null ? status : { ...status, pr: preservedPr };
          get.setSelf(AsyncResult.success(map(initial)));
          if (includePr && status.isRepo && status.refName !== null && status.hasUpstream && status.pr === null) {
            fetchPrStatus(status, currentGen, 0);
          }
        },
        (error: unknown) => {
          if (!live || currentGen !== generation) return;
          if (isRetryableForgeReadError(error) && attempt < VCS_STATUS_RETRY_DELAYS_MS.length) {
            const delayMs = VCS_STATUS_RETRY_DELAYS_MS[attempt] ?? 6_000;
            retryTimer = setTimeout(() => {
              retryTimer = null;
              if (live && currentGen === generation) fetchStatus(attempt + 1);
            }, delayMs);
            return;
          }
          get.setSelf(
            AsyncResult.failure(
              Cause.fail(error instanceof Error ? error : new Error(String(error))),
            ),
          );
        },
      );
    };

    stopWorkspaceWatch = subscribeWorkspaceMutation(
      cwd,
      () => {
        if (forgeEnabled) fetchStatus();
      },
      client,
      scope,
    );
    stopRefsWatch = subscribeGoat2Refs(() => {
      if (forgeEnabled) fetchStatus();
    });
    stopCapWatch = client.watchForgeCapability((flag) => {
      if (!live) return;
      const next = flag === true;
      forgeEnabled = next;
      if (next) {
        fetchStatus();
      } else {
        generation += 1;
      }
    });

    return AsyncResult.initial(false);
  }).pipe(Atom.setIdleTTL(VCS_STATUS_IDLE_TTL_MS), Atom.withLabel(label));
}

const statusFamily = Atom.family((key: string) => {
  const { cwd, includeRemote, threadId, machine } = JSON.parse(key) as {
    readonly cwd: string;
    readonly includeRemote?: boolean;
    readonly threadId?: string;
    readonly machine?: MachineRef;
  };
  return createGitStatusAtom(
    `goat2-vcs:status:${key}`,
    cwd,
    includeRemote !== false,
    toVcsStatusResult,
    threadId || machine ? { ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) } : undefined,
  );
});

function createGitBranchAtom(
  label: string,
  cwd: string,
  scope?: { readonly threadId?: string; readonly machine?: MachineRef },
): Atom.Atom<AsyncResult.AsyncResult<VcsBranchStatus, Error>> {
  return Atom.make((get): AsyncResult.AsyncResult<VcsBranchStatus, Error> => {
    const client =
      get(vcsClientAtom) ??
      get(timelineHostAtom) ??
      resolveGoat2VcsClient();
    let live = true;
    let generation = 0;
    let forgeEnabled = false;
    let vcsLiveEnabled: boolean | null = null;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let stopForgeCap: (() => void) | null = null;
    let stopVcsCap: (() => void) | null = null;
    let stopBranchSub: (() => void) | null = null;
    let stopWorkspaceWatch: (() => void) | null = null;
    let stopRefsWatch: (() => void) | null = null;

    const clearRetryTimer = () => {
      if (retryTimer !== null) {
        clearTimeout(retryTimer);
        retryTimer = null;
      }
    };
    const closeBranchSub = () => {
      stopBranchSub?.();
      stopBranchSub = null;
    };
    const closeLegacyWatch = () => {
      stopWorkspaceWatch?.();
      stopWorkspaceWatch = null;
      stopRefsWatch?.();
      stopRefsWatch = null;
    };

    const onClientChange = () => {
      if (live) get.refreshSelf();
    };
    vcsClientListeners.add(onClientChange);

    get.addFinalizer(() => {
      live = false;
      generation += 1;
      clearRetryTimer();
      vcsClientListeners.delete(onClientChange);
      stopForgeCap?.();
      stopForgeCap = null;
      stopVcsCap?.();
      stopVcsCap = null;
      closeBranchSub();
      closeLegacyWatch();
    });

    if (
      client === null ||
      typeof client.gitStatus !== "function" ||
      typeof client.watchForgeCapability !== "function"
    ) {
      return AsyncResult.initial(false);
    }

    const fetchLegacyBranch = (attempt = 0) => {
      if (!live || !forgeEnabled || vcsLiveEnabled === true) return;
      clearRetryTimer();
      const currentGen = ++generation;
      void readGoat2GitStatus(client, {
        cwd,
        includePr: false,
        ...(scope?.threadId ? { threadId: scope.threadId } : {}),
        ...(scope?.machine ? { machine: scope.machine } : {}),
      }).then(
        (status) => {
          if (!live || currentGen !== generation || vcsLiveEnabled === true) return;
          clearRetryTimer();
          get.setSelf(AsyncResult.success(toVcsBranchStatus(status)));
        },
        (error: unknown) => {
          if (!live || currentGen !== generation || vcsLiveEnabled === true) return;
          if (isRetryableForgeReadError(error) && attempt < VCS_STATUS_RETRY_DELAYS_MS.length) {
            const delayMs = VCS_STATUS_RETRY_DELAYS_MS[attempt] ?? 6_000;
            retryTimer = setTimeout(() => {
              retryTimer = null;
              if (live && currentGen === generation) fetchLegacyBranch(attempt + 1);
            }, delayMs);
            return;
          }
          get.setSelf(
            AsyncResult.failure(
              Cause.fail(error instanceof Error ? error : new Error(String(error))),
            ),
          );
        },
      );
    };

    const ensureLegacyMode = () => {
      if (!live || stopWorkspaceWatch !== null) return;
      stopWorkspaceWatch = subscribeWorkspaceMutation(
        cwd,
        () => {
          if (forgeEnabled && vcsLiveEnabled !== true) fetchLegacyBranch();
        },
        client,
        scope,
      );
      stopRefsWatch = subscribeGoat2Refs(() => {
        if (forgeEnabled && vcsLiveEnabled !== true) fetchLegacyBranch();
      });
      if (forgeEnabled) fetchLegacyBranch();
    };

    const startLiveBranchSub = () => {
      if (!live || stopBranchSub !== null || typeof client.subscribeVcsBranch !== "function") return;
      clearRetryTimer();
      closeLegacyWatch();
      stopBranchSub = client.subscribeVcsBranch(
        {
          cwd,
          ...(scope?.threadId ? { threadId: scope.threadId } : {}),
          ...(scope?.machine ? { machine: scope.machine } : {}),
        },
        (update) => {
          if (!live) return;
          get.setSelf(AsyncResult.success({ refName: update.refName, isRepo: update.isRepo }));
        },
        (err) => {
          if (!live) return;
          if (err.code === "remote_outdated" || err.code === "not_available" || err.code === "bad_frame") {
            vcsLiveEnabled = false;
            closeBranchSub();
            ensureLegacyMode();
          } else {
            get.setSelf(AsyncResult.failure(Cause.fail(new Error(err.message))));
          }
        },
      );
    };

    if (
      typeof client.watchVcsLiveStatusCapability === "function" &&
      typeof client.subscribeVcsBranch === "function"
    ) {
      stopVcsCap = client.watchVcsLiveStatusCapability((flag) => {
        if (!live) return;
        vcsLiveEnabled = flag;
        if (flag === true) {
          startLiveBranchSub();
        } else if (flag === false) {
          closeBranchSub();
          ensureLegacyMode();
        }
      });
    } else {
      vcsLiveEnabled = false;
      ensureLegacyMode();
    }

    stopForgeCap = client.watchForgeCapability((flag) => {
      if (!live) return;
      forgeEnabled = flag === true;
      if (forgeEnabled && vcsLiveEnabled !== true) {
        ensureLegacyMode();
        fetchLegacyBranch();
      } else if (!forgeEnabled && vcsLiveEnabled !== true) {
        generation += 1;
      }
    });

    return AsyncResult.initial(false);
  }).pipe(Atom.setIdleTTL(VCS_STATUS_IDLE_TTL_MS), Atom.withLabel(label));
}

const branchFamily = Atom.family((key: string) => {
  const parsed = key.startsWith("{")
    ? (JSON.parse(key) as { readonly cwd: string; readonly threadId?: string; readonly machine?: MachineRef })
    : { cwd: key };
  return createGitBranchAtom(
    `goat2-vcs:branch:${key}`,
    parsed.cwd,
    parsed.threadId || parsed.machine
      ? { ...(parsed.threadId ? { threadId: parsed.threadId } : {}), ...(parsed.machine ? { machine: parsed.machine } : {}) }
      : undefined,
  );
});

type Target = { readonly environmentId: EnvironmentId; readonly input: unknown };
const listRefsFamily = Atom.family((key: string) => {
  const [environmentId, input] = JSON.parse(key) as [
    EnvironmentId,
    VcsListRefsInput & { readonly threadId?: string; readonly machine?: MachineRef },
  ];
  return Atom.make(
    Effect.tryPromise({
      try: () => listGoat2Refs(input, environmentId),
      catch: (e) => (e instanceof Error ? e : new Error(String(e))),
    }),
  );
});

export const vcsEnvironment = {
  status: (target: {
    readonly environmentId: EnvironmentId;
    readonly input: VcsStatusSubscriptionInput & { readonly threadId?: string; readonly machine?: MachineRef };
  }): Atom.Atom<AsyncResult.AsyncResult<VcsStatusResult, Error>> | null => {
    if (target.environmentId !== GOAT2_ENVIRONMENT_ID) return null;
    const cwd = target.input.cwd.trim();
    if (cwd.length === 0) return null;
    return statusFamily(
      JSON.stringify({
        cwd,
        ...(target.input.includeRemote === undefined ? {} : { includeRemote: target.input.includeRemote }),
        ...(target.input.threadId ? { threadId: target.input.threadId } : {}),
        ...(target.input.machine ? { machine: target.input.machine } : {}),
      }),
    );
  },
  branch: (target: {
    readonly environmentId: EnvironmentId;
    readonly input: VcsStatusInput & { readonly threadId?: string; readonly machine?: MachineRef };
  }): Atom.Atom<AsyncResult.AsyncResult<VcsBranchStatus, Error>> | null => {
    if (target.environmentId !== GOAT2_ENVIRONMENT_ID) return null;
    const cwd = target.input.cwd.trim();
    if (cwd.length === 0) return null;
    return branchFamily(
      target.input.threadId || target.input.machine
        ? JSON.stringify({
            cwd,
            ...(target.input.threadId ? { threadId: target.input.threadId } : {}),
            ...(target.input.machine ? { machine: target.input.machine } : {}),
          })
        : cwd,
    );
  },
  listRefs: (target: {
    readonly environmentId: EnvironmentId;
    readonly input: VcsListRefsInput & { readonly threadId?: string; readonly machine?: MachineRef };
  }) => listRefsFamily(JSON.stringify([target.environmentId, target.input])),
  readRefs: {
    label: "environment-data:vcs:read-refs",
    run: async (_registry, target) => {
      try {
        return AsyncResult.success(
          await listGoat2Refs(
            target.input as VcsListRefsInput & { readonly threadId?: string; readonly machine?: MachineRef },
            target.environmentId,
          ),
        );
      } catch (e) {
        return AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))));
      }
    },
  } satisfies AtomCommand<Target, VcsListRefsResult, Error>,
  refreshLocalStatusForPicker: {
    label: "environment-data:vcs:refresh-local-status-for-picker",
    run: async (_registry, target) => {
      bumpGoat2Refs();
      if (target.environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error("Remote git status is unavailable.")));
      }
      const client = resolveGoat2VcsClient();
      const input = target.input as { readonly cwd?: string; readonly localOnly?: boolean; readonly threadId?: string; readonly machine?: MachineRef } | null;
      const cwd = typeof input?.cwd === "string" ? input.cwd.trim() : "";
      if (client === null || typeof client.gitStatus !== "function") {
        return AsyncResult.failure(Cause.fail(new Error(GOAT2_REFS_UNAVAILABLE)));
      }
      if (cwd.length === 0) {
        return AsyncResult.failure(Cause.fail(new Error("Workspace path is required.")));
      }
      try {
        const status = await readGoat2GitStatus(client, {
          cwd,
          includePr: input?.localOnly === true ? false : true,
          includeBranchChanges: true,
          refreshUpstream: input?.localOnly !== true,
          ...(input?.threadId ? { threadId: input.threadId } : {}),
          ...(input?.machine ? { machine: input.machine } : {}),
        });
        return AsyncResult.success(toVcsStatusResult(status));
      } catch (e) {
        return AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))));
      }
    },
  } satisfies AtomCommand<Target, VcsRefreshStatusResult, Error>,
  createRef: {
    label: "environment-data:vcs:create-ref",
    run: async (_registry, target) => {
      if (target.environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error("Remote Git branch mutations are not supported.")));
      }
      try {
        const input = target.input as VcsCreateRefInput & {
          readonly startPoint?: string;
          readonly threadId?: string;
          readonly machine?: MachineRef;
          readonly cwdOnlyIntent?: "local_draft" | "project";
        };
        const created = await createGoat2Branch({
          cwd: input.cwd,
          branch: input.refName,
          ...(input.startPoint !== undefined ? { startPoint: input.startPoint } : {}),
          checkout: input.switchRef ?? false,
          ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
          ...(input.machine !== undefined ? { machine: input.machine } : {}),
          ...(input.cwdOnlyIntent !== undefined ? { cwdOnlyIntent: input.cwdOnlyIntent } : {}),
        });
        return AsyncResult.success({
          refName: created.branch as VcsCreateRefResult["refName"],
        });
      } catch (e) {
        return AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))));
      }
    },
  } satisfies AtomCommand<Target, VcsCreateRefResult, Error>,
  switchRef: {
    label: "environment-data:vcs:switch-ref",
    run: async (_registry, target) => {
      if (target.environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error("Remote Git branch mutations are not supported.")));
      }
      try {
        const input = target.input as VcsSwitchRefInput & {
          readonly threadId?: string;
          readonly machine?: MachineRef;
          readonly cwdOnlyIntent?: "local_draft" | "project";
        };
        const switched = await checkoutGoat2Branch({
          cwd: input.cwd,
          branch: input.refName,
          ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
          ...(input.machine !== undefined ? { machine: input.machine } : {}),
          ...(input.cwdOnlyIntent !== undefined ? { cwdOnlyIntent: input.cwdOnlyIntent } : {}),
        });
        return AsyncResult.success({
          refName: switched.branch as VcsSwitchRefResult["refName"],
        });
      } catch (e) {
        return AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))));
      }
    },
  } satisfies AtomCommand<Target, VcsSwitchRefResult, Error>,
  deleteRef: {
    label: "environment-data:vcs:delete-ref",
    run: async (_registry, target) => {
      if (target.environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error("Remote Git branch mutations are not supported.")));
      }
      try {
        const input = target.input as DeleteGoat2BranchInput;
        return AsyncResult.success(await deleteGoat2Branch(input));
      } catch (e) {
        return AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))));
      }
    },
  } satisfies AtomCommand<Target, GitDeleteBranchResult, Error>,
};

export {
  BranchPickerDeletableItem,
  showBranchDeletedUndoToast,
  useCommandPaletteDeleteBranchItem,
} from "../goat2/palette/branchDelete.tsx";
