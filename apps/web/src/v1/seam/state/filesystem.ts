// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/filesystem.ts @916b5cc. GOAT 2 cannot read workspace files from the UI yet.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";
import * as Cause from "effect/Cause";

import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { Atom, AsyncResult } from "effect/reactivity";

const unavailable = new Error("GOAT 2 cannot read workspace files from the UI yet.");

// Typed loosely: GOAT 2 never runs these queries for real; every call is the same failure.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const failing = Atom.family((_target: any) => Atom.make(AsyncResult.failure<any, Error>(Cause.fail(unavailable))));

export const filesystemEnvironment = { getMetadata: failing } as const;

/** P3-F (lifted file viewer and projectFilesQueryState): GOAT 2's owner session reads its workspace files (v1
 * useFilesystemReadAccess, state/filesystem.ts:14-25, over resolveFilesystemReadAccess's shape). */
export function useFilesystemReadAccess(environmentId: EnvironmentId | null): {
  readonly canReadFiles: boolean;
  readonly isPending: boolean;
  readonly error: string | null;
} {
  return environmentId === GOAT2_ENVIRONMENT_ID
    ? { canReadFiles: true, isPending: false, error: null }
    : { canReadFiles: false, isPending: false, error: "This environment is not connected." };
}
