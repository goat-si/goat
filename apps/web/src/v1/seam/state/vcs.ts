// Seam (lane F, wp8 / thread sidebar; wired to GOAT 2 Forge git status & branch commands):
// - `status` and `branch` read live `git_status` through the connected HostClient (gated on `host_status.forge === true`),
//   refreshing on workspace mutations and reconnects, and degrading cleanly when disconnected or forge is unavailable.
// - `readRefs` and `listRefs` read the host's `list_refs` through `setGoat2RefsClient`.
// - `createRef`, `switchRef`, `deleteRef`, and `refreshLocalStatusForPicker` call `git_create_branch`,
//   `git_checkout_branch`, `git_delete_branch`, and `git_status` on the connected HostClient.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import { sourceControlClients } from "@goat/client-runtime/source-control-clients";
import type {
  EnvironmentId,
  VcsBranchStatus,
  VcsCreateRefInput,
  VcsCreateRefResult,
  VcsListRefsInput,
  VcsListRefsResult,
  VcsRef,
  VcsRefreshStatusResult,
  VcsStatusInput,
  VcsStatusResult,
  VcsStatusSubscriptionInput,
  VcsSwitchRefInput,
  VcsSwitchRefResult,
} from "@goat/contracts";
import type {
  GitCheckoutBranchResult,
  GitCreateBranchResult,
  GitDeleteBranchResult,
  GitStatusResult,
} from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../../../host/client.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { notifyWorkspaceMutation, subscribeWorkspaceMutation } from "../goat2/forge/forgePort";
import { timelineHostAtom } from "../goat2/timeline/hostItems";

/** Fallback message when no host client is connected for branch mutations. */
export const GOAT2_REFS_UNAVAILABLE = "Not connected to GOAT host.";

const VCS_STATUS_IDLE_TTL_MS = 10_000;

let refsClient: HostClient | null = null;
let stopWatchingConnection: (() => void) | null = null;
const vcsClientAtom = Atom.make<HostClient | null>(null).pipe(Atom.keepAlive);
const vcsClientListeners = new Set<() => void>();

/** The host client the refs & VCS status reads go through (installed by the mounted toolbar; null: not connected).
 * Each time it (re)connects the refs revision goes up, so a read made while disconnected, or a list the host has since
 * changed, is read again (review P1 on cae5ff1). */
export function setGoat2RefsClient(client: HostClient | null): void {
  if (client === refsClient) return;
  stopWatchingConnection?.();
  stopWatchingConnection = null;
  refsClient = client;
  appAtomRegistry.set(vcsClientAtom, client);
  for (const listener of [...vcsClientListeners]) listener();
  if (client === null) return;
  let open = client.getSnapshot().connection === "open";
  stopWatchingConnection = client.subscribe(() => {
    const now = client.getSnapshot().connection === "open";
    if (now && !open) bumpGoat2Refs();
    open = now;
  });
}

// The refs revision: part of every ref read's key (queries.ts usePaginatedBranches), raised on a reconnect and whenever
// v1's picker asks for fresh refs (refreshLocalStatusForPicker on open; GOAT 2's host has no status refresh, so the
// listing is read again instead).
let refsRevision = 0;
const refsListeners = new Set<() => void>();
export function bumpGoat2Refs(): void {
  refsRevision++;
  for (const listener of refsListeners) listener();
}
export function subscribeGoat2Refs(listener: () => void): () => void {
  refsListeners.add(listener);
  return () => { refsListeners.delete(listener); };
}
export function goat2RefsRevision(): number {
  return refsRevision;
}
/** Resolves the active HostClient used for VCS reads and branch mutations. */
export function resolveGoat2VcsClient(): HostClient | null {
  return refsClient ?? appAtomRegistry.get(timelineHostAtom);
}

/** One list_refs read: v1's input, v1's result, or the host's error. */
export async function listGoat2Refs(input: VcsListRefsInput): Promise<VcsListRefsResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(GOAT2_REFS_UNAVAILABLE);
  const answer = await client.listRefs(input as unknown as Parameters<HostClient["listRefs"]>[0]);
  if (!answer.ok) throw new Error(answer.error.message);
  return answer.value as unknown as VcsListRefsResult;
}

export interface CreateGoat2BranchInput {
  readonly cwd: string;
  readonly branch: string;
  readonly startPoint?: string;
  readonly checkout?: boolean;
  readonly threadId?: string;
}

/** Creates a local Git branch via `git_create_branch`, bumping ref & workspace mutation revisions. */
export async function createGoat2Branch(
  input: CreateGoat2BranchInput,
): Promise<GitCreateBranchResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(GOAT2_REFS_UNAVAILABLE);
  const answer = await client.gitCreateBranch({
    cwd: input.cwd,
    branch: input.branch,
    ...(input.startPoint !== undefined ? { startPoint: input.startPoint } : {}),
    ...(input.checkout !== undefined ? { checkout: input.checkout } : {}),
    ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
  });
  if (!answer.ok) {
    throw new Error(answer.error?.message ?? `Failed to create branch '${input.branch}'.`);
  }
  const created = answer.value?.gitCreateBranch;
  if (!created) {
    throw new Error("Invalid git_create_branch response from host.");
  }
  bumpGoat2Refs();
  notifyWorkspaceMutation(input.cwd);
  return created;
}

export interface CheckoutGoat2BranchInput {
  readonly cwd: string;
  readonly branch: string;
  readonly threadId?: string;
}

/** Checks out a local or remote-tracking Git branch via `git_checkout_branch`, refreshing refs & status. */
export async function checkoutGoat2Branch(
  input: CheckoutGoat2BranchInput,
): Promise<GitCheckoutBranchResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(GOAT2_REFS_UNAVAILABLE);
  const answer = await client.gitCheckoutBranch({
    cwd: input.cwd,
    branch: input.branch,
    ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
  });
  if (!answer.ok) {
    throw new Error(answer.error?.message ?? `Failed to switch to branch '${input.branch}'.`);
  }
  const checkedOut = answer.value?.gitCheckoutBranch;
  if (!checkedOut) {
    throw new Error("Invalid git_checkout_branch response from host.");
  }
  bumpGoat2Refs();
  notifyWorkspaceMutation(input.cwd);
  return checkedOut;
}

export interface DeleteGoat2BranchInput {
  readonly cwd: string;
  readonly branch: string;
  readonly force?: boolean;
  readonly threadId?: string;
}

/** Deletes a local Git branch via `git_delete_branch` (safe `-d` by default, `-D` when `force: true`). */
export async function deleteGoat2Branch(
  input: DeleteGoat2BranchInput,
): Promise<GitDeleteBranchResult> {
  const client = resolveGoat2VcsClient();
  if (client === null) throw new Error(GOAT2_REFS_UNAVAILABLE);
  const answer = await client.gitDeleteBranch({
    cwd: input.cwd,
    branch: input.branch,
    ...(input.force !== undefined ? { force: input.force } : {}),
    ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
  });
  if (!answer.ok) {
    throw new Error(answer.error?.message ?? `Failed to delete branch '${input.branch}'.`);
  }
  const deleted = answer.value?.gitDeleteBranch;
  if (!deleted) {
    throw new Error("Invalid git_delete_branch response from host.");
  }
  bumpGoat2Refs();
  notifyWorkspaceMutation(input.cwd);
  return deleted;
}

/**
 * Returns true only for local branches that may be deleted from the UI.
 * Never allows deleting the current branch, default branch (`isDefault`, `main`, `master`), or remote refs.
 */
export function isBranchEligibleForDelete(
  ref: Pick<VcsRef, "name" | "current" | "isDefault" | "isRemote">,
  currentBranch?: string | null,
): boolean {
  if (ref.current) return false;
  if (currentBranch && ref.name === currentBranch) return false;
  if (ref.isDefault) return false;
  if (ref.name === "main" || ref.name === "master") return false;
  if (ref.isRemote) return false;
  return true;
}

export interface UnmergedBranchErrorInfo {
  readonly isUnmerged: boolean;
  readonly unmergedCount: number | null;
}

/** Detects host `git_delete_branch` unmerged-branch refusals and parses commit count if present. */
export function parseUnmergedBranchError(error: unknown): UnmergedBranchErrorInfo {
  const message = error instanceof Error ? error.message : String(error ?? "");
  const isUnmerged = /not fully merged|unmerged commit/i.test(message);
  if (!isUnmerged) {
    return { isUnmerged: false, unmergedCount: null };
  }
  const countMatch = /(\d+)\s+unmerged\s+commit/i.exec(message);
  const parsed = countMatch?.[1] ? Number.parseInt(countMatch[1], 10) : Number.NaN;
  return {
    isUnmerged: true,
    unmergedCount: Number.isFinite(parsed) && parsed > 0 ? parsed : null,
  };
}

/** Formats the unmerged-branch confirmation label (`"3 unmerged commits"` or `"Unmerged commits"`). */
export function formatUnmergedDeletePrompt(unmergedCount: number | null): string {
  if (unmergedCount !== null && unmergedCount > 0) {
    return `${unmergedCount} unmerged ${unmergedCount === 1 ? "commit" : "commits"}`;
  }
  return "Unmerged commits";
}

function normalizePrState(state: string): "open" | "closed" | "merged" {
  if (state === "open" || state === "closed" || state === "merged") return state;
  return "open";
}

function toVcsStatusResult(status: GitStatusResult): VcsStatusResult {
  const prSummary = status.pr;
  const providerDef =
    prSummary !== null
      ? (sourceControlClients.findByChangeRequestUrl(prSummary.url) ??
        sourceControlClients.findByPublicHost(prSummary.host))
      : undefined;
  return {
    isRepo: status.isRepo,
    ...(providerDef !== undefined && prSummary !== null
      ? {
          sourceControlProvider: {
            kind: providerDef.kind,
            name: providerDef.label,
            baseUrl: `https://${prSummary.host}`,
          },
        }
      : {}),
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
  input: { readonly cwd: string; readonly includePr: boolean },
): Promise<GitStatusResult> {
  const answer = await client.gitStatus(input);
  if (!answer.ok) {
    throw new Error(answer.error?.message ?? "Could not load Git status.");
  }
  const status = answer.value?.gitStatus;
  if (!status) {
    throw new Error("Invalid git_status response from host.");
  }
  return status;
}

function createGitStatusAtom<A>(
  label: string,
  cwd: string,
  includePr: boolean,
  map: (status: GitStatusResult) => A,
): Atom.Atom<AsyncResult.AsyncResult<A, Error>> {
  return Atom.make((get): AsyncResult.AsyncResult<A, Error> => {
    const client =
      get(vcsClientAtom) ??
      get(timelineHostAtom) ??
      refsClient ??
      appAtomRegistry.get(timelineHostAtom);
    let live = true;
    let generation = 0;
    let forgeEnabled = false;
    let stopCapWatch: (() => void) | null = null;
    let stopWorkspaceWatch: (() => void) | null = null;
    let stopRefsWatch: (() => void) | null = null;

    const onClientChange = () => {
      if (live) get.refreshSelf();
    };
    vcsClientListeners.add(onClientChange);

    get.addFinalizer(() => {
      live = false;
      generation += 1;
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

    const fetchStatus = () => {
      if (!live || !forgeEnabled) return;
      const currentGen = ++generation;
      void readGoat2GitStatus(client, { cwd, includePr }).then(
        (status) => {
          if (!live || currentGen !== generation) return;
          get.setSelf(AsyncResult.success(map(status)));
        },
        (error: unknown) => {
          if (!live || currentGen !== generation) return;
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
  const { cwd, includeRemote } = JSON.parse(key) as {
    readonly cwd: string;
    readonly includeRemote?: boolean;
  };
  return createGitStatusAtom(
    `goat2-vcs:status:${key}`,
    cwd,
    includeRemote !== false,
    toVcsStatusResult,
  );
});

const branchFamily = Atom.family((cwd: string) =>
  createGitStatusAtom(`goat2-vcs:branch:${cwd}`, cwd, false, toVcsBranchStatus),
);

type Target = { readonly environmentId: EnvironmentId; readonly input: unknown };
const listRefsFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as VcsListRefsInput;
  return Atom.make(Effect.tryPromise({ try: () => listGoat2Refs(input), catch: (e) => (e instanceof Error ? e : new Error(String(e))) }));
});

export const vcsEnvironment = {
  status: (target: {
    readonly environmentId: EnvironmentId;
    readonly input: VcsStatusSubscriptionInput;
  }): Atom.Atom<AsyncResult.AsyncResult<VcsStatusResult, Error>> | null => {
    const cwd = target.input.cwd.trim();
    if (cwd.length === 0) return null;
    return statusFamily(
      JSON.stringify({
        cwd,
        ...(target.input.includeRemote === undefined ? {} : { includeRemote: target.input.includeRemote }),
      }),
    );
  },
  branch: (target: {
    readonly environmentId: EnvironmentId;
    readonly input: VcsStatusInput;
  }): Atom.Atom<AsyncResult.AsyncResult<VcsBranchStatus, Error>> | null => {
    const cwd = target.input.cwd.trim();
    if (cwd.length === 0) return null;
    return branchFamily(cwd);
  },
  listRefs: (target: { readonly environmentId: EnvironmentId; readonly input: VcsListRefsInput }) => listRefsFamily(JSON.stringify(target.input)),
  readRefs: {
    label: "environment-data:vcs:read-refs",
    run: async (_registry, target) => {
      try {
        return AsyncResult.success(await listGoat2Refs(target.input as VcsListRefsInput));
      } catch (e) {
        return AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))));
      }
    },
  } satisfies AtomCommand<Target, VcsListRefsResult, Error>,
  refreshLocalStatusForPicker: {
    label: "environment-data:vcs:refresh-local-status-for-picker",
    run: async (_registry, target) => {
      bumpGoat2Refs();
      const client = resolveGoat2VcsClient();
      const input = target.input as { readonly cwd?: string; readonly localOnly?: boolean } | null;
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
      try {
        const input = target.input as VcsCreateRefInput & {
          readonly startPoint?: string;
          readonly threadId?: string;
        };
        const created = await createGoat2Branch({
          cwd: input.cwd,
          branch: input.refName,
          ...(input.startPoint !== undefined ? { startPoint: input.startPoint } : {}),
          checkout: input.switchRef ?? false,
          ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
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
      try {
        const input = target.input as VcsSwitchRefInput & { readonly threadId?: string };
        const switched = await checkoutGoat2Branch({
          cwd: input.cwd,
          branch: input.refName,
          ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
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
