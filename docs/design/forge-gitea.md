# Forge: Gitea and Forgejo reads (lane L4)

Status: 2026-12-07, plan. Owner request: forge large item L4, "Gitea reads" row of
[forge-benchmark.md](./forge-benchmark.md). Sources: Orca `1ff2ea4ccf43f98b46b00b5da7a50f66c0c9da1e`
(github.com/stablyai/orca, MIT, Copyright (c) 2026 Lovecast Inc.) `src/main/gitea/*` and
`src/main/source-control/forge-provider.ts:266-306`; GOAT 2 base `ddb7dce38`.

## What GOAT 2 already has (OBSERVED at ddb7dce38)

- The forge helper already builds the pinned v1 Forgejo driver (`apps/forge-helper/src/drivers/forgejo.ts`):
  summary, detail with commit-status checks (`ForgejoPullRequestProvider.ts:250-286`), timeline, diff,
  file contents, checkout info and every PR write. Every API call goes through `ForgejoCli.api`
  (`ForgejoCli.ts:723-748`), which uses only the admitted snapshot of the call (provider `forgejo`, same
  host), never a tea/fj login.
- Remote recognition: `recognize_remote_url` (`git_actions/provider.rs:120`) calls a host Forgejo when it is
  `codeberg.org` or has a `gitea`/`forgejo` label.
- Credentials: `resolve_credential_source_typed` (`host.rs:1036`, owned by lane F) uses a stored credential
  for `https://<host>`, then the gh login. A Forgejo token saved in the store therefore already works for reads.

## What is missing (the benchmark's "Not found")

1. **Branch discovery.** `discover_open_prs_cached` (`host.rs:803`) always runs `GhCliPrDriver`, i.e. `gh pr
   list`. A thread on a Gitea branch never links its PR.
2. **PR list.** The Forgejo adapter has no `listPullRequests`, so `pr.list` answers `unavailable`.
3. **Ambient logins.** No credential source for tea's config or a host-bound environment token.
4. **Self-hosted host detection.** `git.company.com` running Gitea is not recognized unless its name has a
   `gitea`/`forgejo` label.

## Design

### Helper (TypeScript, `apps/forge-helper`)

- `drivers/gitea-branch.ts` (new, Orca port with its copyright header): `findBranchPullRequests(get, repository,
  branch)`. `get` is one admitted `ForgejoCli.api` GET (same fiber, same snapshot). Order, from Orca
  `client.ts:91-108,196-246` and `pull-request-head-ownership.ts:21-28`:
  1. `GET repos/{o}/{r}/pulls?state=open&head=<branch>&sort=recentupdate&limit=50`. Servers without the
     filter ignore `head`; an answer whose rows all match the branch is authoritative.
  2. Otherwise an unfiltered `state=open` scan, 50 per page, at most 5 pages (Orca's bounds). A capped scan
     returns what it found with `truncated: true`.
  3. A row counts only when its head branch (`head.ref`, or `head.label` `<branch>` / `*:<branch>`) is the
     branch **and** its head repository is the base repository (Orca `isFromFork`): a stranger's fork PR with
     the same branch name is never linked. Fork-to-upstream discovery is out of scope (below).
- `drivers/forgejo.ts`: `listPullRequests`.
  - Query `head:<branch>` (GitHub's search qualifier; branch is `[^\s]+`, ≤ 200 chars by the existing
    validator) with `state: "open"` runs the branch lookup; any other state with `head:` is `bad_request`.
  - Otherwise the v1 `listChangeRequests` (`ForgejoPullRequestProvider.ts:295`), shaped exactly like the
    GitHub adapter (`github.ts:348`): viewer read, cursor via `listCursorAt`, rows checked against the
    credential origin and `/{repository}/pulls/{n}` (`checkLink`).
  - Same `admitted()` guard as the other reads; failures map to the fixed codes already used in this file.
- No change to `protocol.ts`, `server.ts`, `registry.ts` or the wire: `pr.list` already exists.

### Host (Rust, `crates/goat2-host-forge`)

- `forge/gitea.rs` (new): `impl ForgeHost { async fn forgejo_branch_prs(cwd, branch) -> Option<Result<..>> }`.
  It reads the branch's upstream remote (else `origin`), and answers `None` (gh path unchanged) unless the
  remote is Forgejo/Gitea: recognized by `recognize_remote_url`, or its host is configured as Gitea (a tea
  login or a Gitea environment URL for that exact host). For a Gitea remote it calls the existing
  `pull_request_list` with `query: head:<branch>`, `state: open`, `limit: 50`, keeps rows whose
  `head_branch` is the branch and state is open, and never falls back to gh.
- `host.rs`: one call in `discover_open_prs_cached` before `self.pr_driver.find_open_prs`; caching,
  single-flight and epochs are unchanged.
- `forge/gitea_credentials.rs` (new; lane F wires it into the order, per their contract):
  `GiteaCredentials::source_for(host) -> Option<Arc<dyn CredentialSource>>`, `Some` only for a host
  configured as Gitea.
  - Environment, bound to its own host: `GITEA_SERVER_TOKEN` with `GITEA_SERVER_URL` (tea), `GITEA_TOKEN`
    with `GITEA_CLI_HOST` or `GITEA_INSTANCE_URL` (gt) or `GITEA_SERVER_URL`. A token without a URL naming
    this host is ignored. Environment wins over tea, as GH_TOKEN wins over gh.
  - tea's `config.yml` (`$XDG_CONFIG_HOME/tea`, else `~/.config/tea` on Linux, `~/Library/Application
    Support/tea` on macOS, `%LOCALAPPDATA%\tea` on Windows): the `logins` entries whose `url` origin is this
    host. Several logins for one host: the one with `default: true`, else none (ambiguous fails closed). A
    small strict reader for tea's own flat YAML (no new dependency); anything it does not understand skips
    that login. URLs with a subpath are skipped (a snapshot origin carries no path).
  - Identity: every snapshot reads the token again, then the account is read with that token through the
    helper's existing `forge.providers` Forgejo viewer read (`GET /api/v1/user`, `forgejo.ts:72-80`),
    cached by token fingerprint like the gh account cache. `CredentialSnapshot::external` gets provider
    `forgejo`, the login URL's origin (http allowed, it is the user's own configured URL) and the verified
    account. No verified account, a tea `user` that differs from it, or a helper failure: no snapshot.
  - No token in errors, Debug, logs or argv; no child process is started.
- Writes: already supported by the v1 Forgejo driver behind the same admitted snapshot; nothing new.

### Out of scope (stated limits)

- Fork-to-upstream PRs (branch pushed to a fork, PR on the parent): needs the push remote's repository.
- Gitea under a URL subpath (`https://example.com/gitea`).
- `pr.activity` check runs for pr_watch on Gitea (detail already carries checks).

## Tests (fake transports only, no real forge)

- Helper: `test/gitea-branch.test.ts` with a fake `get`: filtered answer, server ignoring `head`, fork
  with the same branch name rejected, deleted-head label match, capped scan → `truncated`, and
  `listPullRequests` through `createForgejoAdapter` with a fake runtime checking the token stays on the snapshot
  origin and `head:` with a non-open state is `bad_request`.
- Host: `gitea_credentials` unit tests with an injected environment and a temp tea config: host binding,
  default/ambiguous logins, subpath skip, mismatched `user`, Debug redaction; discovery routing test with a
  fake helper-backed service answering `pr.list`: Gitea remote uses the list path and filters rows, GitHub
  remote still uses the injected `ForgePrDriver`.

