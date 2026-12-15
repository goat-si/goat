# Delay managed relay proof work until the first request

The warm-up in #5405 started a proof-key lookup whenever the shared mobile runtime started.
While testing an isolated Pen connection, the app's JS thread spent 603 ms on a single effect.
A separate instrumented run identified a 671 ms synchronous call validating a stored P-256 key
in `apps/mobile/src/features/cloud/dpop.ts`. That interval overlapped the Pen identity lookup.
Timing the surrounding await alone would misattribute this cost to secure storage.

In `bede5368fda` the mobile signer goes back to the on-demand cache behavior in GOAT 1
`bd37d35b333`, `apps/mobile/src/features/cloud/managedRelayLayer.ts:19–31`. An ordinary Pen connection
has no need to sign a managed relay request. If a session uses the managed relay, the first request
now pays for reading and validating or creating its key. Both proof and thumbprint calls share
one lookup. The actual validation, signing, protected-data check, token storage, permission checks
and retry policy are unchanged. This claim only covers the proof key.

The integration tests use the real layer with isolated test storage and count key reads, writes
and public-key derivations. Under the Effect test clock the original code read twice, wrote once
and derived once at startup. The new code did none of these things. Three simultaneous callers
were held at one read before release and verified the resulting proof. Further tests covered a
stored key, failed read, mismatched stored key, cancellation and retry. Invalid data is never
overwritten. All six cases passed with the concurrent-read barrier in `27ea197a02b`.

NOT RUN: production account, physical phone, live managed relay or first-use relay network timing.
