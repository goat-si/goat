# Forge credentials from an existing gh login (lane F)

Status: built, 2026-12-07. Base: origin/goat2 48779df28aa.

## Problem

On a Mac where `gh auth status` is logged in to github.com, the PR panel and `pull_request.watch` failed with
"No forge credential is configured for this host." (crates/goat2-host-forge/src/forge/host.rs:1018 at base).

Root cause (OBSERVED): `ForgeHost::resolve_credential_source` (host.rs:997-1043 at base) and the inline copy in
`pull_request_list` (host.rs:2488-2498 at base) only looked in the host's own credential store
(`<data dir>/forge-credentials`, credentials.rs:331). No production code writes to that store (the only
`CredentialStore::create` callers are tests), so every scoped forge read failed on every machine,
whatever gh or GH_TOKEN login existed. PATH was not the cause, since gh was never consulted for reads, but a
host started by launchd/systemd/a Windows service may still lack the folder gh lives in. "Retry
permissions" repeated the same store lookup, so it could not recover.

GOAT 1 (origin/dev 98ff572b9c2) resolved a GitHub token in this order: token saved in Settings,
then `GH_TOKEN`/`GITHUB_TOKEN` (enterprise variables only for `GH_HOST`), then
`gh auth token --hostname <host>`: packages/source-control-github/src/server/GitHubCredentials.ts:123-138
(environment), :154-191 (gh), :225-241 (order), message :47.

## Fix

`crates/goat2-host-forge/src/forge/cli_credentials.rs`: a `CredentialSource` over the user's own GitHub
login, used when the store has no credential for the host. Order for host H:

1. Stored credential for `https://H` (unchanged; explicit configuration wins, as in GOAT 1).
2. Host process environment: `GH_TOKEN`, `GITHUB_TOKEN` for github.com only; `GH_ENTERPRISE_TOKEN`,
   `GITHUB_ENTERPRISE_TOKEN` only when `GH_HOST` names H. A github.com token never goes to another host
   (also not to an arbitrary `*.ghe.com` tenant named by a repository remote).
3. `gh auth token --hostname H`, with an allowlisted environment that carries no token variable. gh only
   answers for hosts the user signed in to, so a remote naming another host gets no token.

H must be a bare lowercase host name with an optional port before any child runs.

Account: `CredentialSnapshot::external` needs the account the token belongs to. It is read with
`gh api --hostname H user --jq .login`, with the token passed to that child only (`GH_TOKEN` for github.com and
`*.ghe.com`, `GH_ENTERPRISE_TOKEN`+`GH_HOST` for other hosts, gh's own rule) and an empty `GH_CONFIG_DIR`, so gh can
never answer with another stored login. The account is remembered in memory per hash of host and token. Without
gh the account cannot be established and the lookup fails closed.

Freshness: every snapshot runs gh again (CredentialSource contract, credentials.rs:277), so
`gh auth switch`/`logout` shows up on the next read. Nothing is shared between reads: a cancelled read kills its
gh child (process group guard and kill_on_drop), and pipes are drained before the child is reaped so the guard
never signals a reused process group. To report a useful message before a read starts, the host reads one
snapshot first only as a check; the source handed to the service reads again for every snapshot. Failures are
never cached, so Retry after `gh auth login` works at once.

Finding gh: PATH first, then the usual install folders (macOS /opt/homebrew/bin, /usr/local/bin,
/opt/local/bin; Linux /usr/bin, /usr/local/bin, /home/linuxbrew/.linuxbrew/bin, /snap/bin, ~/.local/bin;
Windows %ProgramFiles%\GitHub CLI, %LOCALAPPDATA%\Programs\GitHub CLI, WinGet Links, Chocolatey,
scoop shims). gh's folder is put first on the child's PATH. On Windows each gh child gets
`CREATE_NO_WINDOW`; each child is bounded to 10 s and its process group is killed on timeout.

Messages (never containing a token): gh missing (install hint and `gh auth login --hostname H`), not
signed in (`gh auth login --hostname H`), token rejected by the API (`gh auth refresh`), host unreachable.
The PR list's `authentication_required` message now says to run `gh auth login` or set GH_TOKEN.

Wiring: `resolve_credential_source` and `open_pr_surface` are async; `pull_request_list` and
`forge_providers` use the same resolver. The fallback is on in production (`ForgeHost::open` without a
config, the rule the env helper already uses); test configs opt in with
`ForgeHostConfig::cli_credentials` and a fake gh plus a fixed environment.

## Not done (plan review, terra, P1s accepted)

- No `git credential fill` fallback: it runs whatever helper the user or a repository configures, which can
  open dialogs or run shell commands from a background poll, and a helper's username is not a verified
  account. A Settings action that saves a token (explicit user step) is the follow-up for machines without gh.
- No cached token: an earlier draft kept a successful token 15 s; that breaks the fresh-snapshot contract.
- No sharing of a running gh read and no pre-read snapshot handed to the service (code review R1): a
  cancelled shared read could outlive its callers, and a pre-read snapshot could reach the service long after
  it was read (PR surfaces).

## Verification

See the retired devlog entry: `git show 1ad71be510c:docs/design/devlog/2026-12-07-forge-gh-credential.md`.

