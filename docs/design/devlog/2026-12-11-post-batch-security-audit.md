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
| #5094 | Existing-tab navigation from a viewer with no control lease ran HumanNavigate (or a plain Navigate fallback) under the agent, skipping the takeover gate | P1 | FIXED: `not_in_control` without the caller's ready lease (`crates/goat2-host-screen/src/screen/live_control/navigate.rs`) |
| #5094 | Give back awaited the per-tab lock held across a navigation of up to 20 s | P1 | FIXED: release revokes synchronously and queues serialized cleanup (`release_thread_for_connection`) |
| #5094 | Human-takeover flag left set after the helper-fallback open | - | NOT CONFIRMED: base test saw `allow_human_owner: false`; `notify_revoked_leases` clears it |
| #5097 | Hosted attachment uploads above 8 MiB failed (default Pen fetch body cap; contract allows 10 MiB images, 50 MiB files) | P1 | FIXED: uploads use the per-session 50 MiB asset fetcher (`apps/web/src/v1/seam/state/attachments.ts`) |
| #5107 | A metadata match (name, MIME, size, mtime) dropped an item whose content hash differed | P2 (toast shown) | FIXED: metadata key only for items without a content hash (`packages/goat2-client/src/composerAttachmentPolicy.ts`) |
| #5110 | measure_storage / artifact_set_pinned / watch_thread_pull_request checks | - | verified clean by trace |


## Proofs

- #5106, observed: `scripts/test-fetch-cua-driver.sh` with the new expectations failed 7 checks on the unfixed
  scripts (verify call without `--source-ref`; a PATH gh without the flag trusted), and passes after the fix.
- #5106, observed: `gh attestation verify` of the real goat.12 linux-x86_64 archive and mirrored bundle passes with
  `--source-ref refs/tags/cua-driver-rs-v0.73.1-goat.12` and exits 1 for `refs/heads/main` and the goat.11 tag;
  the bundle's certificate names `sourceRepositoryRef = refs/tags/cua-driver-rs-v0.73.1-goat.12`, trigger `push`.
- #5106, observed: the patched `scripts/fetch-cua-driver.sh` fetched and verified the darwin driver from the
  public mirror end to end (exit 0).
- #5106, observed: the pinned gh 2.106.1 (macOS arm64, sha256 matches `scripts/release/gh-checksums.txt`) lists
  `--source-ref` in `attestation verify --help`.
- #5094, observed (fix task, Terra high): `navigate_existing_tab_requires_ready_lease` failed on the base with
  `Ok(...)`; `release_control_revokes_during_slow_navigation` failed on the base with `release waited for an
  in-flight navigation` after the fake proved the navigation started. Both pass on the branch.
- #5097, observed: `sends a 9 MiB hosted upload through the real Pen fetcher` fails on the base attachments.ts
  (1 failed, 7 passed) and passes on the branch (8 passed).
- #5107, observed: `keeps a file whose content hash differs even when its metadata matches` fails on the base
  policy (1 failed, 5 passed) and passes on the branch (6 passed); hashless web picks keep metadata dedup.
- Gates on the branch, observed: `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:parity`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), `cargo fmt --all --check`,
  `cargo clippy -p goat2-host-screen -p goat2-host-ws --all-targets --locked -- -D warnings`,
  `cargo test -p goat2-host-ws` (292 passed).
- `cargo test -p goat2-host-screen`: 523 passed, 1 failed in
  `direct_cdp::port::tests::incognito_tabs_do_not_share_cookies_and_popups_are_closed` (`Unknown { reason:
  LostChannel }` from a real Chrome session); this branch changes nothing under `direct_cdp` (owned by the
  CI-full regressions lane) and `direct_cdp` references none of the changed modules; it also fails run alone.
  With only that test skipped: 523 passed + 1 passed, 0 failed.
- Review: Codex `gpt-6.1-terra` (high), round 1 on `0b536a65a6`: PASS, 0 P0/P1.

## Open

- #5105 P1s above belong to the `crates/goat2-host-core/src/mcp/**` owner (mixed-version pending receipts,
  reserved key after refusal, remote `task.create` placement).
- P2 notes above are fix-forward.

NOT RUN: live hosted 9 MiB upload end to end; Windows run of the fetch script with a real gh; remote Pen 2 and
hosted browser take-control in a real client; `cargo test -p goat2-host`; cross-platform host run.
