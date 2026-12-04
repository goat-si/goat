# 020 — WP2 runs real v1 drivers behind account-scoped credentials

**Before:** WP1 provides a supervised fake read and no credential storage. **After:** the real pinned
driver registry runs once per helper generation; provider status, `pr.get` and `pr.detail` work
against controlled transports; configured/environment/CLI identities isolate every cache and request.
Production Inner.forge remains unavailable until WP4. No live forge or vault success is claimed.

Architect proposal P3G-WP2-01..09 is accepted with the explicit owner/P3-V decisions below. Work is
split into disjoint packets after the private wire DTO is fixed; main owns protocol integration,
dependencies, combined tests and delivery.
Same-architect reflection is ALIGNED after adding the true redirect-refusal matrix, CLI token snapshot
binding, payload_too_large consumer chain and successful-content canary refusal. Independent A follows.

Independent A1's six findings were accepted and folded in. Architect reflection is ALIGNED after
fresh vault fingerprints, GitHub manual redirect refusal, all-command GitLab probes, phase-split size
tests, every-provider acceptance and separate quota recovery, plus provider-owned credential/detached
work and shared same-origin controls. Same-reviewer A2 follows.

Independent A2 accepted those repairs but found Cursor Origin's CLI viewer/avatar subprocesses and
singleton viewer/avatar state could still cross admitted account snapshots (W2-A2-F1/F2). Both findings
are accepted. Architect repair W2-A2-R1/R2 below removes unbound enrichment, fails viewer identity
closed, scopes all remaining shared state and adds real-driver isolation proofs. Same-architect
reflection is ALIGNED; same-reviewer A3 follows.

Independent A3 closed both Origin WP2 findings but found WP4's viewer-dependent list path lacked a
producer/gate (W2-A3-F1). The finding is accepted. WP2 keeps bound status/summary/detail independent;
004/040/050 now gate every Origin list involvement and list-backed MCP search on a real bound viewer,
with visible typed refusal and zero Origin list calls otherwise. Architect reflection is ALIGNED after
distinguishing mixed and Origin-only MCP results. Same-reviewer A4 follows. P3-V's reader landed at
origin/goat2 `1aa9138c957`; the lane rebased cleanly onto origin/goat2 `49aec302`, producing lane head
`1b27f5ee0a7840ed24526bb313a83727df666d18` with that reader as an ancestor.

Independent A4 found no High/Critical issue and closed W2-A3-F1 at plan level; prior repairs remain
present. **VERDICT: PASS.** Implementation still requires the P3-V integration and fresh C evidence.

## WP2-01 — Repair the supervisor before real activation

- **MODIFY** `crates/goat2-host/src/forge/helper.rs`: reserve bounded pending/frame/byte capacity
  for shutdown independently of 64 ordinary reads. Required cancellation retains its bounded queue;
  inability to queue it retires the generation. Blocked OS writes still fail at the deadline.
- Give initialization a bounded lifetime and every staggered joining caller its own absolute
  deadline. The first caller's expiry cannot fail a later joiner with budget remaining. No failed
  request is replayed.
- Add a 64-delayed-read + shutdown regression and a 700 ms joiner/1 s budget regression. Both fail on
  the WP1 implementation and pass before any real provider is enabled.

## WP2-02 — Lift the complete pinned import closure

- **NEW** `apps/forge-helper/v1/packages/source-control-{core,github,gitlab,forgejo,bitbucket,
  azure-devops,gitcafe,cursor-origin}/src/server/**` at
  `25cd07b7ba54d311791dc9ecbb012c6f181357a0`, including generated GraphQL modules and
  `source-control-github/schema/github.graphql.ts`. Include testing host/fake only for tests and
  `source-control-definitions/src/registry.ts` only as manifest evidence; use the existing web
  registry rather than a second implementation.
- **NEW** mirrored `src/shared/*` bridge files re-export existing `apps/web/src/v1` definitions.
  Lift missing shared server modules (HostProcess, collectStreamText, diffCutLines, gitPatchPath,
  randomUuid, shell and their actual dependency closure) without duplicating existing modules.
- **NEW** `apps/forge-helper/src/v1Aliases.ts` is the single map used by `vite.config.ts` and
  `tsconfig.v1.json`. Fail unresolved imports. `v1/manifest.json` and
  `apps/forge-helper/scripts/check-v1.ts` record/check pin, upstream path, source hash and every
  adaptation. Record the complete lift in docs/PROVENANCE.md.
- Dependencies use the actual graph: Effect 4.1.3, @effect/platform-node 4.1.2 and Azure diff 8.0.3
  when reached. Root pnpm-lock.yaml updates only through preflighted pnpm install; review install
  scripts and lockfile.

## WP2-03 — Implement the real SourceControlHost port

- **NEW** `apps/forge-helper/src/host/{index,settings,process,git}.ts` implements the pinned port,
  not v1 orchestration: fresh settings, bounded process execution with stdin/stdout/stderr limits,
  timeout/cancellation/failure classification/keyed concurrency, and all used git methods including
  the nested-effect remotes call. Argument arrays never use shell interpolation. Shared config writes
  serialize by resolved common git directory; WP2 reads perform no git mutation.
- Lift used v1 process/git primitives into the checked manifest. Abort interrupts the Effect and its
  child process, not just the protocol call. Extend helper cancellation beyond pr.get to provider
  status/detail and any other admitted WP2 operation.
- **NEW** `apps/forge-helper/src/drivers/registry.ts`: construct each real driver once per helper
  generation in an Effect scope with SourceControlHost, SourceControlRateLimit, HttpClient,
  FileSystem and Digest. Request/credential context is Effect-fiber scoped, never mutable global.

## WP2-04 — Credential identity is a coherent snapshot

- **NEW** `crates/goat2-host/src/forge/credentials.rs`: separate P3-V FileSecretStore directory.
  Each configured record has permanent random credential id, normalized destination and monotonic
  generation. Rotation/disconnect/read-modify-write serialize under the store lock. Disconnect writes
  an atomic tombstone retaining id and advanced generation. Dispatch rechecks generation and fences
  stale completions. Host/process crash safety is claimed; no new power-loss/fsync guarantee is
  attributed to FileSecretStore.
- Resolve configured identity as `{credentialId,generation}`; environment/CLI identity as
  `{provider,normalizedOrigin,account,opaqueFingerprint}`. Resolve identity after lease admission
  and before cache/flight lookup. If that requires a credential snapshot/fresh source read, qualify
  the read path accordingly; never reuse an entry under an unknown identity. The dispatched secret
  value is bound to that exact snapshot, with no fallback to another account.
  Every identity includes a fresh `sourceFingerprint` of its current value, including a vault value
  whose reference/id/generation did not change. Request-time read_reference therefore runs before
  cache/flight lookup and the snapshot supplies both identity and eventual dispatch. A value rotating
  behind the same 1Password reference selects a new identity without reconnect. Test that rotation and
  an in-flight old snapshot fenced before launch.
- **Use P3-V's approved API:** `secrets::read_reference(reader,reference)` for every vault read,
  sharing its 8-active/128-waiting gate, and `OnePasswordReader::new(accounts)` for validated
  request-time `op --cache=false read --account=... --no-newline <reference>` (1 MiB, 45 s,
  value-free errors, no value cache). Integrate origin/goat2 `1aa9138c957`, where the reviewed
  reader landed, before WP2 implementation. Always call `read_reference(&reader,&reference)`;
  direct `ReferenceReader::read` bypasses the process-wide admission and is forbidden. Use
  `OnePasswordReader::with_run(accounts,program,Run)` for controlled tests; direct file/env/CLI work
  does not fabricate a vault implementation.

## WP2-05 — Scope caches at every layer

- **MODIFY** `crates/goat2-host/src/forge/mod.rs` and tests: keys include execution context,
  operation, canonical authority/repository/PR and credential identity. Rotation/disconnect advances
  generation and prevents old waiters filling new scope. Raw tokens never appear in keys/debug/logs.
- Audit provider-local detail/capability/list caches and flights, including GitLab's
  `GitLabPullRequestProvider.ts:127,351`. Add the request credential scope to every such key or
  bypass/disable that provider cache so Rust owns caching. A later MCP fresh read bypasses provider
  cache **and existing flights**, not only Rust cache.
- GitHub uses v1 `PinnedGitHubCredential` per Effect execution and credential-scoped rate limits
  (`GitHubRequestPolicy.ts:21,227`), never captured ambient/default account credentials.
- Cursor Origin's singleton OriginCli token cache and GitCafe's provider-local credential cache are
  adapted to use the admitted request's CredentialSnapshot, or those providers refuse activation.
  A 401 never rereads/retries with another credential. Test actual outgoing auth for same-account
  rotation, overlapping requests and 401; no provider-local cache can replace the snapshot.
- Adapt the lifted `OriginCli.ts`, `OriginPullRequestProvider.ts` and
  `OriginSourceControlProvider.ts` behind `src/drivers/cursor-origin.ts`. The admitted
  CredentialSnapshot supplies every Origin HTTP request. Do not invoke `origin auth status`,
  `origin pr view` or `origin pr list` to populate request-scoped viewer/avatar data unless a supported
  invocation is proven to bind that exact snapshot. Until then remove those enrichment calls and their
  warm-ups. The implicit `origin auth token` read is trusted snapshot acquisition only; it never runs
  again inside an admitted detail operation.
- `getViewer` returns fixed `unavailable` until an actual supported source proves that its viewer
  belongs to the exact admitted credential snapshot **and** has the email identity semantics Origin's
  authored query expects. Never return an empty or guessed identity. Provider status may report real
  executable state and `auth: unknown` without an account when binding is unproven. The snapshot-bound
  `/v1/origin/namespaces` read may supply a verified namespace for status, but is not an email-valued
  viewer. Snapshot-bound status, summary/detail and local linked-PR reads remain independently usable.
- Summary/detail use the actor returned by snapshot-bound HTTP. Return `avatarUrl: null`; if HTTP has
  no actor, omit optional `author` rather than fabricate one. Detail remains supportable without a
  bound viewer/avatar because its PR/check/repository/mergeability reads use HTTP. Record omitted
  avatar enrichment in docs/parity/forge.md.
- Cursor Origin avatar/viewer/token warm-up fibers are bound to the admitted request's Effect Scope
  and lease, or removed. No helper-lifetime fork survives cancellation/close. Test that cancel/lease
  closure prevents subsequent provider dispatch and leaves no detached work.
- Remove `viewerAccount`/`viewerExpiresAt`, `avatarCache` and `avatarRead` with the unbound enrichment.
  Disable or credential-scope Origin's PR, repository-settings, check, base-tip, mergeability and
  `lastSeen` state and flights as well. Any later viewer/avatar implementation keys state by complete
  credential identity and retains request-lease ownership; it cannot join work whose last lease is
  closing. Future list/activity avatar enrichment and `origin pr checkout` need the same binding proof
  before WP4 enables them; they are not WP2 detail dependencies.

## WP2-06 — Private wire DTO and real GitHub vertical

- **NEW** `crates/goat2-host/src/forge/protocol.rs`: host-private validated DTOs for provider status,
  summary and detail, matching WP3's planned fields without taking a WP3 dependency. WP4 adds the
  public contract-parity test before integration.
- **MODIFY** `apps/forge-helper/src/{protocol,server,validation}.ts`, `PROTOCOL.md` and Rust
  helper: closed `forge.providers`, `pr.get` and `pr.detail` requests/results. Credentials travel
  only in the admitted stdin frame. Queued-frame Debug is redacted before frames can hold secrets;
  fixed errors and successful content receive canary checks.
- **NEW** `apps/forge-helper/src/drivers/github.ts`: call real v1 getChangeRequestSummary and
  getChangeRequest, map nullable fields into the closed DTO, add admitted identity/syncedAt and verify
  returned host/repository/number. Use the actual driver with an injected Effect HttpClient that
  rejects unexpected calls. Include the v1 GraphQL fixtures and explicitly handle the construction
  probe `gh config get http_unix_socket`.
- **MODIFY** the adapted v1 `GitHubHttpClient.ts`/socket transport: use manual redirect handling on
  both ordinary and socket HTTP. Refuse every cross-origin redirect with a fixed error before any
  request reaches that destination; preserve only explicitly validated same-origin method/body rules.
  Tests include v1's formerly credential-stripped follow case, now asserting zero cross-origin
  requests. Record this owner-required security difference in docs/parity/forge.md.

## WP2-07 — Bind glab to the exact destination

- **MODIFY** `src/host/process.ts` and `src/drivers/gitlab.ts`: validate provider, normalized host
  **and port**, repository, effective remote and every --hostname before creating a child env. Apply
  the admitted token only to that glab invocation after v1's token-scrubbing rules; never mutate
  process.env. Reconcile request host with the command when v1's captured default host would blank
  token variables for another host.
- **NEW** `src/drivers/gitlabRedirectProbe.ts`: before credentialed GitLab activation, run the real
  selected glab binary against controlled local endpoints with a synthetic canary. Verify a
  cross-origin redirect carries no Authorization/credential. Bind the result to the resolved binary's
  path/version/content fingerprint and refuse activation if the probe cannot run or is inconclusive.
  This is a pre-activation capability gate, not only a later checklist item. Fake-glab tests cover
  pass/redirect-leak/indeterminate/failure; the actual-CLI controlled proof is required on the machine
  where that CLI is enabled. No real user token participates in the probe.
  The probe uses the production glab api invocation and exercises every enabled method plus
  301/302/303/307/308. The initial endpoint must receive the synthetic credential; the cross-origin
  endpoint must receive **no request at all**, because the redirect itself is refused. Credential-free
  following still fails activation. If the CLI cannot prove this, the adapter needs an enforceable
  same-origin transport boundary or leaves credentialed GitLab disabled. The threat model is unchanged.
  Inventory every enabled command family, not only glab api: cover each actual glab mr action and any
  other provider path used now or added in WP4, with its methods and redirect statuses. A command
  family without a passing probe or an enforceable shared same-origin boundary remains unavailable.
  WP4 may not silently enable it after the api-only proof.
- **NEW** `apps/forge-helper/src/host/http.ts`: one enforced same-origin HttpClient boundary for
  every provider using shared HTTP (GitHub, Cursor Origin, Bitbucket, Azure DevOps, Forgejo/Gitea,
  GitCafe and any other reached adapter). It manually handles redirects and refuses cross-origin
  before dispatch; provider-specific/socket/CLI paths use an equivalent adapter or activation probe.
  Bitbucket's current manual check cannot rely on receiving an already-followed redirect. Test zero
  requests at the cross-origin destination for **each enabled provider transport**. An uncovered
  provider remains unavailable.
- CLI-held identity requires a supported `glab auth token --hostname <exact-host>` read through the
  bounded host process port. Compute account + opaque fingerprint from that actual credential and bind
  the dispatched child environment to the same snapshot. If the installed CLI lacks a safe token-read
  method, refuse CLI-held credentials; configured/environment sources still work. Re-read immediately
  before child launch and refuse a changed snapshot. Tests rotate a token within one account and change
  it between lookup and launch; cache bypass alone does not pass.
- Fake glab tests cover args/environment, simultaneous accounts, self-hosted host/port, missing CLI,
  competing remotes and expired login. The production adapter uses v1's real glab identity/auth path,
  not an invented credential command. Add a controlled actual-CLI cross-origin redirect refusal to
  docs/FORGE_LIVE_CHECKS.md; no such live/CLI evidence is claimed on pen-linux where glab is absent.

## WP2-08 — Limits and restart recovery are explicit

- WP2 retains the **1,048,576-byte** frame limit and returns fixed errors for oversized detail. WP4
  raises both ends to 64 MiB with independent writer aggregate/memory reservation before exposing
  full-size detail. GitHub's 8 MiB GraphQL default gets a bounded override when a legal body would
  otherwise be rejected by escaping.
- Owner fixed GitLab raw list at **8,000,000 bytes**, deliberately below v1's 16 MiB path. Exceeding
  it returns typed `payload_too_large` with “This GitLab list is too large to load at once; narrow it
  with filters.” Record in docs/parity/forge.md and add later paged transport to docs/gaps.md. No
  128 MiB frame and no silent truncation.
- Add `payload_too_large` to helper's ErrorCode allowlist, Rust ForgeError and host
  Reason::PayloadTooLarge; preserve the exact actionable message through list UI and MCP. Trace helper
  → Rust → host contract → consumer. Test exactly 8,000,000 bytes accepted and the next byte refused,
  including the consumer-visible result. WP2's private DTO carries it; WP3/WP4 add the public parity
  fixture before exposure.
  Split activation by phase: WP2 directly tests provider raw output at exactly 8,000,000 and +1;
  WP4 tests real helper→Rust→host→MCP propagation; WP5 tests the list UI's actionable message. No WP2
  acceptance calls a list producer/UI that does not yet exist.
- v1 rate-limit state is process memory. Add bounded host-owned, credential-scoped snapshots and
  conservative in-flight identity treatment. Restore a paused account's remaining pause on helper
  restart without affecting another account. Snapshot updates are value-free and capped; an unknown
  update from a dead generation cannot shorten a recorded pause. Test pause/restart and two accounts.
  Test GitHubQuota's primary-quota reserve/background pause separately from SourceControlRateLimit's
  rate-limit-error backoff, across restart and with a second unaffected account. A quota-only pause
  cannot be represented only as an error-backoff test.

## WP2-09 — Verification and disjoint build packets

- **A:** helper.rs supervisor fixes + Rust transport tests.
- **B:** pinned lift/bridges/manifest/alias/build files.
- **C:** helper host adapters and provider registry.
- **D:** credentials.rs and scoped cache/service tests.
- Main integrates protocol, dependency/lockfile and provider adapters after B/C/D's request seam.
- Tests under `apps/forge-helper/test/v1/` and Rust cover GitHub summary/detail/auth/simultaneous
  accounts; fake glab host/port/env; rotation-between-lookup-and-dispatch; disconnect/tombstones;
  fresh-read bypass; cancelled detail/status; subprocess cleanup; crash/restart/rate-limit recovery;
  canaries in credentials/content/stdout/stderr/errors/Debug; and exact/over-limit UTF-8/JSON frames.
- Build the Vite SSR production entry and copy it with declared runtime dependencies to fixed scratch
  with source-tree access unavailable. It loads the real registry, refuses fake and has no unresolved
  aliases. Run helper test/typecheck/build/check:v1, cargo forge/integration, clippy/fmt, lockfile/
  install-script review and repository secret scan. P3-V reviews the exact credential head; lane G
  owns packaged Dev-app smoke.
- Add a controlled **real-driver status + summary + detail** test for each registered provider:
  GitHub, GitLab, Forgejo/Gitea, Bitbucket, Azure DevOps, GitCafe and Cursor Origin. Use its actual
  CLI/HTTP/settings adapter and credential identity with local mocks/fakes; no registry-only success.
  Any provider lacking this proof returns unavailable rather than accepting a read. Include provider-
  specific process flags, host/port, account rotation, malformed responses and capability behavior.
- Against the actual Origin driver and controlled HTTP/process adapters, overlap accounts A and B on
  one PR, rotate a token within one account and cancel one lease. Assert outgoing authentication and
  returned data remain scoped, the other lease continues, and a new lease cannot join canceled work.
  Assert no `origin pr view/list` or unbound `auth status` executes; a 401 causes no token reread/retry.
  Check real status, summary and detail results including `avatarUrl: null`. Failure of these proofs
  leaves Origin unavailable under the per-provider activation rule.
- Before any successful result is returned/cached, recursively compare every string against each
  admitted nonempty credential value. A known value appearing in title/body/URL/author/etc. causes a
  fixed Transport refusal with no content, cache insertion or model-visible output. Test canaries in
  successful title/body/URL individually as well as errors/logs/Debug. No partial redacted success is
  presented as a valid read.

No phase acceptance depends on an unprovided project/repository identity. That remains WP6's separate
`p5p-repository-identity` gate for real review-guide generation.
