// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/state/vcs.ts @916b5cc. No VCS queries in GOAT 2 yet (Part 3): status and branch give no query (the lifted useEnvironmentQuery reads null as empty).
// Lane F (new-thread brief, BranchToolbar): the branch selector's ref commands (v1 client-runtime state/vcs.ts:310-410,
// readRefs / refreshLocalStatusForPicker / createRef / switchRef) fail with the host's reason and listRefs gives no query:
// GOAT 2's host has no ref listing or switching yet (worktrees lane P5-W), so v1's selector shows no refs and its error.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { AsyncResult, type Atom } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import type { EnvironmentId, VcsCreateRefResult, VcsListRefsResult, VcsRefreshStatusResult, VcsStatusResult, VcsSwitchRefResult } from "@goat/contracts";

/** Why the toolbar cannot read or change refs on this host yet (shown by the selector and the disabled controls). */
export const GOAT2_REFS_UNAVAILABLE = "Branches are not available yet: the worktree module is not on this host yet";

type NoQuery = Atom.Atom<AsyncResult.AsyncResult<VcsStatusResult, never>> | null;
type NoRefs = Atom.Atom<AsyncResult.AsyncResult<VcsListRefsResult, never>> | null;
type Target = { readonly environmentId: EnvironmentId; readonly input: unknown };
function refused<A>(label: string): AtomCommand<Target, A, Error> {
  return { label, run: async () => AsyncResult.failure(Cause.fail(new Error(GOAT2_REFS_UNAVAILABLE))) };
}
export const vcsEnvironment = {
  status: (_input: unknown): NoQuery => null,
  branch: (_input: unknown): NoQuery => null,
  listRefs: (_target: Target): NoRefs => null,
  readRefs: refused<VcsListRefsResult>("environment-data:vcs:read-refs"),
  refreshLocalStatusForPicker: refused<VcsRefreshStatusResult>("environment-data:vcs:refresh-local-status-for-picker"),
  createRef: refused<VcsCreateRefResult>("environment-data:vcs:create-ref"),
  switchRef: refused<VcsSwitchRefResult>("environment-data:vcs:switch-ref"),
};
