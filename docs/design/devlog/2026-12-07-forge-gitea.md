# Forge: Gitea and Forgejo reads (lane L4)

## Goal
A thread on a Gitea or Forgejo branch links its open pull request, the PR list works for those servers, and the
user's tea login or a host-bound Gitea token can authenticate reads, with the token never leaving its host and no
snapshot without a verified account. Design: [forge-gitea.md](../forge-gitea.md).

## Baseline & Audit Evidence
- Baseline `goat2` `ddb7dce38` (2026-12-07). Observed in source: the v1 Forgejo driver in the helper already
  served summary, detail with commit-status checks, timeline, diff and writes behind the admitted snapshot
  (`apps/forge-helper/src/drivers/forgejo.ts`); missing were `listPullRequests`, branch discovery (host always ran
  `gh pr list`, `crates/goat2-host-forge/src/forge/host.rs:870`) and any tea / environment login.
- Port source (owner rule 2026-12-07): Orca `1ff2ea4ccf43f98b46b00b5da7a50f66c0c9da1e` `src/main/gitea/`.

## Decisions
- Branch lookup rides the existing `pr.list` wire as `query: head:<branch>` (GitHub's qualifier) so no helper
  protocol method is added; the Forgejo adapter refuses filters it cannot honour (review P2).
- Only same-repository heads are discovered; fork-to-upstream discovery is a stated limit.
- Account verification reuses the helper's `forge.providers` Forgejo viewer read with the candidate token; the
  account cache is keyed by origin and token (review P1).
- Credential order stays lane F's: `GiteaCredentials::source_for` is a separate entry point for lane F to wire
  (lane F contract message, 2026-12-07).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_forge_gitea` | L4 | helper Gitea list + branch lookup, host discovery routing, tea / env credential source | see READY report (2026-12-07) |

## Verification Proofs
- `pnpm --filter ./apps/forge-helper typecheck` (both tsconfigs) -> exit 0.
- `apps/forge-helper` `pnpm test` -> 117/117 and 118/118 pass, including `test/v1/gitea.test.ts` 6/6.
- `cargo test -p goat2-host-forge` -> 315 passed, 0 failed (includes 8 `gitea_credentials`, 4 `gitea` and the
  `forgejo_token_account` probe test).
- Plan review: gpt-6.1-terra xhigh, CHANGES (P1 account cache key, three P2), all folded into the design.
- Code review R2 (same reviewer, continueFrom) on `ac86371f151`: round-1 fixes confirmed; CHANGES with two P1:
  `GITEA_TOKEN` bound to every URL variable (fixed: one binding per token, independent of the asked host;
  `each_environment_token_is_bound_to_one_server_whatever_host_is_asked` failed before the fix, passes after) and
  the unwired ambient source (fixed: `AMBIENT_GITEA_HOSTS` switch off until lane F wires the resolver).
- After the R2 fixes: `cargo test -p goat2-host-forge` 319 passed; `cargo clippy -p goat2-host-forge --all-targets
  --locked -- -D warnings` exit 0.
- Resolver wiring (lane F's request, separate commit, lane F reviews it with the PR): Gitea step in
  `resolve_credential_source_typed` plus ForgeHost-level tests (tea/env Gitea host resolves through the source,
  github.com and gitlab.com keep their hints, unverifiable Gitea login gets a Gitea hint, self-hosted
  environment-named Gitea discovered through the real resolver). `cargo test -p goat2-host-forge` 322 passed;
  clippy `-D warnings` exit 0; `cargo check -p goat2-host-core -p goat2-host --all-targets --locked` exit 0 (four
  exhaustive `ForgeHostConfig` test initializers gained `gitea_credentials: None`).
- NOT RUN: a live Gitea or Forgejo server (rule: fake transports only); macOS and Windows runs of the new tests.

## Open Gaps
1. L3 (Azure) adds its resolver step in the same place; whichever lands second keeps both (no host overlap).
2. Stored (Settings) credentials are looked up as `https://<host>`; an `http://` server works through tea or the
   environment, not yet through a Settings token.
3. Fork-to-upstream discovery, subpath installs, SSH remotes with a non-default web port.
4. `pr.activity` check runs for pr_watch on Gitea.
