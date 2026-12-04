# 001 — Source evidence

All v1 references below were read at `25cd07b7ba54d311791dc9ecbb012c6f181357a0` in
`/home/ubuntu/Developer/goat`. GOAT 2 references are in the `goat2_forge` worktree.

## Fixed architecture evidence

- `docs/lanes/PART3.md:202-212` assigns `apps/forge-helper`, a Rust host `forge` module,
  Commit/Push/Create PR, the PR chip and read/write surfaces to P3-G. This lane brief wins over the
  PRD's older `apps/engine-helper` wording.
- `packages/source-control-core/src/server/driver.ts:26-72` is the v1 provider construction seam.
  One driver instance owns shared provider/quota state; constructing one per request would split
  that state.
- `packages/source-control-core/src/server/SourceControlHost.ts:66-135` defines settings,
  secret-aware settings, process and git operations. Its production adapter is
  `apps/server/src/sourceControl/ServerSourceControlHost.ts:1-74`; the testing host is not a
  production implementation.
- `apps/server/src/sourceControl/builtInDrivers.ts:24-30` constructs GitHub, Cursor Origin,
  GitLab, GitCafe, Forgejo, Bitbucket and Azure DevOps. `source-control-definitions/src/registry.ts`
  owns definition and URL-claim ordering.
- `apps/server/src/pullRequest/PullRequestService.ts:159-177` fixes list 30 s, detail 60 s,
  merged detail 10 min, checks 15 s, diff 60 s and viewed 15 s TTLs, with bounded caches. Failures
  have zero TTL. `apps/server/src/git/prLookupFlights.ts:12-41` shares concurrent identical reads
  without retaining the flight after settlement; explicit refresh bypasses that lookup flight.
- `apps/server/src/git/refreshPushedPullRequests.ts:8-27` refreshes the relevant project/thread
  after a successful push. `linkCreatedPullRequest.ts` links a newly created PR. These behaviours
  belong in the host, not in provider drivers.
- `apps/server/src/mcp/toolkits/pullRequests/readBudget.ts:1-2` fixes the 256 KiB read budget.
  `writeTools.ts` preserves uncertain-write reconciliation: re-read and report observed state;
  never automatically resend a possibly partial write.
- `structure/70_needs_you_dock.md` and the forge PRD require merge/close/action from both panel and
  MCP to pass through a matching composer-dock decision.

## Credential evidence

- `ServerSourceControlHost.ts:28-54` resolves only the requested host's secret settings on each
  call. `sourceControlHostSecrets.ts:89-140` validates public/configured scalar destinations and
  host-keyed references.
- `source-control-github/src/server/GitHubCredentials.ts:23-39,200-276` prefers the saved host
  token, then environment/`gh`, with redaction, fingerprints and bounded CLI concurrency.
- `source-control-gitlab/src/server/GitLabCli.ts:477,490-519` uses `glab` and `GITLAB_HOST`, not
  `getWithSecrets`; settings-only injection cannot support it.
- `apps/server/src/processRunner.ts:269-308` and `vcs/VcsProcess.ts` can carry raw process output.
  The helper-to-host boundary therefore uses fixed public errors and must not retain arbitrary
  stderr. Credentials never go in argv, remote URLs or persisted git config.
- `PullRequestService.ts:1292-1318,3444-3457` shows why credential identity belongs in cache and
  flight keys. The pre-loop candidate keys only by cwd/PR and must gain an account/credential
  namespace before real credentials are enabled.

## Existing GOAT 2 seams

- `crates/goat2-contracts/src/forge.rs` already has `PullRequestSummary`, its enums and detail-tab
  names. `panel.rs` already has pull-request and pull-requests surfaces. Forge commands, change
  events and host/MCP dispatch are absent.
- `crates/goat2-engine-sdk/src/helper.rs` and `apps/engine-helper/src/{main,server,framer}.ts`
  provide JSONL/process lifecycle conventions, but engine-helper is one session per thread. Forge
  is one long-lived helper per host.
- `apps/web/src/v1/seam/goat2/rightPanel/V1ThreadRightPanel.tsx:81-102,357-369` maps PR surfaces
  to planned shells and marks them unavailable. `apps/web/src/threads/ThreadMode.tsx` owns the thread
  header mount. The v1 alias map and Vite plugin already resolve contracts/shared UI lifts.
- `apps/web/src/v1` contains only four pullRequest components plus shared presentation/link logic,
  not the full detail/list/review UI or `GitActionsControl`; those must be lifted from the pin.
- P3-D owns the Changes/PR diff renderer and scopes. P3-G supplies PR identity/data and reuses that
  path for Code rather than adding another diff engine.

## Packaging evidence

The selected candidate is a Node-targeted Vite SSR bundle. A helper-specific pre-resolution plugin
maps exact v1 exports to the existing `apps/web/src/v1` contracts/shared/shared-definition files
and to newly lifted server-only provider files. This avoids a second contracts/shared copy and
avoids a custom production Node loader. The build must fail on unresolved imports and the packaged
bundle must pass a clean-directory smoke test. Effect, `@effect/platform-node` and Azure's `diff`
are expected dependency additions; installation requires the repository disk preflight.

The two contracts files that differ between v1 `916b5ccc1b2` and the requested pin are
`memoryLimits.ts` and `storageCleanupSettings.ts`; both diffs are comments only. The existing lift
is therefore source-compatible with the pinned forge drivers.

## Limits

No live GitHub/GitLab calls, UI run or production provider build has occurred on this token-free
host. `docs/FORGE_LIVE_CHECKS.md` is the credentialed owner/lane-G checklist, not a substitute for
local mock, protocol and integration tests.
