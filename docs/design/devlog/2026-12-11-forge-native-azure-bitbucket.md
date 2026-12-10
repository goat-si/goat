# Forge-to-Rust Track B Step 4: native Azure DevOps and Bitbucket providers (2026-12-11)

Branch `goat/3433d783` from `origin/goat2` @ `e47d2d89f2` (includes #5131's native seam). Class C3/C4:
new provider backends behind `GOAT2_FORGE_NATIVE` (`azure-devops`, `bitbucket`, or `all`); the helper
stays the default and nothing changes unless a person selects these providers.

## What the helper serves for these providers (research)

The host reaches Azure DevOps and Bitbucket only through helper RPCs (`helper/scoped.rs`,
`helper_pr_reads.rs`); the helper answers them through `apps/forge-helper/src/drivers/azure-devops*.ts`
and `bitbucket*.ts`, which run the pinned v1 `PullRequestProvider`s, then `server.ts` checks and frames
the answer. Per RPC:

| RPC | Azure DevOps (helper) | Bitbucket (helper) |
|---|---|---|
| `pr.get`, `pr.detail` | REST, v1 `getChangeRequestSummary`/`getChangeRequest` (policy evaluations as checks) | v1 API (statuses as checks) |
| `pr.list` | REST, offset paging with the inclusive cursor | unavailable (no `listPullRequests`) |
| `pr.timeline`, `pr.diff`, `pr.diff_file_contents` | threads, iterations, changes, items and the blobs zip | comments, commits, diff/diffstat, source reads |
| `pr.checkout_info` | unavailable | `checkout_unsupported` |
| `forge.providers` | all 7 providers; own entry from the credential (no network) | all 7; own entry from `/2.0/user` |
| `pr.capabilities`, `pr.routing_identity`, `pr.merge_hold` | connectionData viewer + PR read | v1 provider (repository permission, viewer) |
| `pr.run_action`, `pr.update`, `pr.comment`, `pr.submit_review` | direct REST writes, head-bound | direct REST writes |
| `pr.update_comment`, `pr.reply_thread`, `pr.set_thread_resolution`, `pr.request_reviewers`, `pr.reviewer_candidates` | unavailable | yes |
| `pr.activity`, `pr.search`, `repository.parent`, `issue.*`, viewed files, check logs, workflow runs, deployments, `quota.spend`, labels, assignees, milestones, reactions | unavailable | unavailable |

The v1 `SourceControlProvider` operations (create a pull request or repository, clone URLs, the change
request template, default branch, checkout) and Azure work items are not reachable from GOAT 2: no helper
RPC and no host seam calls them, so a native backend has nothing to replace there.

## Design

- `native/providers/v1_wire/` (this lane's shared layer, registered with one line in `providers.rs`):
  `WireProvider` answers one helper RPC (method and params exactly as `HelperBackend` builds them,
  without the `credential` object) with the helper adapter's JSON. `WireBackend` implements
  `ScopedForgeBackend`: it builds those params, applies the helper server's rules (mutation outcome rule:
  any failure after a mutation is invoked becomes Transport except `write_precondition`; diff file
  framing and its private `goat2-diff-v1:` cursor; list frame trimming; review hunk budget; credential
  echo check; GitHub-only write methods refused as unavailable) and decodes with the host's own
  validators (`validate_summary`, `validate_detail`, `validate_providers`, the PR-read decode).
- `azure_devops.rs` + `azure_devops/`, `bitbucket.rs` + `bitbucket/`: the provider ports, HTTP only
  through `ForgeHttpClient`, files under 750 lines, no production `unwrap`/`expect`.
- Parity: a Node recorder drives the real helper (`apps/forge-helper` over its stdio protocol, v1 driver)
  against a scripted loopback upstream and writes `tests/fixtures/forge-contract/{azure-devops,bitbucket}/`
  fixtures (helper answer + every upstream exchange). Rust replays each through `WireBackend::rpc`
  (`v1_wire/replay_support.rs`); `syncedAt` stamps are normalized to `{{syncedAt}}`.
- Known difference: `serde_json` maps are sorted here, so the page digest inside a native diff frame
  cursor differs from the helper's; cursors are opaque and only ever handed back to the backend that issued
  them.

## Delegation

Codex `gpt-6.1-terra` (high) workers in their own worktrees: Azure DevOps port, Bitbucket port, and the
differential recorder + fixtures (+ exact `markdownTextLines` and the `forge.providers` list). Then one
`gpt-6.1-terra` (high) review round.

## Review

Two `gpt-6.1-terra` (high) rounds on `origin/goat2...HEAD`, read only.

- Round 1: P1 the dispatch fence was checked once before the provider ran, not before each upstream
  request; P1 the 30 s call budget answered a timed-out mutation as `Timeout` where the helper answers
  `result_unknown` (host `Transport`); P2 v1 follows same-origin GET redirects (renamed repository) and
  native refused them. Fixed in `4749ef31ce` and `08afa2101a`: `Admitted::before_send` runs the fence
  right before every `ForgeHttpClient::send` (Azure attempt loop, Bitbucket API and direct writes,
  every redirect hop) and remembers whether a mutating request left, so `Invalidated` survives the
  mutation outcome rule only while nothing was written; a mutation past the budget is `Transport`;
  `ForgeRequest::manual_redirects` (reads only, `ForgeHttpError` stays string-free) lets Bitbucket follow
  up to v1's three hops to the API origin. Each regression failed with its fix removed: the two fence
  and timeout tests in `v1_wire/backend_tests.rs`, the loopback-socket test in `bitbucket/tests.rs`
  (the PUT never reaches the server) and the two new helper-recorded redirect fixtures.
- Round 2: timeout and redirects confirmed. Open (P1 by the reviewer): the fence is checked before the
  request is handed to reqwest, which may still wait for DNS, connect, TLS or a pooled connection before
  the first byte leaves. This is the same boundary the merged native GitLab provider uses
  (`gitlab/api.rs` `with_fence`) and the helper path has (the host fences the frame write; the helper
  then fetches). Closing it needs a fence hook inside the shared `ForgeHttpClient` connector, which every
  native provider uses. Owner decision (2026-12-11, option a): #5167 keeps this boundary, and the
  connector-level fence lands for all seven native providers in Forge Track B Step 6.

## Known differences from the helper

- Native diff frame cursors carry a page digest over sorted keys; cursors are opaque and only return to
  the backend that issued them.
- The helper's Azure `pr.diff_file_contents` answer fails its own response check (an extra `binary`
  key); native answers the contents (`azure-devops/pr-diff-file-contents.json` records the difference).
- v1 re-sent a Bitbucket write answered 307/308; native reports it as an unknown outcome (`Transport`).

## Verification (head `3db6b49014`, merged with `origin/goat2` @ `ace78a28f2`)

- `scripts/disk-preflight.sh`: ok, 806 GB free.
- `cargo fmt --check`: ok. `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: ok.
- `cargo test -p goat2-host-forge`: 644 passed, 0 failed, 1 ignored (on `3fb239e11b`; `3db6b49014`
  changes a comment and a doc only, `v1_wire::backend_tests` rerun: 13 passed).
- `cargo check -p goat2-host -p goat2-host-core --all-targets`: ok.
- `pnpm check:ratchets`: ok. `pnpm check:parity`: 0 findings. `node scripts/check-discipline.ts
  origin/goat2 HEAD`: 0 findings.
- Replay: 44 Azure DevOps and 38 Bitbucket helper-recorded fixtures, 4 `v1-wire` fixtures, the 400-case
  Azure jsdiff corpus and the 432-case `markdownTextLines` corpus all pass natively.
- NOT RUN: a live Azure DevOps or Bitbucket account (all upstreams are loopback recordings); the
  cross-platform full CI (`scripts/ci-full.sh`, dispatched by the coordinator per wave).
