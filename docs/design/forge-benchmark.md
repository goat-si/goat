# Forge benchmark: GOAT 2 vs T3 Code, Orca and GOAT 1 (lane F)

> Snapshot of 2026-12-07; its gaps are not the current ones. gh account choice (#4224), glab login (#4200), failed job logs
> (#4188) and the lanes named below landed after the pins. The Node forge helper in its paths was retired on 2026-12-11; they
> resolve at `82fda87602`.

Status: 2026-12-07. Bar set by the owner: GOAT 2's forge at T3 Code level or above.

Pins: GOAT 2 origin/goat2 48779df28aa (later rows updated for #4148, landed 0bcc5bdc38e); T3 Code 1516df5c74d (github.com/pingdotgg/t3code);
Orca 1ff2ea4ccf4 (local research checkout); GOAT 1 origin/dev 98ff572b9c2. Source reads by two terra
research tasks plus the lane; nothing here is a runtime certification unless marked RUN. OBSERVED = read in
source; INFERRED = assessment. "Missing" means no end-to-end path was found in the inspected host, helper,
ports and web code.

## Feature table

| Area | Feature | T3 Code / Orca / GOAT 1 (path:line) | GOAT 2 (path:line) | Gap | Effort |
|---|---|---|---|---|---|
| Auth | Use the existing gh login / GH_TOKEN | T3 gh auth status per host and account, packages/source-control-github/src/server/gitHubAuthStatus.ts:36,73; GOAT 1 GitHubCredentials.ts:123-241 | Missing at 48779df28aa: only the never-filled store. Landed in #4148 (0bcc5bdc38e, forge/cli_credentials.rs), RUN end to end on macOS | closed | - |
| Auth | Several accounts on one host | Orca gh-account-token.ts:94,104,117 (user+host bound token); T3 gitHubAuthStatus.ts:82 (active account per host) | This branch adds a per-host Settings picker and verifies selected gh identity before use; stored credentials and environment tokens retain priority. | pending integration review | M |
| Auth | GitHub App device sign-in + refresh | T3 GitHubAppSignIn.ts:104,195,305,375 | Lane L2 (docs/design/forge-github-app.md): host device flow, sealed refresh token, background refresh, Settings card; needs a configured GitHub App client ID | closed by L2 | L |
| Auth | GitLab CLI login (glab) | Orca hosted-review-creation-provider.ts:19-114 | glab login wired for gitlab.com and GITLAB_HOST through the helper's verified source (this branch); env tokens via the Settings token slice | small | S |
| Auth | Save a token in Settings | GOAT 1 GitHubSourceControlProvider.ts:269 ("token saved in Settings overrides GH_TOKEN and the gh login") | Store exists (credentials.rs:399 create) with no UI or host method | small | M |
| Discovery | PR for branch / thread | T3 ThreadPullRequestsPanel.tsx:18,123; GOAT 1 GitHubPullRequestProvider.ts:505 | host.rs:1291,1328 branch discovery with recheck, 60 s single-flight cache host.rs:298 | none | - |
| List | Repository list, filters, cursor | T3 GitHubPullRequestApi.ts:929 (draft/author qualifiers) | helper protocol.ts:150,156 (scope, state, involvement, cursor) | none | - |
| List | Search across repositories | T3 GitHubPullRequestProvider.ts:291,455; GOAT 1 GitHubPullRequestProvider.ts:431,468 | Lane L5 (branch goat2_forge_cross_repo_search): helper pr.search (drivers/github-search.ts), host read with 30 s credential-scoped cache, MCP pull_request.list scope search, PR screen All of GitHub scope; design forge-cross-repo-search.md | closed by L5 | M |
| Detail | Body, commits, files, timeline | T3 pullRequestReads.graphql:79 | helper server.ts:347,374; timeline with commits and review threads pr-reads.ts:24 | none | - |
| CI | Check status in panel and watch | T3 GitHubPullRequestProvider.ts:347 | pr_watch.rs:110; helper drivers/github.ts:330,343 | none | - |
| CI | Failed job log excerpt in the panel | T3 GitHubPullRequestApi.ts:3018,3074 (actions/jobs/{id}/logs); Orca check-job-log-tails.ts:15,69,94 (bounded tails) | Implementation in progress on this branch: helper, host, and panel wired; validation ongoing (see 2026-12-07-forge-check-logs devlog) | pending verification | M |
| CI | Rerun failed checks | T3 GitHubPullRequestApi.ts:3101,3133; Orca rerun-pr-checks.ts:20,79,103 (failed-only, partial results) | Missing at 48779df28aa; this branch adds rerun-failed-checks (apps/forge-helper/src/drivers/github-rerun.ts, PR panel button) | closed by this PR | M |
| Review | Submit, inline comments, reply, resolve, reactions | T3 GitHubPullRequestProvider.ts:52; GitHubPullRequestApi.ts:806 | pr-writes.ts:29,125-128; drivers/github.ts:215-219 | none | - |
| Review | Outdated thread labels | GOAT 1 apps/web/src/components/pullRequest/PullRequestReviewAnnotation.tsx:265 | Not verified | candidate | S |
| Diff | Viewer, viewed files | T3 usePullRequestFilesViewed.ts:14 | Lazy Code tab, review bound to head V1PullRequestDetailSurface.tsx:55,235; viewed-file persistence not verified | candidate | M |
| Create | Generated title/body, draft, base | T3 apps/server/src/git/GitManager.ts:735,3029,3131 | git_actions.rs:1582,1701,1748 | none | - |
| Merge | Methods, auto-merge | T3 GitHubPullRequestProvider.ts:102 | pr-writes.ts:117 merge and auto-merge actions | none | - |
| Merge | Merge queue removal wake | T3 apps/server/src/orchestration-v2/pullRequestWatch.ts:269-284,453-458 | GitHub removal event carried in detail and persisted by pr_watch | implemented | S |
| Worktree | Check out a PR locally or into a worktree | T3 PullRequestDetailActions.tsx:93,133 | pr_checkout.rs:136,750,845 | none | - |
| Worktree | PR worktree on a remote machine | Orca start-points/pr-start-point.ts:1 | Lane L6: the owning machine prepares the worktree when it advertises ui_remote_panels.pr_worktree/1 (remote_panel/mod.rs execute_peer_panel_frame; UI gate useMachinePrWorktree.ts); RUN in two-host tests, see forge-remote-pr-worktree.md | closed (L6) | - |
| Git | Push, pull, publish | T3 GitManager.ts:3223 | git_actions.rs:763; publish host.rs:1727-1838 | none | - |
| Providers | GitLab, Bitbucket, Forgejo, GitCafe | Orca forge-provider.ts:75-266 | helper drivers/registry.ts:7,82 | none | - |
| Providers | Azure DevOps reads | T3 AzureDevOpsPullRequestCli.ts:150,232,596; Orca forge-provider.ts:227 | Lane L3 (goat2_forge_azure_devops): credential-bound REST reads (list, summary, detail with policy checks, timeline, diff) in drivers/azure-devops*.ts; az login / AZURE_DEVOPS_EXT_PAT source forge/azure_credentials.rs; writes next | closed (reads) | L |
| Providers | Gitea reads | Orca forge-provider.ts:266 | Missing at 48779df28aa. Lane L4 (goat2_forge_gitea): branch discovery, pr.list and tea / GITEA_TOKEN login for Gitea and Forgejo (forge-gitea.md); detail, checks and writes were already in the v1 Forgejo driver | closed by L4 | - |
| Platforms | Stopped WSL distro guard | Orca pr-start-point-wsl-gate.ts:10,20,25 | Not found | candidate | M |
| Performance | Rate limits, caching | T3 GitHubRequestPolicy.ts:458; Orca gh-account-token.ts:117 | Credential-scoped quota drivers/github.ts:150,168; polls host.rs:61 | none | - |

## Order of work in this lane

Each item is one PR; UI slices carry screenshots through the pr-assets branch.

1. PR #4148: use the existing gh / GH_TOKEN login (landed 0bcc5bdc38e).
2. Re-run failed checks for GitHub (this PR): a PR panel button, two clicks, write-permission gated, bound to
   the head shown, partial results reported as unknown, never retried.
3. Failed job log excerpt in the PR panel (new read: helper RPC, host method, panel). Both T3 Code and Orca
   have it; GOAT 2 only links out.
4. GitLab CLI login: construct GitLabCliCredentialSource for GitLab hosts in the resolver, as #4148 does
   for gh.
5. Merge-queue removal wake for pr_watch.
6. Account choice per host (several gh accounts), then a Settings action to save a token.

Agents change PR state through `pull_request.action` (merge at an exact head, reviews, re-run failed checks,
ready/draft, close/reopen, labels, reviewers), the same checked write as the panel: [forge-pr-action.md](forge-pr-action.md).

Not in this lane (large, need owner direction): GitHub App sign-in, Azure DevOps and Gitea providers,
cross-repository search, remote PR worktrees, WSL guard.

