# Mobile: load the managed relay DPoP proof key on first use again

## Goal

A Pen-only Bot Home launch builds the mobile runtime without reading, creating or validating the managed relay DPoP
proof key. The key is loaded when the first managed relay request asks for its thumbprint or a proof, as in GOAT 1.
This entry covers the proof key only: access tokens, key storage, algorithms, permissions and relay authentication
are unchanged.

## Baseline & Audit Evidence

- Base: `goat2` at `de5ec10b87c`. The trace commit `bc43f650592` has the same
  `apps/mobile/src/features/cloud` and `apps/mobile/src/lib/runtime.ts` (`git diff --stat bc43f650592 HEAD` on those
  paths prints nothing).
- Reported by the parent lane (local Release Hermes simulator trace at `bc43f650592`): one Effect step held the JS
  thread for 603 ms, and focused timing put 671 ms inside `apps/mobile/src/features/cloud/dpop.ts:186-197` at
  `de5ec10b87c`, the synchronous validation of a stored key (`p256.getPublicKey` and the x/y comparison). The caller
  was the background lookup that `managedRelayLayer.ts:35` forks when the layer builds. Not measured again here.
- Read in code: #5405 (`6f72454b721`) added that fork (`yield* loadProofKey.pipe(Effect.ignore, Effect.forkScoped)`)
  and the matching `lib/runtime.ts` comment, so the key was read and checked during every launch after protected data
  became available.
- Read in code: GOAT 1 `origin/dev` `apps/mobile/src/features/cloud/managedRelayLayer.ts:19-31` builds the same
  one-entry `Cache` and returns the signer with no fork, so the key is loaded on first use.
- Read in code: the relay client itself does not touch the signer while it builds.
  `packages/client-runtime/src/relay/managedRelay.ts:467-473` takes the service and loads the access token store. The
  first signer call is `authorize` (`:656`, `signer.thumbprint`, then `createProof`). The HTTP helpers that take the
  signer as an `Option` call it only for a managed relay route.
- Read in code: effect 4.1.3 `Cache.get` (`effect/src/Cache.ts:627-697`). Concurrent callers join one lookup fiber.
  An exit whose `timeToLive` is zero (the signer's failures) is removed. When the last caller is interrupted, the
  lookup is interrupted and its entry removed. So on-demand loading needs only the removal of the fork.

## Decisions

- Remove the fork and keep the existing per-layer `Cache.get` path unchanged (lane decision under the parent brief,
  which asked for GOAT 1's on-demand use). `dpop.ts`, the cache options and both signer methods are untouched.
- Tradeoff: the first managed relay request now waits for the key lookup itself, which is a keychain read plus about
  600 ms of validation on a stored key in the reported trace (on a fresh install, a P-256 key generation and a write).
  It no longer finds the key already loaded. GOAT Connect is not shipped on mobile, so a Pen-only launch never pays
  this, and the cost moves from every launch to the first relay request of a session that uses the managed relay.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile1216_relay_demand` | D8 child of the mobile startup lane | `managedRelayLayer.ts`, its test, a `lib/runtime.ts` comment, this entry | local commit, see the lane report (2026-12-16) |

## Verification Proofs

Tests in `apps/mobile/src/features/cloud/managedRelayLayer.test.ts` use the real built `ManagedRelayLayer.layer`
with `Dpop.layer`. They count reads and writes of the proof key in the mocked secure store and every
`p256.getPublicKey` call, which covers both generating a key and validating a stored one:

1. Building the relay client and signer, idling 250 ms of real time and closing the layer: 0 reads, 0 writes,
   0 derivations, no stored key.
2. Fresh key: three concurrent first callers (`thumbprint`, `createProof`, `thumbprint`) share one lookup (2 reads,
   the key and its legacy name, 1 write, 1 derivation). The proof verifies with Node crypto (ES256 over the header
   and payload, RFC 7638 thumbprint equal to `signer.thumbprint`, `htm` and `htu`). Later calls reuse the key.
3. Stored key: 0 reads through idle. The first concurrent calls give 1 read and 1 validation, no write, the same
   thumbprint, and a verified proof.
4. A rejected keychain read is not cached: the next use reads again and succeeds.
5. An invalid stored key (private key not matching its public key) fails `thumbprint` with
   `ManagedRelayDpopKeyLoadError` and `createProof` with `ManagedRelayDpopProofCreationError`, reads and checks again
   on each use, and is never overwritten.
6. An interrupted first use, cancelled while the keychain read is pending, leaves no lookup behind. The next use
   reads again and gets the stored key.

- RED at `de5ec10b87c` with only the new test: `pnpm exec vp test run --maxWorkers=2
  src/features/cloud/managedRelayLayer.test.ts` (in `apps/mobile`) gives exit 1, 4 failed and 2 passed. Tests 1, 2, 3
  and 6 fail because the background lookup ran: test 1 saw `{ reads: 2, writes: 1, derives: 1 }`, and test 6 saw the
  cancelled caller's lookup survive. Tests 4 and 5 pass both before and after.
- GREEN with the change: the same command passes 6 of 6, five runs in a row.
- `pnpm exec vp test run --maxWorkers=2 src/features/cloud src/lib src/connection src/startupModuleGraph.test.ts
  src/features/agent-awareness src/persistence/mobile-preferences.startup.test.ts` (in `apps/mobile`): exit 0,
  193 files, 2107 passed, 1 skipped. The suite includes `src/lib/protectedData.test.ts` and the runtime boot tests.
  Protected-data gating in `lib/runtime.ts` is unchanged code, and only its comment changed.
- `pnpm exec tsc --noEmit` (in `apps/mobile`): exit 0.
- oxlint on the three changed source files: 0 diagnostics in 3 files. `pnpm check:ratchets`: exit 0.

NOT RUN: Release Hermes simulator before/after trace and first-relay-request timing (owned by the parent lane).
NOT RUN: full `@goat/mobile` test suite. NOT RUN: a live managed relay request (no real credentials or authentication
were used). NOT RUN: CI.

## Open Gaps

- The parent lane compares the simulator launch trace and decides on landing.
- If GOAT Connect ships on mobile later, the first relay request carries the key lookup. Prewarming it then should
  happen off the launch path, after first frame or idle and only for signed-in accounts, so a Pen-only launch still
  reads no key.
