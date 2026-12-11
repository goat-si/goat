# Forge: Gitea and Forgejo reads (lane L4)

> Retired: since Forge Track B Step 6B (2026-12-11) the Node forge helper (`apps/forge-helper`) and the `packages/v1/source-control-*` packages this page refers to are gone; every forge provider runs natively in `crates/goat2-host-forge/src/forge/native/`. Their paths below resolve at `82fda87602`.

Status: 2026-12-07, implemented on branch `goat2_forge_gitea` (plan reviewed by gpt-6.1-terra xhigh: CHANGES,
one P1 and three P2 folded in below). Owner request: forge large item L4, the "Gitea reads" row of
[forge-benchmark.md](./forge-benchmark.md). Sources: Orca `1ff2ea4ccf43f98b46b00b5da7a50f66c0c9da1e`
(github.com/stablyai/orca, MIT, Copyright (c) 2026 Lovecast Inc.) `src/main/gitea/*` and
`src/main/source-control/forge-provider.ts:266-306`; GOAT 2 base `ddb7dce38`.

## What GOAT 2 already had (OBSERVED at ddb7dce38)

- The forge helper builds the pinned v1 Forgejo driver (`apps/forge-helper/src/drivers/forgejo.ts`): summary,
  detail with commit-status checks (`ForgejoPullRequestProvider.ts:250-286`), timeline, diff, file contents,
  checkout info and every PR write. Every API call goes through `ForgejoCli.api` (`ForgejoCli.ts:723-748`), which
  uses only the admitted snapshot of the call (provider `forgejo`, same host), never a tea/fj login.
- Remote recognition: `recognize_remote_url` (`git_actions/provider.rs:120`) calls a host Forgejo when it is
  `codeberg.org` or has a `gitea`/`forgejo` label.
- Credentials: `resolve_credential_source_typed` (`host.rs:1036`, owned by lane F) uses a stored credential for
  `https://<host>`, then the gh login. A Forgejo token saved in the store therefore already works for reads.

## What was missing (the benchmark's "Not found")

1. Branch discovery: `discover_open_prs_cached` (`host.rs:803`) always ran `GhCliPrDriver` (`gh pr list`), so a
   thread on a Gitea branch never linked its PR.
2. PR list: the Forgejo adapter had no `listPullRequests`, so `pr.list` answered `unavailable`.
3. Ambient logins: no credential source for tea's config or a host-bound environment token.
4. Self-hosted host detection: `git.company.com` running Gitea was recognized only with a `gitea`/`forgejo` label.

## Design

### Helper (TypeScript, `apps/forge-helper`)

- `src/drivers/gitea-branch.ts` (new, Orca port with its copyright header): `findBranchPullRequests(get,
  repository, branch)`. `get` is one admitted `ForgejoCli.api` GET (same fiber, same snapshot). From Orca
  `client.ts:91-108,196-246` and `pull-request-head-ownership.ts:16-37`:
  1. `GET repos/{o}/{r}/pulls?state=open&sort=recentupdate&limit=50&head=<branch>&page=N`. Servers without the
     filter ignore `head`: a page with a row for another branch switches to step 2.
  2. Otherwise an unfiltered `state=open` scan. Both scans follow the response's `link rel="next"` (or, without a
     `link` header, a full page) for at most 5 pages; a capped scan answers `truncated: true`.
  3. A row counts only when its head branch (`head.ref`, or `head.label` `<branch>` / `*:<branch>`) is the branch,
     it is open, and its head repository is the base repository (Orca `isFromFork`). A stranger's fork PR with the
     same branch name, a deleted fork (null head repo) and an AGit PR are never linked.
- `src/drivers/forgejo.ts` `listPullRequests`:
  - Query `head:<branch>` with `state: open`, `involvement: all` and no cursor runs the branch lookup; any other
    combination with `head:` is `bad_request`. Branch names that start with `-` or contain `..`, control characters
    or `~^:?*[\` are `bad_request`.
  - Otherwise the v1 `listChangeRequests` (`ForgejoPullRequestProvider.ts:295`), shaped like the GitHub adapter
    (`github.ts:348`). Forgejo can filter by author but not by search text or requested reviewer, so
    `involvement: authored` maps to `poster=<viewer>`, and a search query or `involvement: reviewing` is
    `bad_request` instead of unrelated rows (review P2).
  - Rows are checked against the credential origin and `/{repository}/pulls/{n}` (`checkLink`); a rejected token
    is `unauthenticated`, a forbidden one `forbidden`.
- No change to `protocol.ts`, `server.ts`, `registry.ts` or the wire: `pr.list` already exists.

### Host (Rust, `crates/goat2-host-forge`)

- `src/forge/gitea.rs` (new, a child module of `host`): `ForgeHost::gitea_branch_prs(cwd, branch)` reads
  `branch.<branch>.remote` (else `origin`) and that remote's URL. It answers `None` (gh path unchanged) unless the
  remote is Forgejo/Gitea: recognized by `recognize_remote_url`, or its host is named by the user's tea config or
  Gitea environment (read only where ambient logins are allowed, as for gh). For a Gitea remote it calls
  `pull_request_list` with that remote's own host (HTTP(S) port kept) and `owner/repo` (review P2: never
  `remote.origin.url`), `query: head:<branch>`, `state: open`, `limit: 50`; keeps open rows whose `head_branch`
  is the branch; never falls back to gh. A truncated answer with no match is an error, which the discovery cache
  does not store, so a capped scan is never cached as "no PR" (review P2).
- `host.rs`: the `#[path]` module line and one `match` before `self.pr_driver.find_open_prs` in
  `discover_open_prs_cached`; caching, single-flight and epochs are unchanged.
- Resolver step (lane F asked L4 to add it, 2026-12-07; their review): in `resolve_credential_source_typed`, after
  the stored credential and before the GitLab check, `GiteaCredentials::source_for(host)`; `Some` only for a host
  the tea login or Gitea environment names, so no other host's outcome changes. A `Some` whose snapshot fails
  returns a Gitea message (which server, which variables or tea login to check), never a gh or glab hint.
  `ForgeHost::open` builds the source on the forge helper (production) or takes `ForgeHostConfig::gitea_credentials`
  (tests). Discovery routes a self-hosted name when that same source configures it (the earlier
  `AMBIENT_GITEA_HOSTS` switch is gone with the wiring).
- `src/forge/gitea_credentials.rs` (new; wired by the resolver step above):
  `GiteaCredentials::source_for(host) -> Option<Arc<dyn CredentialSource>>`, `Some` only for a host configured as
  Gitea.
  - Environment, each token bound to exactly one server URL, chosen without looking at the host asked for:
    `GITEA_SERVER_TOKEN` to `GITEA_SERVER_URL` (tea), `GITEA_TOKEN` to the first set of `GITEA_CLI_HOST`,
    `GITEA_INSTANCE_URL`, `GITEA_SERVER_URL` (gt; a value without a scheme is https). So a token never reaches a
    second server another variable names (review R2 P1). A token without a URL is ignored. Environment wins over
    tea, as GH_TOKEN wins over gh.
  - tea's `config.yml` (`$XDG_CONFIG_HOME/tea`, else `~/.config/tea` on Linux, `~/Library/Application
    Support/tea` on macOS, `%LOCALAPPDATA%\tea` on Windows): the `logins` whose `url` origin is this host. Several:
    the one with `default: true`, else none (ambiguous fails closed). A small strict reader for tea's flat YAML (no
    new dependency); a login it does not understand is skipped. URLs with a subpath are skipped.
  - Identity: every snapshot reads the token again; the account is read with that token through the helper's
    existing `forge.providers` Forgejo viewer read (`GET /api/v1/user`), via `HelperBackend::forgejo_token_account`
    (`helper.rs`), which accepts only an `authenticated` Forgejo answer whose host is the origin's. The account is
    cached by origin + token fingerprint (review P1: one token value on two servers can be two accounts).
    `CredentialSnapshot::external` gets provider `forgejo`, the login URL's origin (http allowed: the user's own
    configured URL) and the verified account. No verified account, a tea `user` that differs from it, or a helper
    failure: no snapshot.
  - No token in errors, Debug, logs or argv; no child process is started.
- Writes: already supported by the v1 Forgejo driver behind the same admitted snapshot; nothing new.

### Limits (stated, not built)

- Fork-to-upstream PRs (branch pushed to a fork, PR on the parent): needs the push remote's ownership check that
  Orca does with local git (`pull-request-head-ownership.ts:56-64`).
- Gitea under a URL subpath (`https://example.com/gitea`), and an SSH remote whose web server runs on a
  non-default port (the SSH URL does not carry the web port).
- A stored (Settings) credential is looked up as `https://<host>` by lane F's resolver, so an `http://` server
  needs the tea/environment source until that resolver knows the scheme.
- `pr.activity` check runs for pr_watch on Gitea (detail already carries the commit-status checks).

## Tests (fake transports only, no real forge)

- Helper `test/v1/gitea.test.ts` (loopback HTTP server): head filter honoured and a stranger's fork / deleted fork
  dropped; a server ignoring `head` scanned by `link` pages; capped scan → `truncated`; refused filters
  (non-open `head:`, search text, reviewing) send no request; `authored` lists by `poster=<viewer>`; a 401 is
  `unauthenticated` without provider text; a cross-origin redirect is not followed.
- Host `gitea_credentials_tests.rs`: env host binding (and Debug redaction), unbound token, gt host without
  scheme, tea default vs ambiguous logins with a port, mismatched tea `user`, subpath / nested / block-scalar
  logins skipped, account cache keyed by origin, failed or invalid account read.
- Host `gitea_tests.rs`: remote parsing (ports, scp, subpath, traversal); a non-origin Gitea upstream on a
  non-default port is listed through the admitted `pr.list` with `head:<branch>` and gh is never called; a capped
  empty scan is an error and is not cached; a GitHub upstream still uses the injected gh driver.
- Helper probe `helper.rs` `forgejo_token_account_reads_only_an_authenticated_answer_for_its_host`.
