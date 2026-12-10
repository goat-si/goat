# 2026-12-11 Post-batch security and regression audit

## Goal

Audit the high-risk PRs landed into `goat2` on 2026-12-11 (range `fb051607200..98e8121096`) for real P0/P1
regressions, security gaps, secret leaks, missing reverse states and races; fix each confirmed in-lane P0/P1 with a
RED-first regression test; harden the cua-driver provenance check with the release tag ref (#5106 P2 note).

## Baseline & Audit Evidence

Baseline `98e8121096` (origin/goat2). Six read-only audits (Codex `gpt-6.1-terra`, reasoning high), one per
cluster; their findings are source traces (inferred) until a RED test or a live run confirms them.

| PR | Finding | Severity | Status |
|---|---|---|---|
| #5106 | Attestation verify did not pin the source ref; a build of the pinned commit from another ref would pass | P2 (hardening) | FIXED: `--source-ref refs/tags/$TAG`, PATH gh without the flag passed over |
| #5106 | Two fetches into one cache share a fixed `<asset>.part` path and can abort each other | P2 (fails closed) | open, fix forward |
| #5106 | A cached archive matching the pin skips the SHA256SUMS listing on the next run | P2 | open, fix forward |
| #5106 | ensure-gh bootstrap curl sets `--proto` but not `--proto-redir` | P2 | open, fix forward |
| #5093 | Slack tools are listed by opt-in and connection, not by granted OAuth scopes | P2 (Slack refuses `missing_scope`) | open, fix forward |
| #5096 | SRI covers HTML-referenced assets, not dynamically imported chunks (pre-existing) | P2 | open |
| #5107 | Draft quota fallback drops pasted text on reload (pre-existing) | P2 | open |
| #5105 | Pending pre-upgrade peer receipt refused by the new guard before reconciliation | P1 (mixed-version) | OUT-OF-LANE (`crates/goat2-host-core/src/mcp/**`) |
| #5105 | Mixed-version refusal leaves the origin's request key reserved (`idempotency_mismatch` on corrected retry) | P1 (mixed-version) | OUT-OF-LANE |
| #5105 | Remote `task.create` without `cwd` still runs in the peer's default folder (documented open gap) | P1 | OUT-OF-LANE |
| #5110 | measure_storage / artifact_set_pinned / watch_thread_pull_request checks | - | verified clean by trace |

<!-- AUDIT-LANE: #5094, #5097, #5107 fix rows added when their RED tests run -->

## Proofs

- #5106, observed: `scripts/test-fetch-cua-driver.sh` with the new expectations failed 7 checks on the unfixed
  scripts (verify call without `--source-ref`; a PATH gh without the flag trusted), and passes after the fix.
- #5106, observed: `gh attestation verify` of the real goat.12 linux-x86_64 archive and mirrored bundle passes with
  `--source-ref refs/tags/cua-driver-rs-v0.73.1-goat.12` and exits 1 for `refs/heads/main` and the goat.11 tag;
  the bundle's certificate names `sourceRepositoryRef = refs/tags/cua-driver-rs-v0.73.1-goat.12`, trigger `push`.
- #5106, observed: the patched `scripts/fetch-cua-driver.sh` fetched and verified the darwin driver from the
  public mirror end to end (exit 0).

