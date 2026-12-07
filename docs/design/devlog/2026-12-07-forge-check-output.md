# GitHub check output when logs are unavailable

## Goal
Show bounded check-run output and annotations for an admitted failed job when its Actions log is missing, without changing the host wire contract.

## Baseline & audit evidence
Baseline `3f75fd7da48bb992bd016738c014a78d9147dfa8`. The existing job reader verifies repository, run and PR head before retrieving a log. T3 Code `1516df5c74da` reads check output and annotations for missing logs; Orca `1ff2ea4ccf43` maps annotation fields. See `docs/PROVENANCE.md`.

## Decisions
Review of `5903eb28e4` found the additive response incompatible with older hosts. Return fallback text in the existing `log` field instead. Use credential-scoped, quota-aware API-base reads with redirects disabled; preserve run output when annotations fail; redact signed storage URLs and bound the text.

## Active branch
`goat2_forge_gh06_check_output` (implementation); review of the corrected head is required before landing.

## Verification proofs
- Helper missing-output test failed before implementation; focused helper tests passed after implementation.
- Browser fallback test failed before implementation and passed afterward; demo Playwright flow passed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`, `cargo test -p goat2-contracts`, `cargo test -p goat2-host-forge` (304 passed), `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host --all-targets -- -D warnings`, `pnpm -r typecheck`, `pnpm check:ratchets`, and `cargo fmt --check` passed on implementation `4bbe6f12d8`.
- `cargo test -p goat2-host --test forge_wiring`: 62 passed, one timed out (`vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval`); the new check-output WebSocket assertion passed. The failed case passed when rerun alone. The full suite remains red.
- NOT RUN: failing-first host test. Independent terra review of `5903eb28e4` requested the correction below.

## Review correction
The new helper tests failed first for the strict shape, partial output and redaction, then passed. The GitHub adapter quota test proves an exhausted core reserve prevents the metadata requests, and a separate adapter test verifies pinned credentials and no-redirect context. The host helper test decodes the plain-text response using the unchanged closed contract. Updated gates and exact head are in the handoff.

## Open gaps
Review token-bearing API transport, output limits, and the same-head admission on the final branch before landing.
