# Forge: Azure DevOps pull request reads (lane L3)

## Goal

A repository on Azure DevOps Services shows its pull requests in GOAT 2 like a GitHub one does: list,
summary, detail with policy checks, timeline comments and the Code tab diff, read with the user's `az login`,
`AZURE_DEVOPS_EXT_PAT` or a stored token, each read bound to the credential the host admitted.

## Baseline & Audit Evidence

- Base origin/goat2 ddb7dce3885 (rebased on 961aeda384e, lane F's GitLab slice #4200).
- OBSERVED at base: apps/forge-helper/src/drivers/azure-devops.ts:10,19 answered every read `unavailable`;
  host.rs `parse_origin` refused Azure remotes (owner/name only); the credential resolver had no Azure step.
- Sources: T3 Code 1516df5c74da (AzureDevOpsPullRequestCli.ts, az-based), Orca 1ff2ea4ccf43
  (src/main/azure-devops/*, REST-based). Plan: docs/design/forge-azure-devops.md.

## Decisions

- REST over `az` in the helper (plan): a REST implementation of T3's `AzureDevOpsPullRequestCli` service
  keeps the pinned decoders and provider, and binds every call to the request snapshot. Orca's request code
  supplies the transport.
- Plan review terra xhigh R1 CHANGES (route families, zip media type, org wiring, .git, Windows az.cmd), all
  fixed in the plan; R2 left one P1 (wiring conditional), closed by lane F agreeing to a wiring commit on this
  branch (owner of the resolver, 2026-12-07) with conditions recorded in the plan.
- Provider caches are per credential (one provider instance per snapshot identity, 8 at most).
- Identity: `_apis/connectionData` on the organization's own origin; the anonymous/public identity and
  sign-in answers are rejections; no account means no snapshot.
- Writes (comment, approve, complete with exact source commit) are not in this slice.
- Code review terra xhigh R1 CHANGES: P1 Azure DevOps Server remotes (any host, known by the _git route)
  were not parsed by parse_origin -> fixed (port kept in the key, at least a collection before the project);
  P2 the identity client fell back to a default reqwest client if the configured one could not be built ->
  now no client means no verified account (fail closed). R2 APPROVE; its P2 (an http:// server remote can
  never match a credential stored under https://) fixed forward: server remotes parse over HTTPS only.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_forge_azure_devops | L3 | plan, helper reads, Rust credential source, resolver wiring | 2e097a77a65 READY (2026-12-07) |
| goat2_forge_azure_devops_writes | L3 | writes, stacked on the reads branch | see READY report |

## Verification Proofs

- `pnpm --filter @goat2/forge-helper typecheck` -> pass; `pnpm --filter @goat2/forge-helper test` ->
  117 + 123 pass (includes 12 Azure tests with a fake Azure transport). The credential-cache test fails when
  the adapter is forced to share one provider instance (checked red, then restored).
- `pnpm --filter @goat2/forge-helper check:v1` -> the same 4 drift errors with and without this change
  (keybindings.ts, project.ts, tsconfig paths; already present on the base).
- `cargo test -p goat2-host-forge --lib azure` -> 14 pass (fake az with its own PATH and a scratch
  AZURE_CONFIG_DIR, fake connectionData probe, fake scoped backend through ForgeHost).
- NOT RUN: any read against a real Azure DevOps organization (rule: no real forge in tests); Windows run of
  the az launcher resolution (unit-tested on Linux with a fake install layout); the packaged app.

Writes slice (2026-12-07): helper azure-devops-writes.ts, plan section 5. \`pnpm --filter @goat2/forge-helper test\`
-> 117 + 128 pass (5 new write tests: exact-commit completion, moved/closed head refused with no write, a
redirected or version-refused write sent once, every write's method/path/body, unsupported writes refused
before any request); typecheck pass; check-discipline 0 findings.
Writes review terra xhigh R1 CHANGES (3 P1: body posted before a refusable vote; head checked against the
lagging lastMergeSourceCommit; abbreviated merge head) -> a review is a body or a vote, never both; full
commits only, equal to both the latest iteration head and lastMergeSourceCommit right before the write;
P2 verdict comment advertised. Tests cover each (moved iteration with a lagging lastMergeSourceCommit refused).

## Open Gaps

1. Inline review comments, thread replies/resolution, reviewer requests and auto-complete for Azure.
2. Branch PR discovery for Azure (the host's discovery runs gh, host.rs GhCliPrDriver) and PR checkout refs.
3. Azure DevOps Server hosts get no CLI/env login (stored credential only); a Settings action to save a token
   is lane F's item.
