# Forge: Azure DevOps pull requests (lane L3)

> Retired: since Forge Track B Step 6B (2026-12-11) the Node forge helper (`apps/forge-helper`) and the `packages/v1/source-control-*` packages this page refers to are gone; every forge provider runs natively in `crates/goat2-host-forge/src/forge/native/`. Their paths below resolve at `82fda87602`.

Status: plan approved after two terra xhigh rounds (R2 P1 closed by lane F's agreement below), 2026-12-07. Base: origin/goat2 ddb7dce3885. Owner target: T3 Code / Orca level or better.

## Problem

The forge helper builds the pinned v1 Azure DevOps driver but answers every read with `unavailable`
(apps/forge-helper/src/drivers/azure-devops.ts:10,19 at base). The v1 driver (a GOAT 1 copy of T3 Code's
`packages/source-control-azure-devops`) reads through `az` and its ambient login, so nothing ties a read to
the credential snapshot the host admitted for that call, and `az` follows its own redirects. The benchmark row
"Azure DevOps reads" (docs/design/forge-benchmark.md) records the gap.

Sources ported (owner rule 2026-12-07, MIT, attribution in docs/PROVENANCE.md):

- T3 Code @ 1516df5c74da (github.com/pingdotgg/t3code, Copyright (c) 2026 T3 Tools Inc.):
  `packages/source-control-azure-devops/src/server/AzureDevOpsPullRequestCli.ts` (service contract :143-260,
  REST routes behind `az devops invoke` :340-420, list paging :400-480, policy paging :560-600, items/blobs
  :640-760). Its decoders and provider are already in the repo through the pinned v1 copy.
- Orca @ 1ff2ea4ccf43 (github.com/stablyai/orca, Copyright (c) 2026 Lovecast Inc.):
  `src/main/azure-devops/azure-devops-api-request.ts` (REST request, Basic/Bearer header, API version
  negotiation 7.1 -> 6.1 -> 5.1 and `-preview`), `repository-ref.ts` (remote -> organization, project,
  repository, API base URL), `client.ts` (`_apis/connectionData` identity, PR reads).

## Design

### 1. Repository identity

A PR key is `{host, repository, number}`. For Azure the repository keeps v1's spelling
(packages/v1/source-control-azure-devops/src/shared/definition.ts:35-60): the web path up to and
including `_git/<repo>`, lowercase, with a trailing `.git` kept (v1 keeps it in Azure names, definition.ts:35-45; the
host's `parse_origin` strips `.git` for other forges and must not for Azure).

| Remote | host | repository |
|---|---|---|
| https://dev.azure.com/org/proj/_git/repo, git@ssh.dev.azure.com:v3/org/proj/repo | dev.azure.com | org/proj/_git/repo |
| https://org.visualstudio.com/proj/_git/repo (also DefaultCollection/), org@vs-ssh.visualstudio.com:v3/org/proj/repo | org.visualstudio.com | proj/_git/repo |
| https://ado.example.com/tfs/Coll/proj/_git/repo (Azure DevOps Server) | ado.example.com | tfs/coll/proj/_git/repo |

The helper turns `https://<host>/<repository>` into Orca's `AzureDevOpsRepoRef` (organization, project,
repository, API base `<origin>/<prefix>/<project>`). The host's `parse_origin` (host.rs:264) gains the same
Azure branch so the repository PR list works for Azure remotes; the helper's list validation
(validation.ts:191) accepts an Azure-shaped repository (`.../_git/<name>`, 3 to 6 segments) besides
`owner/name`.

### 2. Credentials (host, Rust): `crates/goat2-host-forge/src/forge/azure_credentials.rs`

A `CredentialSource` for Azure DevOps Services hosts only: `dev.azure.com` and `<org>.visualstudio.com`.
An Azure DevOps Server host gets no CLI/env source; it needs a stored credential (the existing store, lane F's
step 1; a Settings action to save one is lane F's item 6). Entry point for lane F, who wires it after the stored
credential in `resolve_credential_source_typed`:

```rust
pub fn source(self: &Arc<AzureCredentials>, host: &str, repository: Option<&str>) -> Option<Arc<dyn CredentialSource>>
```

`None` when the host is not an Azure DevOps Services host or the organization cannot be named
(`dev.azure.com` needs the first repository segment; `<org>.visualstudio.com` names it in the host).

Wiring (plan review R1 P1): `resolve_credential_source_typed(host)` (host.rs:1036) knows only the host, so a
`dev.azure.com` source could never be built. Every Azure call site already holds the repository:
`pull_request_list` (host.rs:2525-2551), PR reads and writes (`PullRequestRef`), PR surfaces. The resolver
gains `repository: Option<&str>` and, for Azure hosts only, asks this source after the stored credential.
Agreed with lane F (2026-12-07, plan review R2 P1): the wiring is required for this lane's READY and ships as
a separate commit on this branch, rebased after lane F's GitLab slice (goat2_forge_glab_login) lands, reviewed by
lane F with the PR. Conditions: `resolve_credential_source_typed(host, repository)` asks this source right after
the stored credential and only for Azure hosts; non-Azure paths ignore `repository` and the existing steps keep
their order; the organization is validated before any request (host-label characters, no `..`, no slash) and a
repository whose organization disagrees with an `<org>.visualstudio.com` host is refused; Azure failures stay
typed through `SourceFailure` so `pull_request_list` maps them like the gh problems; a `ForgeHost` test (fake
az with its own PATH and a scratch `AZURE_CONFIG_DIR`, fake identity probe, fake helper) reads an Azure PR end to
end. A deadline test waits for the fake az to prove it started before arming the deadline (AGENTS.md).
Every `snapshot()` reads again (credentials.rs:277 contract). Order, as `az devops` itself resolves it:

1. `AZURE_DEVOPS_EXT_PAT` from the host environment (az devops' own variable). It goes only to
   `dev.azure.com` and `*.visualstudio.com`, never to a server host or any other origin.
2. `az account get-access-token --resource 499b84ac-1321-427f-aa17-267ca6975798 --query accessToken
   --output tsv` (the Azure DevOps resource id): the user's `az login` token. az runs like gh in
   cli_credentials.rs: absolute path from PATH then install folders, allowlisted environment without token
   variables, CREATE_NO_WINDOW on Windows, process group kill and a bounded reap on timeout (10 s), output cap.
   The token is read from stdout, never placed in argv.
   Windows (plan review R1 P2): `az` is `az.cmd`, a batch wrapper that cmd.exe would run with its own
   children. As v1/T3 do (azureCliLauncher.ts:20-45), the launcher's install is resolved to its bundled
   interpreter (`<install>\python.exe -IBm azure.cli`, only when `Lib\site-packages\azure\cli` exists beside
   it) and that one process is spawned directly, so killing the child ends the read. A launcher without that
   layout counts as "az missing" (fail closed), never a cmd.exe spawn.

Identity, fail closed: `GET <org URL>/_apis/connectionData` on the snapshot's own origin with the token
(Basic `:PAT` or Bearer for the az token), redirects refused, 10 s, 64 KiB body cap. Accepted only on 200 JSON
whose `authenticatedUser.id` is a GUID and whose descriptor is not the anonymous/public identity. Account =
`authenticatedUser.properties.Account.$value` (the sign-in name), else `providerDisplayName`, else the id.
Azure answers an unusable PAT with 203 + HTML or a 302 to sign-in: both are "rejected". The account is
remembered per hash of origin, organization and token (64 entries), like the gh account cache.
Snapshot: `CredentialSnapshot::external` with provider `azure-devops`, origin `https://<host>`.

Messages name the host and the command (`az login`, `az extension add --name azure-devops` is not needed for
REST), never a value. The HTTP probe is a trait so tests use a fake; production uses reqwest (already a
workspace dependency, rustls, no default features). The az spawn reuses `run()` from cli_credentials.rs
(made `pub(super)`, no behavior change).

### 3. Transport (helper): `apps/forge-helper/src/drivers/azure-devops-rest.ts`

Port of Orca's `azure-devops-api-request.ts` with these changes: the value comes only from the request's
snapshot (no environment, no `ORCA_*` variables); scheme by token shape (JWT -> `Bearer`, otherwise
`Basic base64(":" + PAT)`); every URL must stay on the snapshot origin and be one of two route families: below the repository's
project API base (`<origin>/<prefix>/<project>/_apis/...`), or exactly `<org URL>/_apis/connectionData` (plan
review R1 P1); `redirect: "manual"` and any 3xx or 203 is `unauthenticated`; each route states the response
type it accepts (`application/json` for every read except the blob batch, `application/zip` there) and an
answer of another type (Azure's HTML sign-in page) is `unauthenticated`; 401 -> unauthenticated,
403 -> forbidden, 404 -> not found, 429 / 503 with Retry-After -> rate limited; bodies bounded (8 MiB JSON,
64 MiB blob archive); the request signal aborts the fetch; API version negotiation is kept per origin.
Tests inject a fake `fetch`.

### 4. Reads: REST implementation of T3's `AzureDevOpsPullRequestCli` service

`apps/forge-helper/src/drivers/azure-devops-pr-rest.ts` implements the same service contract T3's
`az`-based class does (pinned v1 copy, AzureDevOpsPullRequestCli.ts:143-260), so the pinned decoders
(azureDevOpsPullRequestJson.ts) and provider (AzureDevOpsPullRequestProvider.ts: summary, detail, checks,
activity, diff, file contents) run unchanged. Routes (all repository-scoped, so a PR id from another repository
in the organization is never read):

| Service method | REST call (api base = `<origin>/<prefix>/<project>`) |
|---|---|
| getViewer | `<org>/_apis/connectionData` -> sign-in name (v1 matches logins by uniqueName) |
| listPullRequests | `_apis/git/repositories/<repo>/pullrequests?searchCriteria.status=&searchCriteria.creatorId|reviewerId=<viewer id>&$top=&$skip=` |
| getPullRequest | `_apis/git/repositories/<repo>/pullrequests/<n>` |
| listPolicyChecks | `_apis/policy/evaluations?artifactId=vstfs:///CodeReview/CodeReviewId/<projectId>/<n>&$top=100&$skip=` |
| listThreads, listLabels, listIterations | `.../pullRequests/<n>/threads|labels|iterations` |
| listIterationChanges | `.../pullRequests/<n>/iterations/<id>/changes?$top=2000&$skip=` |
| readItemContent | `.../items?path=&versionDescriptor.versionType=commit&versionDescriptor.version=&includeContent=true&includeContentMetadata=true&$format=json` |
| readBlobs | `POST .../blobs` with the id list, `Accept: application/zip`, read with the pinned `readBlobZip` |
| writes | `unsupported` in this slice |

The adapter (`drivers/azure-devops.ts`) checks every request like the Forgejo/Bitbucket adapters: provider
`azure-devops`, snapshot origin == key host, repository parses to an Azure ref, link in the answer points at
the same PR. Provider caches (locations, iterations, change lists) are per credential: one provider instance per
`(origin, account, sourceFingerprint, credentialId, generation)`, at most 8, least recently used dropped.
Errors map to fixed ForgeError codes; no provider text crosses the wire. `status()` reports authenticated and
the account through connectionData when a snapshot is given.

Capability gate: the adapter exposes `getPullRequest`, `getPullRequestDetail` (with policy checks),
`listPullRequests`, `getPullRequestTimeline`, `getPullRequestDiff`, `getPullRequestDiffFileContents`;
`writePullRequest` and checkout stay absent until slice 2, so the host reports them unavailable.

### 5. Writes (slice 2, branch goat2_forge_azure_devops_writes)

`writePullRequest` in the Azure adapter, on the same snapshot-bound transport (PATCH/POST/PUT, redirects never
followed, no API version retry for a mutation, no retry at all). The host's write path (pr_writes.rs) reads
`pr.capabilities`, the detail (head), `pr.merge_hold` and checks the head before it dispatches.

| Method | Azure REST (repository-scoped) |
|---|---|
| pr.capabilities | static: comment, verdicts comment / approve / request-changes, actions merge, close, reopen, ready, draft; merge methods merge, squash, both head-bound (`expectedHeadMergeMethods`); title/body edit. Azure states no per-user permission cheaply (T3 note), so the forge's 403 is the final word. |
| pr.routing_identity | connectionData: account id and sign-in name |
| pr.merge_hold | pinned provider detail + v1 hold rule (runProviderWrite) |
| pr.comment | `POST .../pullRequests/<n>/threads` one comment, status active |
| pr.submit_review | either a body (verdict comment: one thread) or a vote (`PUT .../reviewers/<viewer id>` 10 approve, -5 wait for author = Azure's request-changes), never both: Azure has no single call for both, and a refused second write would leave half a review (writes review R1 P1); inline comments refused; `expectedHeadSha` must be the full commit and equal both the latest iteration head and `lastMergeSourceCommit` right before the write |
| pr.run_action merge | needs the full `headSha` and merge/squash; the PR must be active and both the latest iteration head and `lastMergeSourceCommit` must equal `headSha` (a prefix or a lagging field could name a later push, writes review R1 P1), then `PATCH {status: completed, lastMergeSourceCommit: {commitId: headSha}, completionOptions: {mergeStrategy: noFastForward or squash}}`, Azure's own guard against a moved source. Residual: a push in the milliseconds between the check and the PATCH is left to Azure's guard; a vote has no commit guard on Azure. |
| pr.run_action close / reopen / ready / draft | `PATCH` status abandoned / active, isDraft false / true |
| pr.update | `PATCH {title, description}` |
| anything else | `unavailable` before any request |

## Not in this lane

PR discovery for a branch (the host's branch discovery runs `gh`, host.rs:3363), PR checkout refs, Azure
DevOps Server env/CLI login, a Settings token UI, `az devops login` keyring PATs (az does not expose them).

## Verification plan

- Helper: `node --test` with a fake fetch: auth header per token shape, origin and path binding, redirect /
  203 / HTML refusal, 401/403/404/429 mapping, list paging and involvement, policy checks, threads, iterations,
  diff through the pinned provider, per-credential cache isolation, adapter refusals (wrong provider, wrong
  host, bad repository, PR link from another repository). `pnpm --filter @goat2/forge-helper typecheck`.
- Rust: `cargo test -p goat2-host-forge azure` with a fake az (own PATH) and a fake connectionData probe: env PAT
  only for Services hosts, az token path, rejected/anonymous/redirect identity, timeout kill, no token in
  Debug or messages; `parse_origin` Azure cases.
- Never a real forge in tests.
