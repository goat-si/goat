// Seam (lane F, wp8 / thread sidebar; wired to GOAT 2 Forge git_status): replaces v1 apps/web/src/state/vcs.ts @916b5cc.
// - `status` and `branch` read live `git_status` through the connected HostClient (gated on `host_status.forge === true`),
//   refreshing on workspace mutations and reconnects, and degrading cleanly when disconnected or forge is unavailable.
// - `readRefs` and `listRefs` read the host's `list_refs` (lane R-REF, goat2 63cd19e) through `setGoat2RefsClient`.
// - `createRef` / `switchRef` / `refreshLocalStatusForPicker` stay honestly refused until the host implements ref switching.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import { sourceControlClients } from "@goat/client-runtime/source-control-clients";
import type {
  EnvironmentId,
  VcsBranchStatus,
  VcsCreateRefResult,
  VcsListRefsInput,
  VcsListRefsResult,
  VcsRefreshStatusResult,
  VcsStatusInput,
  VcsStatusResult,
  VcsStatusSubscriptionInput,
  VcsSwitchRefResult,
} from "@goat/contracts";
import type { GitStatusResult } from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../../../host/client.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { subscribeWorkspaceMutation } from "../goat2/forge/forgePort";
import { timelineHostAtom } from "../goat2/timeline/hostItems";

/** Why the toolbar cannot change refs on this host yet (switch, create, status refresh). */
export const GOAT2_REFS_UNAVAILABLE = "Switching or creating branches is not available yet on this host";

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
/** One list_refs read: v1's input, v1's result, or the host's error. */
export async function listGoat2Refs(input: VcsListRefsInput): Promise<VcsListRefsResult> {
  const client = refsClient ?? appAtomRegistry.get(timelineHostAtom);
  if (client === null) throw new Error("Not connected to GOAT host.");
  const answer = await client.listRefs(input as unknown as Parameters<HostClient["listRefs"]>[0]);
  if (!answer.ok) throw new Error(answer.error.message);
  return answer.value as unknown as VcsListRefsResult;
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
function refused<A>(label: string): AtomCommand<Target, A, Error> {
  return { label, run: async () => AsyncResult.failure(Cause.fail(new Error(GOAT2_REFS_UNAVAILABLE))) };
}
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
    run: async () => {
      bumpGoat2Refs();
      return AsyncResult.failure(Cause.fail(new Error(GOAT2_REFS_UNAVAILABLE)));
    },
  } satisfies AtomCommand<Target, VcsRefreshStatusResult, Error>,
  createRef: refused<VcsCreateRefResult>("environment-data:vcs:create-ref"),
  switchRef: refused<VcsSwitchRefResult>("environment-data:vcs:switch-ref"),
};
