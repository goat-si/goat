# 2026-12-07 forge: GitLab CLI login (lane F, slice 4)

Branch goat2_forge_glab_login. Design: GitHub part in [forge-cli-credentials.md](../forge-cli-credentials.md).

## Conclusion

With no stored credential, a GitLab host now uses the user's glab login. GitLab hosts are gitlab.com and the host
`GITLAB_HOST` names, unless that is a GitHub host (github.com, *.ghe.com or the `GH_HOST` host). The login goes through
the existing helper source (crates/goat2-host-forge/src/forge/helper.rs GitLabCliCredentialSource). That source proves the
glab binary refuses cross-origin redirects, reads `glab auth token` and checks the account
(apps/forge-helper/src/drivers/gitlab.ts) before any token is used. The Rust host never holds the glab token. Every
other host keeps the GitHub login path and its typed problems. A GitLab host gets a glab hint, a GitHub host a gh hint,
and an unknown host both.

## Review

terra xhigh R1 at 450bf0d2bd3: CHANGES. P1: an env token could reach gitlab.com when GITLAB_HOST named another
instance (or a GitHub host). P1: env-token verification ran glab with the real token before any redirect-safety
proof. Both were resolved by removing GITLAB_TOKEN / GITLAB_ACCESS_TOKEN / OAUTH_TOKEN support from this slice.
Explicit GitLab tokens come through the Settings token slice, where verification uses a direct HTTPS request that
refuses redirects. P2: the missing-login test now injects an isolated environment (no glab or gh, empty install
folders), and unknown hosts keep the typed GitHub problem with a GitLab hint.

## Evidence

- `cargo test -p goat2-host-forge --lib -- gitlab cli_credentials`: 18 passed (macOS). Tests: is_gitlab_host
  (gitlab.com, GITLAB_HOST, never a GitHub host, GH_HOST conflict); per-provider hints; GITLAB_HOST cannot claim
  github.com or *.ghe.com.
- Full suites on lidge (Linux): see the PR.

NOT RUN: a live glab login against gitlab.com (needs a signed-in glab on the test host).

## Open

- Env-token GitLab logins (Settings token slice).
- GOAT 1 also classifies GitLab auth, rate-limit and not-found failures (packages/source-control-gitlab/src/server/GitLabCli.ts:459,472); this slice reports a missing login only.
