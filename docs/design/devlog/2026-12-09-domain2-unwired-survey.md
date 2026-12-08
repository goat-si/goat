# 2026-12-09 Domain 2 unwired survey (goat2-mesh, Pen, goat2-host-forge) and Cycle 1 GitLab MR driver

Lane: `goat2_domain2_mesh_pen_forge_unwired`, base `origin/goat2` @ 6733ec3d23.

## Survey method

- Rust: every `pub fn` in `crates/goat2-mesh`, `crates/goat2-host-forge` and `crates/goat2-host-mesh` (169 with no caller
  outside their own file once tests are excluded), then each candidate traced by hand.
- Go: every exported func under `pen/` (218 with no caller in another file), then the `pen/mobile` set checked against the
  native bridge in `apps/mobile/modules/goat-pen`.
- Contracts: Rust-sent vs Go-handled Pen control ops (`pen/internal/daemon/control.go`, `clientops.go`); forge
  `ClientFrame` variants vs the remote panel routes (`crates/goat2-host-core/src/ws/remote_panel/mod.rs:125-182`,
  `crates/goat2-host-ws/src/ws/remote_panel/stream.rs`).
- Result: the Pen control-op contract matches in both directions, Go CLI flags are all read, and every forge frame
  except `SubscribePullRequestRefreshes` has a remote route.

## Map

| # | path:line | What | Broken layer | Sev | Disposition |
|---|---|---|---|---|---|
| 1 | crates/goat2-host-forge/src/forge/host.rs:223 | Only production `ForgePrDriver` is `gh`; the UI offers "Create MR" on GitLab (apps/web/src/v1/seam/goat2/forge/gitActions.logic.ts:58), and `gh_cli.rs:248` refuses any non-GitHub repository identity | downstream impl missing | P1 | Cycle 1: pre-mutation refusal; MR driver next cycle |
| 2 | apps/forge-helper/src/server.ts:354 | No PR-create op for Azure DevOps, Bitbucket, Forgejo/Gitea (v1: packages/v1/source-control-*/src/server/*Provider.ts) | downstream impl missing | P1 | later cycle |
| 3 | crates/goat2-host-forge/src/forge/git_actions/text_generation.rs:279 | `branch_prompt` (v1 first-turn branch naming) has no caller; worktrees keep `goat/<hex>` (crates/goat2-host-worktree/src/worktree/prepare.rs:193,734) | upstream caller missing | P1 | worktree/host-core lanes |
| 4 | crates/goat2-host-mesh/src/remote_update_dispatch.rs:79 | `DefaultRemoteUpdateExecutor` fail-closed and the only production executor (crates/goat2-host-ports/src/api.rs:517); header remote_update.rs:4 is stale | stub | P1 | cc-05 (C-3c) owns |
| 5 | pen/internal/daemon/revocation.go:712 | `WatchRevocationStream`, `TrackTokenSession` (:452), `CheckTokenRevoked` (:439) have no production caller; ops `revoke_jwt`/`revocation_status` (control.go:480,495) have no sender. The relay enforces revocation itself (pen/internal/relayserver/relayserver.go:774) | upstream caller missing | P2 | defense in depth |
| 6 | pen/internal/daemon/owner_lineage.go:360 | Daemon `Claim/Verify/Transfer/ReleaseOwnerLineage` test-only; `ReconcileView` wired (daemon.go:513,1087) | upstream caller missing | P2 | |
| 7 | pen/mobile/sleep_ingress.go:1380 | Sleep ingress client/queue exposed by the native bridge (apps/mobile/modules/goat-pen/index.ts:253) with no caller in apps/mobile/src and no sender; `/v1/sleep-ingress/` (sleep_ingress.go:1010) is not served in this repo | upstream caller missing | P2 | server may be external |
| 8 | crates/goat2-mesh/src/connect.rs:115 | `DialGate::for_mesh_size` unused (production resizes at crates/goat2-host-mesh/src/pen_links/machines.rs:259) | dead code | P2 | |
| 9 | crates/goat2-host-ws/src/ws/mod.rs:2024 | `SubscribePullRequestRefreshes` has no machine routing, so a remote machine's refresh pulses never reach this window | remote Pen 2 path missing | P2 | ws lane |
| 10 | crates/goat2-host-mesh/src/pen_links/relay.rs:275 | `fleet_machine_telemetry`, `record_connection_path` (:34), `reported_relay_url_for_node` (:180), `relay_counters_for_node` (:189) no caller | dead code | P2 | |
| 11 | crates/goat2-host-forge/src/forge/github_app.rs:228 | `refresh_due`/`refresh_record` wrappers unused; the refresher loop is wired (:442) | dead code | P2 | |
| 12 | crates/goat2-host-forge/src/forge/cli_credentials.rs:391 | `resolve_for_choice`, `isolated_fetch.rs:184 fetch_remote` unused wrappers | dead code | P2 | |

Intentional (not findings): crates/goat2-mesh/src/pen/control.rs:102 (no control socket on OSes other than Unix/Windows),
control.rs:157 (capability negotiation), remote `ChangeThreadWorkspace` refusal (remote_panel/mod.rs:183), GitHub App
writes gated by peer capability (crates/goat2-host-peer/src/remote_settings.rs:327).

## Cycle 1: PR actions on a non-GitHub base stop before commit or push

First plan (a `glab`-backed GitLab driver inside goat2-host-forge) failed A-Gate round 1 (Terra, high): a direct `glab`
run would bypass the forge helper's bound no-redirect GitLab transport (apps/forge-helper/src/drivers/gitlab.ts:340-350)
and GOAT's stored and account-selected GitLab credentials (crates/goat2-host-forge/src/forge/host/state.rs:151-210,
gitlab.ts:268-317); it also needed fork-collision checks, exact project/iid identity and reconciliation of an uncertain
create. That work belongs in a helper `pr.create` op and is the next cycle (map row 1). Its red receipt (base: create
fails "The PR base remote is not a supported GitHub repository URL."; discovery runs `gh pr list` on a GitLab
repository) was kept outside the tree.

What Cycle 1 fixes (P1, partial mutation): on a GitLab, Azure DevOps, Bitbucket, Forgejo/Gitea, GitCafe or Cursor
Origin base remote, "Commit, push & create PR" committed and pushed, then failed at create, because the only
production PR driver is the GitHub CLI (crates/goat2-host-forge/src/forge/host.rs:223).

- `ForgePrDriver::check_ready_for_base(cwd, base_remote)` (default: `check_ready`), called at the pre-mutation point
  with the resolved base remote (crates/goat2-host-forge/src/forge/git_actions.rs, the `check_ready` call before any
  commit).
- `GhCliPrDriver` refuses when the base remote's fetch URL is recognized as another forge by
  `recognize_remote_url` (the rule the git actions menu uses; GitHub and unrecognized hosts, such as GitHub Enterprise
  on a custom domain, keep the gh path). The message names the forge and says nothing was committed or pushed.
- `ForgeHostConfig.gh_program` (default `gh`) lets the test drive the host's default driver with a fake `gh`.

Red first: `forge::host::pr_base_provider_tests::pr_action_on_a_non_github_base_stops_before_commit_or_push` failed on
base with `mutated: true` (commit and push happened) for a GitLab origin; the GitHub/unrecognized control passed.

Residual: a self-hosted Gitea/GitLab on a host without a `gitea`/`forgejo`/`gitlab` label is "unknown" and keeps the
old behavior; GitLab merge requests themselves are the next cycle.
