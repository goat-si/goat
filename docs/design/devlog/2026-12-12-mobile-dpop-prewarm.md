# Mobile: prewarm the managed relay DPoP proof key after protected data is ready

## Problem

The managed relay DPoP signer (`apps/mobile/src/features/cloud/managedRelayLayer.ts`) loaded its proof key lazily,
on the first `thumbprint` or `createProof` call. So the first relay request waited for a keychain read (two when
the key is missing, because the storage migration also checks the legacy name) and, on a fresh install, P-256 key
generation in JavaScript.

## Change

When the signer layer builds, it forks `Cache.get` on its one-entry proof key cache (`Effect.forkScoped`, errors
ignored). The runtime builds its layers only after `whenProtectedDataAvailable` (`apps/mobile/src/lib/runtime.ts`),
so the keychain is readable. A request made while the warm-up runs joins the same lookup. A failed load is not cached
(`timeToLive` is zero for failures), so the first use reads again.

## Proof

- RED on origin/goat2: `pnpm --filter @goat/mobile exec vp test run src/features/cloud/managedRelayLayer.test.ts` fails
  `creates the proof key in the background once the layer is built`: no key is stored within 10 s without a request.
- GREEN: 2 passed, 5 runs in a row. `src/features/cloud src/lib src/startupModuleGraph.test.ts src/connection`:
  154 files, 1499 passed, 1 skipped (already skipped on origin/goat2).
- The failure test (`keeps no failed load`) passes in both orders the warm-up and the first call can race in.

NOT RUN: an on-device measurement of first relay request latency.
