// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/assets.ts @916b5cc. GOAT 2 has no asset route yet.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { Atom, AsyncResult } from "effect/reactivity";

const unavailable = new Error("GOAT 2 has no asset route yet.");

// Typed loosely: GOAT 2 never runs these queries for real; every call is the same failure.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const failing = Atom.family((_target: any) => Atom.make(AsyncResult.failure<any, Error>(Cause.fail(unavailable))));

export const assetEnvironment = { createUrl: failing } as const;
