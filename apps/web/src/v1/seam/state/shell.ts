// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/shell.ts @916b5cc. GOAT 2 cannot open files in an editor yet.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";

const unavailable = new Error("GOAT 2 cannot open files in an editor yet.");

// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const shellEnvironment: { readonly openInEditor: AtomCommand<any, void, Error> } = {
  openInEditor: {
    label: "shellEnvironment:openInEditor",
    run: async () => AsyncResult.failure(Cause.fail(unavailable)),
  },
};
