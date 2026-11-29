// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/state/vcs.ts @916b5cc. No VCS status queries in GOAT 2 yet (Part 3): status and branch give no query (the lifted useEnvironmentQuery reads null as empty).
// Lane F (new-thread brief, BranchToolbar): refs come from the host's list_refs (lane R-REF, goat2 63cd19e: v1
// VcsListRefsInput in, v1 VcsListRefsResult out, a fresh read every time), through the client the mounted toolbar
// installs (setGoat2RefsClient); readRefs and listRefs answer from it as v1's vcs atoms do (client-runtime state/vcs.ts:
// 268-320). The host has no ref switching, creating or status refresh yet, so createRef / switchRef /
// refreshLocalStatusForPicker fail with the reason.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import type { EnvironmentId, VcsCreateRefResult, VcsListRefsInput, VcsListRefsResult, VcsRefreshStatusResult, VcsStatusResult, VcsSwitchRefResult } from "@goat/contracts";
import type { HostClient } from "../../../host/client.ts";

/** Why the toolbar cannot change refs on this host yet (switch, create, status refresh). */
export const GOAT2_REFS_UNAVAILABLE = "Switching or creating branches is not available yet on this host";

let refsClient: HostClient | null = null;
let stopWatchingConnection: (() => void) | null = null;
/** The host client the refs reads go through (installed by the mounted toolbar; null: not connected). Each time it
 * (re)connects the refs revision goes up, so a read made while disconnected, or a list the host has since changed, is
 * read again (review P1 on cae5ff1). */
export function setGoat2RefsClient(client: HostClient | null): void {
  if (client === refsClient) return;
  stopWatchingConnection?.();
  stopWatchingConnection = null;
  refsClient = client;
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
  if (refsClient === null) throw new Error("Not connected to GOAT host.");
  const answer = await refsClient.listRefs(input as unknown as Parameters<HostClient["listRefs"]>[0]);
  if (!answer.ok) throw new Error(answer.error.message);
  return answer.value as unknown as VcsListRefsResult;
}

type NoQuery = Atom.Atom<AsyncResult.AsyncResult<VcsStatusResult, never>> | null;
type Target = { readonly environmentId: EnvironmentId; readonly input: unknown };
function refused<A>(label: string): AtomCommand<Target, A, Error> {
  return { label, run: async () => AsyncResult.failure(Cause.fail(new Error(GOAT2_REFS_UNAVAILABLE))) };
}
const listRefsFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as VcsListRefsInput;
  return Atom.make(Effect.tryPromise({ try: () => listGoat2Refs(input), catch: (e) => (e instanceof Error ? e : new Error(String(e))) }));
});
export const vcsEnvironment = {
  status: (_input: unknown): NoQuery => null,
  branch: (_input: unknown): NoQuery => null,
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
