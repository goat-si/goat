# Forge-to-Rust Track B Step 1: native forge seam (2026-12-11)

Branch `goat/deb5bd51` from `origin/goat2` @ `bba00f340e`. Class C3 (shared forge seam inside
`crates/goat2-host-forge`); no public contract, wire schema or default behavior changes.

## Goal

Let four lanes (GitHub; GitLab; Azure DevOps + Bitbucket; Forgejo + GitCafe + Cursor Origin) build
native Rust forge providers in parallel without touching shared routing or HTTP code.

## Research (before code)

- Production forge calls go through `ScopedForgeBackend` (`src/forge/mod.rs`); `HelperBackend`
  implements it (`src/forge/helper/scoped.rs`). `ForgeBackend` is the credential-free test seam only.
- `ForgeHost` held `Arc<HelperBackend>` for four things (`src/forge/host.rs`, `host/state.rs`):
  building `ForgeService`, shutdown, the glab login probe (`GitLabCliCredentialSource`) and the
  Gitea/Forgejo token account check (`GiteaAccountReader`).
- Helper RPC methods forwarded today: `pr.get`, `pr.detail`, `pr.activity`, `forge.providers`,
  `pr.list`, the `pr_reads`/`pr_search`/`repository` dispatches, `quota.spend`,
  `credential.gitlab_cli` and the 28 write/candidate methods allowed in `dispatch_pr_write`.
- `ForgeHostConfig` has an exhaustive struct literal in `crates/goat2-host/tests/forge_wiring.rs`,
  so native selection is not a config field: production reads `GOAT2_FORGE_NATIVE`, tests inject a
  router through `cfg.service`.
- `zeroize` 1.9.2 was already in `Cargo.lock` (via rustls); it is now a workspace dependency used
  only by this crate. No vendor forge SDK is added.

## Decisions

- `RouterForgeBackend` (`src/forge/native/router.rs`) implements `ScopedForgeBackend` and
  `GiteaAccountReader`, routing by `CredentialIdentity::provider()`. `ForgeHost` keeps
  `Arc<RouterForgeBackend>`; test configs get `RouterForgeBackend::helper_only`.
- `GOAT2_FORGE_NATIVE` (`native/selection.rs`): unset, empty or `none` = helper only (unchanged);
  `all`; or distinct slugs (`github`, `gitlab`, `azure-devops`, `bitbucket`, `forgejo`, `gitcafe`,
  `cursor-origin`). Any other value refuses every forge call. A selected provider without a native
  backend is refused, never sent to the helper.
- One file per provider under `native/providers/` returns its backend from `build`; lanes edit only
  their own file and fixture folder.
- `ForgeHttpClient` (`native/http.rs`) is bound to one origin and holds the five transport rules.
  A mutation failure after dispatch is `UnknownOutcome`, mapped to `ForgeError::Transport` like the
  helper's `result_unknown` (`helper/receive.rs`).
- Contract replay harness (`native/replay.rs`, tests only) with fixtures in
  `crates/goat2-host-forge/tests/fixtures/forge-contract/<provider>/`.

## Verification

- `cargo test -p goat2-host-forge native::`: 49 passed.
- Mutation checks, each restored from git afterwards: following redirects, retrying mutations
  (both guards removed), printing the token in `ForgeAuth` Debug, dropping the 10% reserve, and
  sending refused routes to the helper each made the matching tests fail.

## Review (Codex gpt-6.1-terra, high)

Round 1: FAIL with three P1s, all fixed and each red-checked by restoring the old behavior:

- A well-formed answer to a request admitted before a failed quota verification lifted the
  fail-closed state. Each scope now has a generation; only a current canary moves it to known.
- A mutation answered with a redirect, an oversized body or a 5xx outside 500/502/503/504 was a
  definite failure. Any mutation answer other than 2xx/4xx, and any unreadable answer, is now
  `UnknownOutcome`.
- The documented ETag scope (`source_fingerprint`) names the secret, not the account. The public
  setter is now `ForgeRequest::credential(&CredentialIdentity)` (`watch_scope_key`).

P2s fixed in the same branch: reqwest's own retry policy off (`retry::never()`); request headers in
the cache key; per-scope cache generations (a mutation invalidates before and after, an overlapped
read neither publishes nor serves its cached body and rereads once); an unscoped mutation drops the
whole cache.

Round 2: PASS. Open P2s for later: per-key publication order between two reads of the same
generation (a body stays paired with its own ETag, so this only costs a cache miss), and a bound on
the per-credential generation map (one integer per credential that wrote). The helper's GitHub Unix
socket transport (`apps/forge-helper/src/drivers/github-http.ts`) has no counterpart yet: the GitHub
lane owns it.
