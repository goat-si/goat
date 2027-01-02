# Open a pull request through GOAT

Status: shipped 2026-12-15 (#6047). "Proof and rollout" is the plan it was built from.

An agent with a pushed branch calls `pull_request.create` on the host that owns its
thread. The host supplies forge authentication. No connector, credential argument,
push, checkout change, stack operation or remote-machine routing is involved.

## Contract

Add `goat_pull_request_create` as a thread write with a required key, approval
and reconciliation through `pull_request.list`. The Rust input and result in
`goat2-contracts` own the generated JSON Schema and TypeScript. The catalog in
`goat2-host-mcp-catalog/src/catalog/pull_request.json` lists the input. The MCP
router decodes it strictly and marks returned forge text untrusted. Older hosts
omit the tool and its instruction. No persisted format changes are required.

| Argument | Rule |
|---|---|
| title | Required, nonblank, single line, at most 256 characters |
| clientRequestId | Required nonblank string, at most 256 characters |
| body | Optional, up to 65,536 characters, defaults to empty |
| threadId | Optional, defaults to the caller |
| head, base | Optional short branch names up to 255 characters, validated as branches |
| expectedHeadSha | Optional 40 hex digits, compared case insensitively to the live pushed head |
| draft, link | Optional booleans, default false and true respectively |

Return `{threadId, pullRequest, url, linked, linkError?}` with the actual summary.
The create approval covers the requested link. Extract the fenced, watch-locked
dual-store write and card refresh from `extra_dispatch/pr_links.rs`. Never rediscover
by branch. If either store or the post-create fence fails, return success with
`linked: false` and a fixed `linkError`. A partial link can exist. Repair with
`pull_request.link` by URL only. An intentional opt-out omits the error.

## Admission and receipts

1. In host-ports and host-mcp register the gated write, route and validate it like
   action. Before key lookup verify shape, live caller, Plan refusal, target via
   `resolve_thread_target`, and runtime ceiling. Do not consult the mutable checkout
   on replay. Keep the same outside-client restrictions as action.
2. Use `call_pipeline.rs`'s single-flight reservation and durable key
   (caller thread, path, clientRequestId) with canonical argument digest. Identical
   completed calls replay the stored answer within normal retention. Map changed
   arguments to `invalid_request` for this path. On a running row after a crash,
   ambiguous POST, or lost reply, keep the key unknown and direct callers to
   `pull_request.list` with scope search and the repository. Inspect the forge if
   unconfirmed. Never blindly resend with a new key.
3. Only on a miss, resolve the target checkout and enforce `enforce_extra_write_policy`
   in `extra_dispatch/pr_create.rs` before forge I/O. Release this path's reservation
   on NeedsHuman so an approved retry can proceed. This avoids a second receipt
   lookup and a second approval on replay. Scope a non-session grant by SHA-256
   over the complete typed request, target thread, canonical head and base repository
   identities and branches. Show both repositories, head → base, title, draft/ready
   and link choice. Never show URLs with credentials or provider diagnostics.
   Preserve full-access defaults, code-cell policy, and recheck liveness, target
   and approval before POST. Never hold the run fence across network waits.

## Forge boundary

Use the injected `ForgeHostConfig.pr_driver` behind ForgeHost. Resolve locally from
the thread workspace only. Require a worktree, a symbolic HEAD when head is omitted,
the primary base remote and its tracking HEAD when base is omitted (ask for base
if unavailable). Derive head from the existing push destination rules. Reject equal
names, invalid refs, ambiguous or unsafe URLs and cross-host pairs. No caller-supplied
remote URLs or fork switches. Bind both expected repository identities in
`CreatePrInput` so the driver fails closed on config drift.

Extend `ForgePrDriver` with fail-closed live ref reads. Use the existing authenticated
driver for readiness, exact `find_open_pr_for_base`, live ref verification and one
`create_pr`. The production GhCliPrDriver supports GitHub and Enterprise, rejects
recognized unsupported providers and uses a pinned REST POST with stdin and verified
response identity. Same-repository heads use the bare branch, forks use the owner
selector. Other adapters can implement this seam. Do not assume a provider with
read support can create. Check both remote branches and compare the optional SHA
immediately before mutation. GitHub does not support an atomic SHA condition on
PR creation. A push can still race the POST. A post-write ambiguity must never
become a retryable refusal.

Map missing head to `branch_not_pushed` with push guidance, missing base to
`base_not_found`, SHA drift to conflict / `stale_head`, and an existing pair to
`already_exists` with number and URL. On a duplicate race, reread the pair.
Distinguish authentication, forbidden, throttling, unavailable network and invalid
checkout using fixed messages and `forge_error_to_surface`. A transient read
can be retried safely. Never forward raw git errors, stderr, remote URLs or secrets.

## Proof and rollout

Start with failing offline tests for catalog, routing, instructions, keyed retry,
duplicate, invalid and detached checkout, refs, approval, stale head, error mapping
and failed linking. Inject a fake driver with local disposable Git metadata and
no network. Audit generic activity and approval renderers on web, desktop and
mobile. Shorten the existing conditional instructions to fit 15,129 prompt bytes
and 91,495 host-core lines. Run contract generation, affected Rust suites, Clippy,
format, layers, typecheck, lint, i18n, ratchets and discipline. Require independent
design approval before implementation and both exact-head reviews before PR
delivery. Roll back by removing the additive entry and routing together. Existing
PRs, links and receipts survive and no rollback closes a PR.

### Receipt and SHA edge cases

A lost reply after durable completion replays success. A failed release can leave
a running row and must fail closed as unknown on replay. Only confirmed pre-write
refusals are eligible for release. Pass the observed SHA to the driver even when
the caller omitted the guard. Before returning success the GitHub adapter must
match the POST response head SHA to that observation as well as checking the
repository pair, branch names and URL. Missing or changed SHA after POST is
non-retryable unknown with reconciliation guidance.

### Account binding (D-1 revision)

A repository pin alone does not bind an account. Resolve the host's credential
source for the exact base host and repository using ForgeHost's existing selection
(including stored, App and CLI sources). After local policy admission, take one
verified snapshot. Require a supported provider, matching origin and usable
credential. Use a request-scoped driver bound to this snapshot for all remote
reads and the POST, including when the login would otherwise be implicit.
Never reselect an ambient CLI login or send the snapshot to another host. Resolve
the source again and compare fresh identity immediately before dispatch, respecting
the credential fence. On switch, revocation or unavailable credentials refuse
without POST. A switch after the comparison cannot redirect the pinned operation.
The approval is for this host's selected account at execution, with no credentials
or identifiers in the receipt. State on fork cards that maintainers may edit
the branch, preserving GOAT 1 behavior. An injected fake driver may supply its
own isolated authority. Cover switched, missing and wrong-host credentials with
offline tests asserting zero writes as well as a successful pinned request.
