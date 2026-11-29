// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/state/vcs.ts @916b5cc. No VCS queries in GOAT 2 yet (Part 3): status and branch give no query (the lifted useEnvironmentQuery reads null as empty).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AsyncResult, Atom } from "effect/reactivity";
import type { VcsStatusResult } from "@goat/contracts";

type NoQuery = Atom.Atom<AsyncResult.AsyncResult<VcsStatusResult, never>> | null;
export const vcsEnvironment = {
  status: (_input: unknown): NoQuery => null,
  branch: (_input: unknown): NoQuery => null,
};
