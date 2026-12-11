// Seam (G20) for v1 apps/web/src/rpc/notes/atoms.ts @916b5ccc1b2:
// GOAT 2 has no notes service yet.
import type { EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

const NO_PERMISSION = Atom.make(false);

export const notesRpc = {
  write: {
    permissionAtom: (_environmentId: EnvironmentId | null) => NO_PERMISSION,
  },
} as const;
