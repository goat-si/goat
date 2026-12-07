# 2026-12-07 forge: use the existing gh login (lane F)

Branch `goat2_forge_gh_credential`, base origin/goat2 48779df28aa. Plan and design: [forge-cli-credentials.md](../forge-cli-credentials.md).

## Conclusion

The PR panel and `pull_request.watch` failed on every machine because the host only read its own credential
store, which nothing in the product fills. The host now falls back to the user's GitHub login: `GH_TOKEN`/
`GITHUB_TOKEN` for github.com, enterprise variables only for `GH_HOST`, then `gh auth token --hostname <host>`,
with the token's account checked by `gh api user`. gh is found on PATH or in the usual install folders, so a
host started with launchd's PATH works.

## Evidence

- New unit tests `forge::cli_credentials::tests` (12, fake gh, isolated env): order, host binding (no github.com
  token to other hosts, enterprise only for GH_HOST, invalid host names never reach gh), not signed in then retry,
  gh missing, gh found outside PATH, 401 vs unreachable, every snapshot rereads and sees an account switch/logout.
- `crates/goat2-host/tests/forge_wiring/cli_credentials.rs` (2): `pull_request_get` and `pull_request_list` over the
  WebSocket with an empty store; signed out returns the sign-in message and dispatches nothing; after the fake
  login the same reads succeed. The second test pins the base behavior (no CLI source: "No forge credential is
  configured for this host.").
- `cargo test -p goat2-host-forge`: 295 passed. `cargo test -p goat2-host --test forge_wiring`: 63 passed.
  `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: clean. `cargo fmt` applied.
- End to end on macOS (this branch's `goat2-host`, scratch data dir, free port, PATH=/usr/bin:/bin:/usr/sbin:/sbin,
  login-shell import off, the Nightly app's forge helper): `forge_providers` authenticated as the gh account;
  `pull_request_get` goat-si/goat#4129 with detail and 22 checks; `pull_request_list` goat-si/goat; `watch_thread_pull_request`
  on open #4144 ok, then unwatch ok. Read-only calls only.

NOT RUN: Linux and Windows hosts (Linux post-merge run on lidge follows the merge); the MCP `pull_request.watch`
call itself (the UI watch frame exercises the same `pr_watch` detail and activity reads).

## Review

- Plan review (terra, xhigh): CHANGES, 5 P1 accepted before the build (no token cache, no git credential helper,
  GH_TOKEN for github.com only, fail closed without a verified account, isolated tests).
- Code review R1 at 4a82d98f90d: CHANGES, 3 P1 + 3 P2, all fixed: in-flight sharing and the primed snapshot
  removed; *.ghe.com account check uses GH_TOKEN and an empty GH_CONFIG_DIR; value-free Debug for the config;
  pipes drained before reaping; typed error mapping for the PR list. Red-first: the three new tests
  (ghe.com account binding, cancelled read kills gh, config Debug) fail on 4a82d98f90d and pass after the fix.

- Code review R2 at 0a176d8d998: R1 findings all dispositioned fixed; one new P1 (unbounded reap after a
  timeout; no group kill on Windows) fixed at the next commit: start_kill on every platform plus a 2 s bounded
  reap; Unix and Windows overrun tests. Review rounds are exhausted (max two); the fix is covered by tests.
  NOT RUN: the Windows test (no Windows target or machine here; it runs on Windows CI).

## What did not improve / open

- Machines without gh but with a stored git login still need gh or GH_TOKEN; `git credential fill` was rejected in
  plan review (runs arbitrary helpers from a background poll; helper usernames are not verified accounts).
- GitLab (`glab`) logins are still not read (GitLabCliCredentialSource exists, unwired).
- Each read runs `gh auth token` three times (a check, the service's snapshot and its check before dispatch;
  80-240 ms each here).
- GOAT 1 also let the user pick an account per host and turn a host off (GitHubCredentials.ts:154-165,204-208);
  here gh's active account is used. Follow-up in the benchmark list (account choice per host).

