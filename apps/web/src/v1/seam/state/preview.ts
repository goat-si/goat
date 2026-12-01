// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/preview.ts @916b5cc. GOAT 2 has no preview browser.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";

const unavailable = new Error("GOAT 2 has no preview browser.");

// eslint-disable-next-line @typescript-eslint/no-explicit-any -- v1 previewEnvironment.open seam accepts arbitrary target payload
export const previewEnvironment: { readonly open: AtomCommand<any, void, Error> } = {
  open: {
    label: "previewEnvironment:open",
    run: async () => AsyncResult.failure(Cause.fail(unavailable)),
  },
};
