# Forge helper wire recorder

From the repository root, with the workspace installed (`pnpm install --frozen-lockfile`):

```
node crates/goat2-host-forge/tests/fixtures/forge-contract/recorder/record.ts
```

Each scenario starts a fresh `apps/forge-helper/src/main.ts` process and a loopback HTTP server.
The helper uses its source-test v1 resolver and the adjacent workspace resolver for
`@goat2/client`; no provider adapter or response is simulated inside the helper. The server
records the request and returns the scripted response. A scenario that never reaches the
server fails instead of writing a misleading HTTP fixture. URL, host, test token and `syncedAt`
values are replaced with replay placeholders. Basic authorization is omitted because replay
cannot substitute a token embedded in base64; the Rust replay test checks Bitbucket API-token
authorization separately.

Azure recordings use empty settings. All Bitbucket recordings use
`settings: {trustedHosts: {bitbucket: ["{{host}}"]}}`, a loopback
`GOAT_BITBUCKET_API_BASE_URL={{origin}}/2.0`, and a request credential with
`secretKind: "accessToken"` and account `person@example.test`, except
`pr-get-success-api-token`, which uses `secretKind: "apiToken"` with the same account. These are test-only
loopback settings, not production defaults. PATH is `/nonexistent`. Fixture errors record
only the host-side code; 429 retry timestamps need a separate assertion.

Current matrix: successful `pr.get`, `pr.detail`, `pr.timeline`, and one-file `pr.diff`; an empty Azure `pr.list`; `pr.get` against HTTP 401, 403, 404, 429, malformed JSON, wrong PR number, cross-origin redirects, a followed same-origin redirect (renamed repository) and a redirect loop past v1's three hops. Azure also covers API-version negotiation and sign-in HTML. Both providers cover comment and update writes; Bitbucket also covers comment editing, replies, resolving and reopening threads, closing, and approving.
This is a partial matrix: remaining writes, paging, retry-time, and
other RPC scenarios still need recording. Native Bitbucket replay also needs the test-only
trusted-host/API-base constructor from the Bitbucket implementation lane.
