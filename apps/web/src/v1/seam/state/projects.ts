// Seam (lane F): replaces v1 apps/web/src/state/projects.ts @916b5cc. v1's project atoms read and write workspace files
// over the environment RPC. The lifted ProposedPlanCard needs only projectEnvironment.writeFile ("Save to workspace"),
// which v1 itself disables without a workspace root (ProposedPlanCard.tsx:183); GOAT 2 passes none, so the command never
// runs from the UI. If it is called anyway it fails with an explicit error instead of pretending to save.
// The lifted ChatMarkdown also asks for projectEnvironment.searchEntries (file links); GOAT 2 has no workspace search,
// so it fails like writeFile.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import { Atom } from "effect/reactivity";

const unavailable = new Error("GOAT 2 cannot write workspace files yet.");

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const searchEntries = Atom.family((_target: any) => Atom.make(AsyncResult.failure<any, Error>(Cause.fail(new Error("GOAT 2 has no workspace search yet.")))));

export const projectEnvironment: {
  readonly writeFile: AtomCommand<unknown, { readonly relativePath: string }, Error>;
  readonly searchEntries: typeof searchEntries;
} = {
  searchEntries,
  writeFile: {
    label: "project:write-file",
    run: async () => AsyncResult.failure(Cause.fail(unavailable)),
  },
};
